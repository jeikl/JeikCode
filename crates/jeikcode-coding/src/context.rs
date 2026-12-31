//! Native coding-runtime `/context` occupancy and prompt-breakdown computation.
//!
//! Corresponds to `coding/context` in the native migration architecture:
//! computes [`RuntimeContextStats`] from the active configuration, mounted
//! tool schemas, latest conversation snapshot, and last observed provider usage.

use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use jeikcode_capabilities::compaction::is_compaction_anchor_text;
use jeikcode_kernel::hook::{LifecycleHooks, TurnCtx};
use jeikcode_kernel::message::{Message, Role, SessionSnapshot, LEGACY_COLD_SUMMARY_ORIGIN};
use jeikcode_kernel::provider::ChatOptions;
use jeikcode_kernel::tool::ToolDef;
use serde::{Deserialize, Serialize};

use crate::config::CodingAgentConfig;
use crate::parts::CodingParts;
use crate::runtime::RuntimeContextStats;

/// Estimated token split of the exact outgoing request, captured at the kernel's
/// `on_request` seam (post-projection wire messages + frozen tool block).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestBreakdownEstimate {
    pub system_prompt: usize,
    pub user_prompt: usize,
    pub skills_prompt: usize,
    pub mcp_prompt: usize,
    pub tool_defs: usize,
    pub user_request: usize,
    pub model_output: usize,
    pub tool_result: usize,
    pub cold_summary: usize,
}

/// Per-bucket split of the accumulated prompt input. Buckets are estimates
/// aligned to the authoritative provider prompt and always sum to `prompt`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdown {
    pub prompt: usize,
    pub system_prompt: usize,
    pub user_prompt: usize,
    #[serde(default)]
    pub skills_prompt: usize,
    #[serde(default)]
    pub mcp_prompt: usize,
    pub tool_defs: usize,
    pub user_request: usize,
    pub model_output: usize,
    pub tool_result: usize,
    pub cold_summary: usize,
    pub other: usize,
}

/// Captures the FINAL outgoing request composition immediately before each
/// provider call. `on_request` is read-only and sees the exact post-projection
/// wire messages, so the response being streamed is never counted as input —
/// a round's output only joins the input buckets on the NEXT request.
pub struct ContextBreakdownHook {
    latest: Mutex<Option<RequestBreakdownEstimate>>,
}

impl Default for ContextBreakdownHook {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextBreakdownHook {
    pub fn new() -> Self {
        Self {
            latest: Mutex::new(None),
        }
    }

    pub fn latest(&self) -> Option<RequestBreakdownEstimate> {
        self.latest.lock().ok().and_then(|guard| *guard)
    }
}

#[async_trait]
impl LifecycleHooks for ContextBreakdownHook {
    async fn on_request(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        _options: &ChatOptions,
        _ctx: &TurnCtx,
    ) {
        let estimate = estimate_request_breakdown(messages, tools);
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some(estimate);
        }
    }
}

fn estimate_tool_defs_tokens(tools: &[ToolDef]) -> usize {
    if tools.is_empty() {
        return 0;
    }
    // Same wire heuristic as kernel `estimate_defs_tokens`.
    let byte_count: usize = tools
        .iter()
        .map(|tool| {
            tool.name.len() + tool.description.len() + tool.parameters.to_string().len() + 24
        })
        .sum();
    (byte_count / 4).max(1)
}

fn is_skills_prompt_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<available_skills>") || trimmed.starts_with("=== AVAILABLE SKILLS")
}

fn is_mcp_prompt_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<mcp_server_instructions>")
        || trimmed.starts_with("<mcp-server-instructions>")
        || trimmed.starts_with("=== MCP SERVER INSTRUCTIONS")
}

fn estimate_messages_breakdown(
    messages: &[&Message],
    split_frozen_prefix: bool,
) -> RequestBreakdownEstimate {
    let mut out = RequestBreakdownEstimate::default();
    let mut idx = 0;
    while idx < messages.len() && messages[idx].role == Role::System {
        let tokens = messages[idx].estimate_tokens() as usize;
        // 兼容旧版 v1 快照中仍在 System 角色下的 Skills / MCP 块。
        if is_skills_prompt_text(&messages[idx].text) {
            out.skills_prompt += tokens;
        } else if is_mcp_prompt_text(&messages[idx].text) {
            out.mcp_prompt += tokens;
        } else {
            out.system_prompt += tokens;
        }
        idx += 1;
    }
    if split_frozen_prefix {
        // Frozen synthetic User prefix (memory / skills / MCP / user preferences /
        // project instructions / custom prompts) — everything before the first
        // real user request.
        while idx < messages.len()
            && messages[idx].role == Role::User
            && messages[idx].synthetic
            && !is_compaction_anchor_text(&messages[idx].text)
        {
            let tokens = messages[idx].estimate_tokens() as usize;
            if is_skills_prompt_text(&messages[idx].text) {
                out.skills_prompt += tokens;
            } else if is_mcp_prompt_text(&messages[idx].text) {
                out.mcp_prompt += tokens;
            } else {
                out.user_prompt += tokens;
            }
            idx += 1;
        }
    }
    for message in &messages[idx..] {
        let tokens = message.estimate_tokens() as usize;
        match message.role {
            Role::System => out.system_prompt += tokens,
            Role::User if message.synthetic && is_compaction_anchor_text(&message.text) => {
                out.cold_summary += tokens;
            }
            Role::User => out.user_request += tokens,
            Role::Assistant => out.model_output += tokens,
            Role::Tool => out.tool_result += tokens,
        }
    }
    out
}

pub fn estimate_request_breakdown(
    messages: &[Message],
    tools: &[ToolDef],
) -> RequestBreakdownEstimate {
    let refs: Vec<&Message> = messages.iter().collect();
    let mut estimate = estimate_messages_breakdown(&refs, true);
    estimate.tool_defs = estimate_tool_defs_tokens(tools);
    estimate
}

/// Normalize estimated buckets to the authoritative provider prompt so they
/// always add up to `prompt_tokens` (the input number shown in the UI).
pub fn normalize_breakdown(
    raw: RequestBreakdownEstimate,
    prompt_tokens: usize,
) -> ContextBreakdown {
    let raw_total = raw.system_prompt
        + raw.user_prompt
        + raw.skills_prompt
        + raw.mcp_prompt
        + raw.tool_defs
        + raw.user_request
        + raw.model_output
        + raw.tool_result
        + raw.cold_summary;
    if prompt_tokens == 0 {
        return ContextBreakdown {
            prompt: raw_total,
            system_prompt: raw.system_prompt,
            user_prompt: raw.user_prompt,
            skills_prompt: raw.skills_prompt,
            mcp_prompt: raw.mcp_prompt,
            tool_defs: raw.tool_defs,
            user_request: raw.user_request,
            model_output: raw.model_output,
            tool_result: raw.tool_result,
            cold_summary: raw.cold_summary,
            other: 0,
        };
    }
    let fixed_raw =
        raw.system_prompt + raw.user_prompt + raw.skills_prompt + raw.mcp_prompt + raw.tool_defs;
    let (system_prompt, user_prompt, skills_prompt, mcp_prompt, tool_defs) =
        if fixed_raw > prompt_tokens {
            let mut system = prompt_tokens.saturating_mul(raw.system_prompt) / fixed_raw;
            let mut user = prompt_tokens.saturating_mul(raw.user_prompt) / fixed_raw;
            let mut skills = prompt_tokens.saturating_mul(raw.skills_prompt) / fixed_raw;
            let mut mcp = prompt_tokens.saturating_mul(raw.mcp_prompt) / fixed_raw;
            let mut tools = prompt_tokens.saturating_mul(raw.tool_defs) / fixed_raw;
            let remainder = prompt_tokens
                .saturating_sub(system)
                .saturating_sub(user)
                .saturating_sub(skills)
                .saturating_sub(mcp)
                .saturating_sub(tools);
            if remainder > 0 {
                if raw.tool_defs > 0 {
                    tools += remainder;
                } else if raw.system_prompt > 0 {
                    system += remainder;
                } else if raw.user_prompt > 0 {
                    user += remainder;
                } else if raw.mcp_prompt > 0 {
                    mcp += remainder;
                } else {
                    skills += remainder;
                }
            }
            (system, user, skills, mcp, tools)
        } else {
            (
                raw.system_prompt,
                raw.user_prompt,
                raw.skills_prompt,
                raw.mcp_prompt,
                raw.tool_defs,
            )
        };
    let fixed = system_prompt + user_prompt + skills_prompt + mcp_prompt + tool_defs;
    let remaining = prompt_tokens.saturating_sub(fixed);
    let cold_summary = raw.cold_summary.min(remaining);
    let pool = remaining - cold_summary;
    let conv_raw = raw.user_request + raw.model_output + raw.tool_result;
    let (user_request, model_output, tool_result, other) = if pool == 0 {
        (0, 0, 0, 0)
    } else if conv_raw == 0 {
        (0, 0, 0, pool)
    } else {
        let mut user_request = pool.saturating_mul(raw.user_request) / conv_raw;
        let mut model_output = pool.saturating_mul(raw.model_output) / conv_raw;
        let mut tool_result = pool.saturating_mul(raw.tool_result) / conv_raw;
        let remainder = pool - (user_request + model_output + tool_result);
        if remainder > 0 {
            if raw.tool_result > 0 {
                tool_result += remainder;
            } else if raw.model_output > 0 {
                model_output += remainder;
            } else {
                user_request += remainder;
            }
        }
        (user_request, model_output, tool_result, 0)
    };
    ContextBreakdown {
        prompt: prompt_tokens,
        system_prompt,
        user_prompt,
        skills_prompt,
        mcp_prompt,
        tool_defs,
        user_request,
        model_output,
        tool_result,
        cold_summary,
        other,
    }
}

pub(crate) fn current_parts_snapshot(parts: &CodingParts) -> Option<SessionSnapshot> {
    let binding = parts.session.as_ref()?;
    binding.manager.load_snapshot(&binding.id).ok()
}

pub(crate) fn estimate_text_block_tokens(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        (text.len() / 4).max(1) + 4
    }
}

/// Mirror [`Conversation::model_history`] filtering on a raw message slice
/// without cloning every retained [`Message`].
fn is_wire_history_message(message: &Message) -> bool {
    message.is_wire_forwarded()
}

/// Mirror [`Conversation::last_pressure`] on a raw snapshot slice so `/context`
/// on a resumed session recovers persisted occupancy before the first live turn.
fn snapshot_last_used_tokens(messages: &[Message]) -> u32 {
    messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .filter_map(|m| m.meta.as_ref())
        .find(|meta| !meta.anchor_stale && meta.finish_reason != "incomplete")
        .map(|meta| {
            // Mirror kernel `anchored_context_tokens`: full occupancy is the
            // response's `prompt + completion`, with prompt-only `used_tokens`
            // only as a fallback when the provider reported no prompt usage.
            if meta.tokens.prompt > 0 {
                meta.tokens.prompt.saturating_add(meta.tokens.completion)
            } else {
                meta.used_tokens
            }
        })
        .unwrap_or(0)
}

fn join_non_empty_blocks<'a>(blocks: impl Iterator<Item = &'a str>) -> String {
    blocks
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Compute [`RuntimeContextStats`] from prepared coding parts, active config,
/// optional session snapshot, and optional live provider token usage.
pub fn compute_runtime_context_stats(
    parts: &CodingParts,
    config: &CodingAgentConfig,
    latest_snapshot: Option<&SessionSnapshot>,
    observed_used_tokens: u32,
) -> RuntimeContextStats {
    let resumed_snapshot = if latest_snapshot.is_none() {
        parts.runtime_resume()
    } else {
        None
    };
    let disk_snapshot = if latest_snapshot.is_none() && resumed_snapshot.is_none() {
        current_parts_snapshot(parts)
    } else {
        None
    };
    let snapshot = latest_snapshot
        .or(resumed_snapshot)
        .or(disk_snapshot.as_ref());

    let tool_defs_tokens = parts
        .mounted_tools()
        .map(|tools| tools.snapshot().defs_token_estimate() as usize)
        .unwrap_or(0);

    compute_snapshot_context_stats(
        snapshot,
        || parts.baseline_system_blocks(config),
        tool_defs_tokens,
        config.context_window,
        &config.model,
        config.working_dir.clone(),
        observed_used_tokens,
    )
}

/// Pure calculation of [`RuntimeContextStats`] from snapshot messages and
/// lazily evaluated baseline system blocks.
pub fn compute_snapshot_context_stats<F>(
    snapshot: Option<&SessionSnapshot>,
    baseline_blocks: F,
    tool_defs_tokens: usize,
    context_window: u32,
    model: &str,
    working_dir: PathBuf,
    observed_used_tokens: u32,
) -> RuntimeContextStats
where
    F: FnOnce() -> Vec<String>,
{
    let (
        system_prompt,
        system_tokens,
        cold_zone_tokens,
        est_non_sys_tokens,
        total_messages,
        snapshot_used_tokens,
        raw_breakdown,
    ) = if let Some(snapshot) = snapshot {
        let messages = &snapshot.messages;
        let wire: Vec<&Message> = messages
            .iter()
            .filter(|m| is_wire_history_message(m))
            .collect();

        let lead_system = wire.iter().take_while(|m| m.role == Role::System).count();
        let (system_prompt, system_tokens, frozen_end, mut raw_breakdown) = if lead_system > 0 {
            let mut end = lead_system;
            // Include the v2 frozen synthetic user prefix (skills, MCP, memory,
            // preferences, project instructions) before the first real prompt or anchor.
            while end < wire.len()
                && wire[end].role == Role::User
                && wire[end].synthetic
                && !is_compaction_anchor_text(&wire[end].text)
            {
                end += 1;
            }
            let prompt = join_non_empty_blocks(wire[..end].iter().map(|m| m.text.as_str()));
            let tokens: usize = wire[..end]
                .iter()
                .map(|m| m.estimate_tokens() as usize)
                .sum();
            (
                prompt,
                tokens,
                end,
                estimate_messages_breakdown(&wire, true),
            )
        } else {
            let blocks = baseline_blocks();
            let prompt = join_non_empty_blocks(blocks.iter().map(String::as_str));
            let tokens: usize = blocks
                .iter()
                .map(|block| estimate_text_block_tokens(block))
                .sum();
            let mut breakdown = estimate_messages_breakdown(&wire, false);
            breakdown.system_prompt = tokens;
            (prompt, tokens, 0, breakdown)
        };
        raw_breakdown.tool_defs = tool_defs_tokens;

        let non_frozen = &wire[frozen_end..];
        let v2_cold_tokens: usize = non_frozen
            .iter()
            .filter(|m| m.role == Role::User && m.synthetic && is_compaction_anchor_text(&m.text))
            .map(|m| m.estimate_tokens() as usize)
            .sum();
        let legacy_cold_tokens: usize = messages
            .iter()
            .filter(|m| m.internal_origin.as_deref() == Some(LEGACY_COLD_SUMMARY_ORIGIN))
            .map(|m| m.estimate_tokens() as usize)
            .sum();
        // Legacy cold summaries predate the v2 wire projection: they are stored with
        // an `internal_origin` and are NOT sent anymore. Only count them while there
        // is no live v2 usage to anchor the report; once a provider reports usage,
        // the wire is authoritative and counting them would overstate the cold zone
        // (and understate the messages bucket via `sent - cold`).
        let legacy_cold_counts = observed_used_tokens == 0;
        let cold_tokens = v2_cold_tokens.saturating_add(if legacy_cold_counts {
            legacy_cold_tokens
        } else {
            0
        });

        let wire_non_frozen_tokens: usize = non_frozen
            .iter()
            .map(|m| m.estimate_tokens() as usize)
            .sum();
        let est_non_frozen_tokens = wire_non_frozen_tokens.saturating_add(if legacy_cold_counts {
            legacy_cold_tokens
        } else {
            0
        });
        let msg_count = non_frozen.len();
        let snapshot_used = snapshot_last_used_tokens(messages);

        (
            system_prompt,
            system_tokens,
            cold_tokens,
            est_non_frozen_tokens,
            msg_count,
            snapshot_used,
            raw_breakdown,
        )
    } else {
        let blocks = baseline_blocks();
        let prompt = join_non_empty_blocks(blocks.iter().map(String::as_str));
        let tokens: usize = blocks
            .iter()
            .map(|block| estimate_text_block_tokens(block))
            .sum();
        (
            prompt,
            tokens,
            0,
            0,
            0,
            0,
            RequestBreakdownEstimate {
                system_prompt: tokens,
                tool_defs: tool_defs_tokens,
                ..RequestBreakdownEstimate::default()
            },
        )
    };

    let used_tokens = if observed_used_tokens > 0 {
        observed_used_tokens
    } else {
        snapshot_used_tokens
    };

    // Keep the report internally consistent: `system + tool_defs + sent` must equal
    // the authoritative `used_tokens` whenever one exists. Provider usage can be
    // smaller than our fixed-overhead estimate on a short first turn with a large
    // tool catalog; scale the estimates down instead of letting the buckets exceed
    // the real prompt size. `cold` is part of `sent`, so clamp it there too.
    let used = used_tokens as usize;
    let (system_tokens, tool_defs_tokens) = if used > 0 {
        let overhead = system_tokens.saturating_add(tool_defs_tokens);
        if overhead > used {
            let scaled_system = if overhead == 0 {
                0
            } else {
                used.saturating_mul(system_tokens) / overhead
            };
            (scaled_system, used.saturating_sub(scaled_system))
        } else {
            (system_tokens, tool_defs_tokens)
        }
    } else {
        (system_tokens, tool_defs_tokens)
    };
    let overhead = system_tokens.saturating_add(tool_defs_tokens);
    let sent_tokens = if used > 0 {
        used.saturating_sub(overhead)
    } else {
        est_non_sys_tokens
    };
    let cold_zone_tokens = cold_zone_tokens.min(sent_tokens);

    let utilization = if context_window > 0 {
        (used_tokens as f32 / context_window as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let breakdown = normalize_breakdown(raw_breakdown, used_tokens as usize);

    RuntimeContextStats {
        context_window,
        used_tokens,
        utilization,
        model: model.to_string(),
        working_dir,
        system_tokens,
        tool_defs_tokens,
        cold_zone_tokens,
        sent_tokens,
        total_messages,
        system_prompt,
        breakdown,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use jeikcode_kernel::message::{
        Conversation, Message, MessageMeta, SessionSnapshot, LEGACY_COLD_SUMMARY_ORIGIN,
        LEGACY_COLD_SUMMARY_PREFIX, TURN_DIAGNOSTIC_ORIGIN,
    };
    use jeikcode_kernel::stream::TokenUsage;

    use super::{compute_snapshot_context_stats, estimate_request_breakdown, normalize_breakdown};

    #[test]
    fn baseline_snapshot_reports_system_and_zero_messages() {
        let stats = compute_snapshot_context_stats(
            None,
            || {
                vec![
                    "Persona block".to_string(),
                    "Tool rules".to_string(),
                    String::new(),
                    "Env block".to_string(),
                ]
            },
            4_200,
            1_000_000,
            "test-model",
            PathBuf::from("."),
            0,
        );
        assert!(stats.system_tokens > 0);
        assert_eq!(stats.tool_defs_tokens, 4_200);
        assert!(stats.system_prompt.contains("Persona block"));
        assert_eq!(stats.cold_zone_tokens, 0);
        assert_eq!(stats.sent_tokens, 0);
        assert_eq!(stats.total_messages, 0);
    }

    #[test]
    fn uncompacted_snapshot_keeps_frozen_prefix_in_system_and_cold_zone_at_zero() {
        let sys_msg = Message::system("You are a coding assistant.");
        let frozen_memory = Message::synthetic_user("<memory>\nRemember Rust rules.\n</memory>");
        let first_user = Message::user("Fix the context breakdown bug.");
        let reply = Message::assistant("Sure, inspecting runtime stats.", Vec::new());
        let expected_sys_tokens =
            sys_msg.estimate_tokens() as usize + frozen_memory.estimate_tokens() as usize;
        let snap = SessionSnapshot::new(vec![sys_msg, frozen_memory, first_user, reply]);
        let tool_defs_tokens = 3_000;
        let observed = (expected_sys_tokens + tool_defs_tokens + 4_500) as u32;

        let stats = compute_snapshot_context_stats(
            Some(&snap),
            || unreachable!("snapshot already contains leading system message"),
            tool_defs_tokens,
            1_000_000,
            "test-model",
            PathBuf::from("."),
            observed,
        );
        assert_eq!(stats.used_tokens, observed);
        assert_eq!(stats.system_tokens, expected_sys_tokens);
        assert_eq!(stats.tool_defs_tokens, tool_defs_tokens);
        assert_eq!(
            stats.cold_zone_tokens, 0,
            "frozen prefix and first real user must not be billed as cold zone"
        );
        assert_eq!(stats.total_messages, 2);
        assert!(stats.system_prompt.contains("You are a coding assistant."));
        assert!(stats.system_prompt.contains("Remember Rust rules."));
        assert_eq!(
            stats.system_tokens + stats.tool_defs_tokens + stats.sent_tokens,
            observed as usize
        );
    }

    #[test]
    fn cold_zone_counts_compaction_anchors_and_legacy_cold_summaries_only() {
        let sys_msg = Message::system("System persona");
        let frozen = Message::synthetic_user("=== AVAILABLE SKILLS\n- rust");
        let first_user = Message::user("Keep going");
        let anchor = Message::synthetic_user(
            "<!-- jeikcode:anchor v1 -->\n[Compressed summary]\nEarlier files inspected.",
        );
        let legacy_cold = Message {
            internal_origin: Some(LEGACY_COLD_SUMMARY_ORIGIN.to_string()),
            ..Message::synthetic_user(format!("{LEGACY_COLD_SUMMARY_PREFIX}Legacy summary."))
        };
        let recent_reply = Message::assistant("Working on it.", Vec::new());
        let expected_cold =
            anchor.estimate_tokens() as usize + legacy_cold.estimate_tokens() as usize;
        let snap = SessionSnapshot::new(vec![
            sys_msg,
            frozen,
            first_user,
            anchor,
            legacy_cold,
            recent_reply,
        ]);

        let stats = compute_snapshot_context_stats(
            Some(&snap),
            || unreachable!("snapshot already contains leading system message"),
            1_000,
            200_000,
            "test-model",
            PathBuf::from("."),
            0,
        );
        assert_eq!(stats.cold_zone_tokens, expected_cold);
        // Frozen block stays in system_tokens/system_prompt; legacy internal_origin is excluded from wire count.
        assert_eq!(stats.total_messages, 3);
        assert!(stats.system_prompt.contains("AVAILABLE SKILLS"));
    }

    #[test]
    fn resumed_snapshot_recovers_last_pressure_and_matches_model_history_wire_filter() {
        let sys_msg = Message::system("System");
        let user = Message::user("Hi");
        let diagnostic = Message {
            internal_origin: Some(TURN_DIAGNOSTIC_ORIGIN.to_string()),
            ..Message::synthetic_user("Previous error notice")
        };
        let internal_note = Message {
            internal_origin: Some("jeikcode.internal_note".to_string()),
            ..Message::synthetic_user("Internal marker")
        };
        let empty_reasoning = Message {
            reasoning: Some("thought only".to_string()),
            ..Message::assistant("", Vec::new())
        };
        let mut assistant = Message::assistant("Final reply.", Vec::new());
        assistant.meta = Some(MessageMeta {
            ctx_window: 200_000,
            used_tokens: 42_000,
            utilization: 0.21,
            tokens: TokenUsage {
                prompt: 42_000,
                completion: 100,
                ..TokenUsage::default()
            },
            ..MessageMeta::default()
        });

        let msgs = vec![
            sys_msg,
            user,
            diagnostic,
            internal_note,
            empty_reasoning,
            assistant,
        ];
        let convo = Conversation {
            messages: msgs.clone(),
            cache_epoch: 0,
            compaction_baseline_tokens: None,
        };
        let expected_wire_non_sys = convo
            .model_history()
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>();
        // Latest gauge anchor is full response occupancy (`prompt + completion`).
        let expected_used = convo.last_context_tokens();

        let snap = SessionSnapshot::new(msgs);
        let stats = compute_snapshot_context_stats(
            Some(&snap),
            || unreachable!("leading system present"),
            2_000,
            200_000,
            "test-model",
            PathBuf::from("."),
            0,
        );

        assert_eq!(stats.used_tokens, expected_used);
        assert_eq!(stats.total_messages, expected_wire_non_sys.len());
        assert_eq!(stats.used_tokens, 42_100);
        assert_eq!(
            stats.system_tokens + stats.tool_defs_tokens + stats.sent_tokens,
            42_100
        );
    }

    #[test]
    fn live_usage_excludes_legacy_cold_summaries_from_the_breakdown() {
        let sys = Message::system("System persona");
        let user = Message::user("Keep going");
        let legacy_cold = Message {
            internal_origin: Some(LEGACY_COLD_SUMMARY_ORIGIN.to_string()),
            ..Message::synthetic_user(format!("{LEGACY_COLD_SUMMARY_PREFIX}Legacy summary."))
        };
        let reply = Message::assistant("Working on it.", Vec::new());
        let snap = SessionSnapshot::new(vec![sys, user, legacy_cold, reply]);
        let observed = 50_000u32;

        let stats = compute_snapshot_context_stats(
            Some(&snap),
            || unreachable!("leading system present"),
            5_000,
            200_000,
            "test-model",
            PathBuf::from("."),
            observed,
        );

        assert_eq!(
            stats.cold_zone_tokens, 0,
            "legacy cold summaries are not on the v2 wire once live usage exists"
        );
        assert_eq!(
            stats.system_tokens + stats.tool_defs_tokens + stats.sent_tokens,
            observed as usize
        );
    }

    #[test]
    fn breakdown_clamps_to_observed_usage_when_fixed_overhead_is_larger() {
        let snap =
            SessionSnapshot::new(vec![Message::system("System persona"), Message::user("Hi")]);
        let observed = 1_000u32;

        let stats = compute_snapshot_context_stats(
            Some(&snap),
            || unreachable!("leading system present"),
            50_000,
            200_000,
            "test-model",
            PathBuf::from("."),
            observed,
        );

        assert_eq!(stats.used_tokens, observed);
        assert_eq!(stats.sent_tokens, 0);
        assert_eq!(
            stats.system_tokens + stats.tool_defs_tokens,
            observed as usize,
            "overhead must be scaled down so the buckets never exceed real usage"
        );
        assert_eq!(stats.cold_zone_tokens, 0);
        assert_eq!(stats.breakdown.prompt, observed as usize);
    }

    #[test]
    fn request_breakdown_classifies_frozen_user_prompt_and_aligns_to_prompt() {
        let sys = Message::system("System persona");
        let user_prompt = Message::synthetic_user(
            "<user_preferences>\nPrefer concise answers.\n</user_preferences>",
        );
        let first_user = Message::user("Fix it");
        let assistant = Message::assistant("Done", Vec::new());
        let tool_result = Message::tool_result("call-1", "ok", false);
        let messages = vec![sys, user_prompt, first_user, assistant, tool_result];
        let tools = vec![jeikcode_kernel::tool::ToolDef {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object"}),
        }];
        let estimate = estimate_request_breakdown(&messages, &tools);
        assert_eq!(
            estimate.system_prompt,
            messages[0].estimate_tokens() as usize
        );
        assert_eq!(estimate.user_prompt, messages[1].estimate_tokens() as usize);
        assert_eq!(
            estimate.user_request,
            messages[2].estimate_tokens() as usize
        );
        assert_eq!(
            estimate.model_output,
            messages[3].estimate_tokens() as usize
        );
        assert_eq!(estimate.tool_result, messages[4].estimate_tokens() as usize);
        assert!(estimate.tool_defs > 0);

        let breakdown = normalize_breakdown(estimate, 1_000);
        assert_eq!(breakdown.prompt, 1_000);
        assert_eq!(breakdown.skills_prompt, 0);
        assert_eq!(breakdown.mcp_prompt, 0);
        assert_eq!(
            breakdown.system_prompt
                + breakdown.user_prompt
                + breakdown.skills_prompt
                + breakdown.mcp_prompt
                + breakdown.tool_defs
                + breakdown.user_request
                + breakdown.model_output
                + breakdown.tool_result
                + breakdown.cold_summary
                + breakdown.other,
            1_000
        );
    }

    #[test]
    fn request_breakdown_separates_skills_and_mcp_from_user_prompt() {
        let sys = Message::system("System persona");
        let skills =
            Message::synthetic_user("<available_skills>\n- rust: Rust skill\n</available_skills>");
        let mcp = Message::synthetic_user(
            "<mcp_server_instructions>\n- rea: Reverse engineering\n</mcp_server_instructions>",
        );
        let prefs = Message::synthetic_user(
            "<user_preferences>\nPrefer concise answers.\n</user_preferences>",
        );
        let first_user = Message::user("Fix it");
        let messages = vec![sys, skills, mcp, prefs, first_user];
        let tools = vec![jeikcode_kernel::tool::ToolDef {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object"}),
        }];

        let estimate = estimate_request_breakdown(&messages, &tools);
        assert_eq!(
            estimate.system_prompt,
            messages[0].estimate_tokens() as usize
        );
        assert_eq!(
            estimate.skills_prompt,
            messages[1].estimate_tokens() as usize
        );
        assert_eq!(estimate.mcp_prompt, messages[2].estimate_tokens() as usize);
        assert_eq!(estimate.user_prompt, messages[3].estimate_tokens() as usize);
        assert_eq!(
            estimate.user_request,
            messages[4].estimate_tokens() as usize
        );

        let normal = normalize_breakdown(estimate, 1_000);
        assert_eq!(
            normal.system_prompt
                + normal.user_prompt
                + normal.skills_prompt
                + normal.mcp_prompt
                + normal.tool_defs
                + normal.user_request
                + normal.model_output
                + normal.tool_result
                + normal.cold_summary
                + normal.other,
            1_000
        );
        assert_eq!(normal.skills_prompt, estimate.skills_prompt);
        assert_eq!(normal.mcp_prompt, estimate.mcp_prompt);

        let clamped = normalize_breakdown(estimate, 10);
        assert_eq!(
            clamped.system_prompt
                + clamped.user_prompt
                + clamped.skills_prompt
                + clamped.mcp_prompt
                + clamped.tool_defs
                + clamped.user_request
                + clamped.model_output
                + clamped.tool_result
                + clamped.cold_summary
                + clamped.other,
            10
        );

        let no_skills_no_mcp = super::RequestBreakdownEstimate {
            system_prompt: 40,
            user_prompt: 30,
            skills_prompt: 0,
            mcp_prompt: 0,
            tool_defs: 0,
            user_request: 0,
            model_output: 0,
            tool_result: 0,
            cold_summary: 0,
        };
        let clamped_absent = normalize_breakdown(no_skills_no_mcp, 5);
        assert_eq!(clamped_absent.skills_prompt, 0);
        assert_eq!(clamped_absent.mcp_prompt, 0);
        assert_eq!(
            clamped_absent.system_prompt + clamped_absent.user_prompt + clamped_absent.tool_defs,
            5
        );
    }
}
