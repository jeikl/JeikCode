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
}
