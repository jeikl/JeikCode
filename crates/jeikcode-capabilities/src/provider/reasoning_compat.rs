//! Unified reasoning compatibility abstraction shared by all protocol adapters.
//!
//! A provider/model can differ in two related dimensions:
//!   1. request control: how "thinking off" / effort values are spelled on wire;
//!   2. history replay: whether prior reasoning blocks/signatures can be echoed.
//!
//! Both failures are schema/capability mismatches, so both are resolved by the
//! same capability profile → wire-plan → deterministic recovery → persist path.

use std::time::{SystemTime, UNIX_EPOCH};

use jeikcode_kernel::provider::ChatOptions;
use jeikcode_kernel::stream::ProviderError;
use serde::{Deserialize, Serialize};

use super::thinking;

/// TTL for `probe_400`-learned global provider capabilities (7 days).
/// Explicit `config` overrides never expire.
pub(crate) const PROBE_CAPABILITY_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Whether a learned `probe_400` profile has passed [`PROBE_CAPABILITY_TTL_MS`].
/// `config` and `legacy` entries (or entries without a timestamp) never expire.
pub(crate) fn is_probe_profile_expired(profile: &ReasoningCompatProfile, now_ms: u64) -> bool {
    if profile.source.as_deref() != Some("probe_400") {
        return false;
    }
    let Some(verified_at_ms) = profile.verified_at_ms.filter(|&ts| ts > 0) else {
        return false;
    };
    now_ms > verified_at_ms && now_ms.saturating_sub(verified_at_ms) >= PROBE_CAPABILITY_TTL_MS
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(crate) struct ReasoningCompatProfile {
    /// Wire spelling/mechanism for disabled thinking:
    /// `"none"`, `"off"`, `"omit"`, `"thinking_disabled"`, `"budget_zero"`, ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_wire: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reasoning_mandatory: bool,
    /// Replay policy override learned from provider errors/successes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_signature_bypass: Option<String>,
    /// History replay dialect (`"include"` / `"exclude"`): whether prior-turn
    /// assistant reasoning is echoed back on the wire. Overrides the protocol
    /// default when the user has not pinned `reasoning_history` explicitly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_echo: Option<String>,
    /// Strict gateway capability: every assistant history message must carry a
    /// reasoning field (placeholder when no real reasoning was captured).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_assistant_field: Option<bool>,
    /// Learned gateway capability: endpoint explicitly rejects the tool `strict` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_unsupported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at_ms: Option<u64>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ReasoningCompatProfile {
    pub(crate) fn touched_by_probe(&mut self) {
        self.source = Some("probe_400".to_string());
        self.verified_at_ms = Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OffRecovery {
    /// Wire value/mechanism that should be retried.
    pub wire: String,
    pub allowed: Vec<String>,
    pub reasoning_mandatory: bool,
}

/// Deterministic recovery for a 400/422 rejection of a request that asked for
/// disabled thinking. This is shared by Chat, Responses, Anthropic and Gemini.
pub(crate) fn recover_off_wire_error(
    err: &ProviderError,
    options: &ChatOptions,
    protocol: &str,
    attempted_wire: Option<&str>,
) -> Option<OffRecovery> {
    if !matches!(err.http_status, Some(400) | Some(422))
        || !thinking::is_effort_off(options.reasoning_effort.as_ref())
    {
        return None;
    }
    let message = err.message.to_ascii_lowercase();

    if let Some(allowed) = thinking::allowed_reasoning_values(&err.message) {
        let attempted = attempted_wire.unwrap_or("none");
        let mut candidates: Vec<&str> = Vec::new();
        if protocol == "openai_chat" || protocol == "openai_responses" {
            if attempted.eq_ignore_ascii_case("none") {
                candidates.extend(["off", "none"]);
            } else {
                candidates.extend(["none", "off"]);
            }
        } else {
            candidates.extend(["off", "none"]);
        }
        candidates.extend(["minimal", "low", "medium", "high", "xhigh", "max", "ultra"]);
        let chosen = candidates
            .into_iter()
            .find(|value| allowed.iter().any(|item| item == value));
        if let Some(wire) = chosen {
            let mandatory = !allowed.iter().any(|v| v == "off" || v == "none");
            return Some(OffRecovery {
                wire: wire.to_string(),
                allowed,
                reasoning_mandatory: mandatory,
            });
        }
    }

    match protocol {
        "anthropic" => {
            if message.contains("thinking")
                && (message.contains("disabled")
                    || message.contains("adaptive")
                    || message.contains("between_tools")
                    || message.contains("not supported")
                    || message.contains("unsupported"))
            {
                return Some(OffRecovery {
                    wire: "omit".to_string(),
                    allowed: Vec::new(),
                    reasoning_mandatory: false,
                });
            }
        }
        "gemini" => {
            if message.contains("thinking")
                || message.contains("thinkingbudget")
                || message.contains("thinkinglevel")
                || message.contains("thinkingconfig")
            {
                let wire = if message.contains("budget") {
                    "omit"
                } else if message.contains("minimal") {
                    "minimal"
                } else {
                    "low"
                };
                return Some(OffRecovery {
                    wire: wire.to_string(),
                    allowed: Vec::new(),
                    reasoning_mandatory: wire != "omit",
                });
            }
        }
        _ => {}
    }
    None
}

/// Default replay policy for a history/target relationship. This is the single
/// policy truth; adapters execute it rather than inventing their own fallbacks.
pub(crate) fn default_replay_policy(
    same_model: bool,
    same_protocol_same_host: bool,
    has_foreign_signature: bool,
) -> &'static str {
    if same_model {
        "raw_signed"
    } else if same_protocol_same_host {
        "try_raw_then_generic_then_strip"
    } else if has_foreign_signature {
        "foreign_optimistic_then_strip"
    } else {
        "strip_foreign_signatures"
    }
}

pub(crate) fn policy_allows_raw_signed(policy: &str) -> bool {
    matches!(
        policy,
        "raw_signed" | "try_raw_then_generic_then_strip" | "foreign_optimistic_then_strip"
    )
}

pub(crate) fn policy_requires_foreign_strip(policy: &str) -> bool {
    matches!(policy, "strip_foreign_signatures" | "strip_all_signatures")
}

fn mentions_reasoning_history(message: &str) -> bool {
    if message.contains("reasoning_effort") || message.contains("reasoning effort") {
        return false;
    }
    message.contains("reasoning_content")
        || message.contains("reasoning content")
        || message.contains("reasoning_details")
        || message.contains("reasoning details")
        || message.contains("thought_signature")
        || message.contains("thought signature")
        || message.contains("thinking block")
        || message.contains("thinking_block")
        || message.contains("reasoning")
        || (message.contains("thinking")
            && !message.contains("thinking_type")
            && !message.contains("thinkingbudget")
            && !message.contains("thinkinglevel")
            && !message.contains("thinkingconfig"))
}

fn has_rejection_wording(message: &str) -> bool {
    [
        "not allowed",
        "is not permitted",
        "are not permitted",
        "extra inputs",
        "extra_forbidden",
        "not supported",
        "unsupported",
        "unexpected",
        "unrecognized",
        "unknown field",
        "unknown name",
        "invalid",
        "must not",
        "should not",
        "not permitted",
        "disallowed",
        "does not support",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn has_missing_required_wording(message: &str) -> bool {
    [
        "is required",
        "field required",
        "missing required",
        "missing field",
        "must be provided",
        "must include",
        "must contain",
        "cannot be empty",
        "must not be empty",
        "is empty",
        "at least one",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

/// Single shared decision for a 400/422 historical-reasoning rejection across
/// all four protocol adapters. Prevents cross-protocol/foreign history incidents
/// and ambiguous parameter errors from poisoning a model's global profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryRejectAction {
    /// History contains foreign/cross-protocol/other-model reasoning blocks.
    /// Return the error to the kernel so its two-phase `rejected_for` flow
    /// isolates only the foreign blocks without touching session/global state.
    RejectForeignBlocksOnly,
    /// Pure own-scope history, but the rejection wording is ambiguous
    /// (e.g. bare `"reasoning"` + bare `"invalid"`). Exclude for this session only.
    SessionExcludeOnly,
    /// Pure own-scope history with high-confidence field-level rejection.
    /// Exclude for this session and promote to the global profile (with TTL).
    PromoteGlobalExclude,
}

fn has_explicit_history_field_name(message: &str) -> bool {
    [
        "reasoning_content",
        "reasoning content",
        "reasoning_details",
        "reasoning details",
        "encrypted_content",
        "encrypted content",
        "thought_signature",
        "thought signature",
        "thinking block",
        "thinking_block",
        "messages[",
        "input[",
        "contents[",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn has_high_confidence_rejection_wording(message: &str) -> bool {
    [
        "not allowed",
        "is not permitted",
        "are not permitted",
        "extra inputs",
        "extra_forbidden",
        "not supported",
        "unsupported",
        "unexpected",
        "unrecognized",
        "unknown field",
        "unknown name",
        "must not",
        "should not",
        "not permitted",
        "disallowed",
        "does not support",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn is_non_history_reasoning_param_error(message: &str) -> bool {
    [
        "reasoning.summary",
        "reasoning_summary",
        "reasoning.effort",
        "reasoning_effort",
        "reasoning effort",
        "reasoning_parameter",
        "reasoning parameter",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

/// Deterministic 400/422 classifier: the provider rejected echoed historical
/// reasoning (e.g. `reasoning_content` / `thinking` / `reasoning_details`).
pub(crate) fn is_reasoning_history_rejection(err: &ProviderError) -> bool {
    if !matches!(err.http_status, Some(400) | Some(422)) || err.is_context_overflow() {
        return false;
    }
    let message = err.message.to_ascii_lowercase();
    if is_non_history_reasoning_param_error(&message) {
        return false;
    }
    mentions_reasoning_history(&message)
        && has_rejection_wording(&message)
        && !has_missing_required_wording(&message)
        && !message.contains("one of")
}

/// Unified history-rejection scoping classifier shared by Chat, Responses,
/// Anthropic, and Gemini.
pub(crate) fn classify_history_rejection(
    err: &ProviderError,
    has_foreign_or_cross_model_reasoning: bool,
) -> Option<HistoryRejectAction> {
    if !is_reasoning_history_rejection(err) {
        return None;
    }
    if has_foreign_or_cross_model_reasoning {
        return Some(HistoryRejectAction::RejectForeignBlocksOnly);
    }
    let message = err.message.to_ascii_lowercase();
    if has_explicit_history_field_name(&message) && has_high_confidence_rejection_wording(&message)
    {
        Some(HistoryRejectAction::PromoteGlobalExclude)
    } else {
        Some(HistoryRejectAction::SessionExcludeOnly)
    }
}

/// Deterministic 400/422 classifier: upstream rejected optional prompt-cache TTL
/// fields (`prompt_cache_retention` or `prompt_cache_options`).
pub(crate) fn is_prompt_cache_ttl_rejected(err: &ProviderError) -> bool {
    if !matches!(err.http_status, Some(400) | Some(422)) {
        return false;
    }
    let message = err.message.to_ascii_lowercase();
    (message.contains("prompt_cache_retention") || message.contains("prompt_cache_options"))
        && has_rejection_wording(&message)
}

/// Deterministic 400/422 classifier: an assistant history message is missing a
/// strictly required reasoning field. Callers retry with the protocol's minimal
/// placeholder and persist `ReasoningCompatProfile.require_assistant_field`.
pub(crate) fn is_reasoning_field_required_error(err: &ProviderError) -> bool {
    if !matches!(err.http_status, Some(400) | Some(422)) || err.is_context_overflow() {
        return false;
    }
    let message = err.message.to_ascii_lowercase();
    mentions_reasoning_history(&message)
        && !message.contains("one of")
        && has_missing_required_wording(&message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::provider::ReasoningEffort;
    use jeikcode_kernel::stream::ProviderError;

    fn err(status: u16, message: &str) -> ProviderError {
        ProviderError {
            http_status: Some(status),
            message: message.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn learns_off_from_allowed_enum_and_marks_mandatory_when_needed() {
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Off);
        let e = err(
            400,
            r#"Invalid option: expected one of "off"|"low"|"medium"|"high"|"xhigh"|"max""#,
        );
        let recovery = recover_off_wire_error(&e, &opts, "openai_chat", Some("none")).unwrap();
        assert_eq!(recovery.wire, "off");
        assert!(!recovery.reasoning_mandatory);

        let e2 = err(400, r#"expected one of "low"|"high""#);
        let recovery2 = recover_off_wire_error(&e2, &opts, "openai_chat", Some("none")).unwrap();
        assert_eq!(recovery2.wire, "low");
        assert!(recovery2.reasoning_mandatory);
    }

    #[test]
    fn replay_policy_matrix_covers_same_model_same_host_and_foreign() {
        assert_eq!(default_replay_policy(true, false, true), "raw_signed");
        assert_eq!(
            default_replay_policy(false, true, false),
            "try_raw_then_generic_then_strip"
        );
        assert_eq!(
            default_replay_policy(false, false, true),
            "foreign_optimistic_then_strip"
        );
        assert!(policy_allows_raw_signed("raw_signed"));
        assert!(policy_requires_foreign_strip("strip_all_signatures"));
    }

    #[test]
    fn gemini_allowed_enum_falls_back_to_lowest_legal_level() {
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Off);
        let e = err(
            400,
            r#"Invalid option: expected one of "low"|"high"|"medium""#,
        );
        let recovery = recover_off_wire_error(&e, &opts, "gemini", None).unwrap();
        assert_eq!(recovery.wire, "low");
        assert!(recovery.reasoning_mandatory);
    }

    #[test]
    fn anthropic_and_gemini_get_protocol_specific_fallbacks() {
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Off);
        let a = err(400, "thinking.type.disabled is not supported");
        assert_eq!(
            recover_off_wire_error(&a, &opts, "anthropic", None)
                .unwrap()
                .wire,
            "omit"
        );
        let g = err(400, "thinkingBudget is not supported for this model");
        assert_eq!(
            recover_off_wire_error(&g, &opts, "gemini", None)
                .unwrap()
                .wire,
            "omit"
        );
    }

    #[test]
    fn classifies_history_rejection_and_required_field_separately() {
        let reject = err(
            400,
            "Extra inputs are not permitted: messages[1].reasoning_content",
        );
        assert!(is_reasoning_history_rejection(&reject));
        assert!(!is_reasoning_field_required_error(&reject));

        let required = err(
            400,
            "messages[1].reasoning_content is required for assistant messages",
        );
        assert!(is_reasoning_field_required_error(&required));
        assert!(!is_reasoning_history_rejection(&required));

        // `reasoning_effort` enum errors belong to the off-dialect recovery path.
        let effort = err(400, r#"reasoning_effort: expected one of "low"|"high""#);
        assert!(!is_reasoning_history_rejection(&effort));
        assert!(!is_reasoning_field_required_error(&effort));
        assert!(!is_reasoning_history_rejection(&err(
            401,
            "reasoning_content not allowed"
        )));
    }

    #[test]
    fn classify_history_rejection_separates_foreign_ambiguous_and_high_confidence() {
        let field_err = err(
            400,
            "Extra inputs are not permitted: messages[1].reasoning_content",
        );
        assert_eq!(
            classify_history_rejection(&field_err, true),
            Some(HistoryRejectAction::RejectForeignBlocksOnly)
        );
        assert_eq!(
            classify_history_rejection(&field_err, false),
            Some(HistoryRejectAction::PromoteGlobalExclude)
        );

        let ambiguous = err(400, "invalid reasoning payload");
        assert_eq!(
            classify_history_rejection(&ambiguous, false),
            Some(HistoryRejectAction::SessionExcludeOnly)
        );

        let param_err = err(400, "invalid reasoning.summary value");
        assert_eq!(classify_history_rejection(&param_err, false), None);

        let ttl_err = err(400, "Unrecognized request argument: prompt_cache_options");
        assert!(is_prompt_cache_ttl_rejected(&ttl_err));
        assert!(!is_prompt_cache_ttl_rejected(&err(
            400,
            "invalid temperature"
        )));
    }

    #[test]
    fn probe_profile_ttl_expires_only_probe_400_entries() {
        let mut p = ReasoningCompatProfile::default();
        p.source = Some("probe_400".into());
        p.verified_at_ms = Some(1_000);
        assert!(!is_probe_profile_expired(
            &p,
            1_000 + PROBE_CAPABILITY_TTL_MS - 1
        ));
        assert!(is_probe_profile_expired(
            &p,
            1_000 + PROBE_CAPABILITY_TTL_MS
        ));

        p.source = Some("config".into());
        assert!(!is_probe_profile_expired(
            &p,
            1_000 + PROBE_CAPABILITY_TTL_MS * 10
        ));
    }
}
