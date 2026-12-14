//! Persistent session-local request parameters.
//!
//! These values are deliberately separate from provider/model configuration.
//! A session stores only the fields the user explicitly changed; every request
//! resolves those sparse overrides against the current model configuration.

use serde::{Deserialize, Serialize};
use std::path::Path;

use jeikcode_config::config::Config;

use super::manager::SessionManager;

pub const SESSION_REQUEST_VERSION: u32 = 1;
pub const MAX_SESSION_REQUEST_PARAMS: usize = 256;
pub const MAX_SESSION_REQUEST_BYTES: usize = 1024 * 1024;

/// Where the effective value came from after model defaults were applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRequestSource {
    Session,
    Model,
}

/// Complete, non-empty request parameters consumed by the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveSessionRequest {
    pub model: String,
    pub context_window: u32,
    pub reasoning_history: String,
    pub context_window_source: SessionRequestSource,
    pub reasoning_history_source: SessionRequestSource,
}

/// Sparse, session-local request parameters for one provider selection.
///
/// Missing fields inherit the current model configuration at request time. The
/// stored model id prevents an override from leaking onto a different model if
/// the selection is edited later. This table never writes provider config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRequestOverride {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_history: Option<String>,
}

impl SessionRequestOverride {
    /// Validate the sparse persisted representation.
    pub fn validate(&self) -> Result<(), String> {
        if self.model.trim().is_empty() {
            return Err("session request model must not be empty".into());
        }
        if self.context_window == Some(0) {
            return Err("session context_window must be greater than zero".into());
        }
        if self
            .reasoning_history
            .as_deref()
            .is_some_and(|value| !matches!(value, "include" | "exclude"))
        {
            return Err("session reasoning_history must be include or exclude".into());
        }
        Ok(())
    }
}

/// Resolve sparse session overrides against a model's current defaults.
///
/// `thinking_enabled` mirrors the Anthropic adapter's `thinking` flag. The
/// returned history is always a concrete wire policy, never a third "auto"
/// state; protocol-specific fallback only applies when neither the session nor
/// the model configured an explicit value.
#[allow(clippy::too_many_arguments)]
pub fn resolve_request_params(
    model: &str,
    provider_type: &str,
    base_url: &str,
    reasoning_model: Option<bool>,
    thinking_enabled: Option<bool>,
    model_context_window: u32,
    model_reasoning_history: Option<&str>,
    session_override: Option<&SessionRequestOverride>,
) -> Result<EffectiveSessionRequest, String> {
    let matched_override = session_override.filter(|entry| entry.model == model);
    if let Some(entry) = matched_override {
        entry.validate()?;
    }

    let context_window = matched_override
        .and_then(|entry| entry.context_window)
        .or_else(|| (model_context_window > 0).then_some(model_context_window))
        .ok_or_else(|| "model context_window must be greater than zero".to_string())?;
    let context_window_source = if matched_override
        .and_then(|entry| entry.context_window)
        .is_some()
    {
        SessionRequestSource::Session
    } else {
        SessionRequestSource::Model
    };

    let explicit_history = matched_override
        .and_then(|entry| entry.reasoning_history.as_deref())
        .or(model_reasoning_history);
    let reasoning_history = resolve_reasoning_history(
        provider_type,
        base_url,
        model,
        reasoning_model,
        thinking_enabled,
        explicit_history,
    )?;
    let reasoning_history_source = if matched_override
        .and_then(|entry| entry.reasoning_history.as_deref())
        .is_some()
    {
        SessionRequestSource::Session
    } else {
        SessionRequestSource::Model
    };

    Ok(EffectiveSessionRequest {
        model: model.to_string(),
        context_window,
        reasoning_history: reasoning_history.to_string(),
        context_window_source,
        reasoning_history_source,
    })
}

/// Resolve the current model selection plus one session's persistent overrides.
pub fn resolve_session_request_params(
    config: &Config,
    working_dir: &Path,
    session_id: Option<&str>,
    provider_selection: &str,
) -> Result<EffectiveSessionRequest, String> {
    let resolved = config
        .resolve_model(Some(provider_selection))
        .map_err(|error| format!("resolve provider {provider_selection:?} failed: {error}"))?;
    let session_override = match session_id.map(str::trim).filter(|sid| !sid.is_empty()) {
        Some(sid) => SessionManager::for_project(working_dir)
            .read_session_request_params(sid)
            .map_err(|error| format!("read session request params failed: {error}"))?
            .remove(provider_selection),
        None => None,
    };
    resolve_request_params(
        &resolved.model,
        &resolved.provider_type,
        resolved.base_url.as_deref().unwrap_or_default(),
        resolved.reasoning_model,
        resolved.thinking_enabled,
        resolved.context_window as u32,
        resolved.reasoning_history.as_deref(),
        session_override.as_ref(),
    )
}

fn resolve_reasoning_history(
    provider_type: &str,
    base_url: &str,
    model: &str,
    reasoning_model: Option<bool>,
    thinking_enabled: Option<bool>,
    explicit_history: Option<&str>,
) -> Result<&'static str, String> {
    let policy = crate::provider::ReasoningPolicy::resolve_for_protocol(
        provider_type,
        reasoning_model,
        thinking_enabled,
        explicit_history,
        model,
        base_url,
    )?;
    Ok(if policy == crate::provider::ReasoningPolicy::Include {
        "include"
    } else {
        "exclude"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn override_for(model: &str) -> SessionRequestOverride {
        SessionRequestOverride {
            model: model.into(),
            context_window: None,
            reasoning_history: None,
        }
    }

    #[test]
    fn sparse_override_inherits_model_defaults_and_stays_complete() {
        let effective = resolve_request_params(
            "step-5",
            "openai",
            "https://example.test/v1",
            Some(true),
            None,
            262_144,
            Some("exclude"),
            Some(&SessionRequestOverride {
                model: "step-5".into(),
                context_window: Some(327_680),
                reasoning_history: None,
            }),
        )
        .unwrap();
        assert_eq!(effective.context_window, 327_680);
        assert_eq!(
            effective.context_window_source,
            SessionRequestSource::Session
        );
        assert_eq!(effective.reasoning_history, "exclude");
        assert_eq!(
            effective.reasoning_history_source,
            SessionRequestSource::Model
        );
    }

    #[test]
    fn model_id_mismatch_never_leaks_an_override() {
        let effective = resolve_request_params(
            "new-model",
            "openai",
            "https://example.test/v1",
            Some(true),
            None,
            262_144,
            Some("exclude"),
            Some(&override_for("old-model")),
        )
        .unwrap();
        assert_eq!(effective.context_window, 262_144);
        assert_eq!(effective.context_window_source, SessionRequestSource::Model);
    }

    #[test]
    fn protocol_fallback_is_concrete_and_respects_explicit_values() {
        let base = resolve_request_params(
            "gemini-3-pro",
            "gemini",
            "https://example.test",
            None,
            None,
            1_048_576,
            None,
            None,
        )
        .unwrap();
        assert_eq!(base.reasoning_history, "include");

        let excluded = resolve_request_params(
            "gemini-3-pro",
            "gemini",
            "https://example.test",
            None,
            None,
            1_048_576,
            None,
            Some(&SessionRequestOverride {
                model: "gemini-3-pro".into(),
                context_window: None,
                reasoning_history: Some("exclude".into()),
            }),
        )
        .unwrap();
        assert_eq!(excluded.reasoning_history, "exclude");
        assert_eq!(
            excluded.reasoning_history_source,
            SessionRequestSource::Session
        );
    }

    #[test]
    fn zero_context_and_unknown_history_are_rejected() {
        assert!(resolve_request_params("m", "openai", "", None, None, 0, None, None,).is_err());
        assert!(
            resolve_request_params("m", "openai", "", None, None, 128_000, Some("auto"), None,)
                .is_err()
        );
    }

    #[test]
    fn persistent_request_table_survives_reopen_without_creating_meta() {
        let sessions_root = tempfile::tempdir().unwrap();
        let bucket = sessions_root.path().join("0123456789abcdef");
        let manager = SessionManager::with_root(&bucket);
        manager
            .update_session_request_params("draft-session", sessions_root.path(), |params| {
                params.insert(
                    "provider-a".into(),
                    SessionRequestOverride {
                        model: "model-a".into(),
                        context_window: Some(327_680),
                        reasoning_history: Some("include".into()),
                    },
                );
            })
            .unwrap();
        assert!(!manager.meta_path("draft-session").unwrap().exists());

        let reopened = SessionManager::with_root(&bucket);
        assert_eq!(
            SessionManager::find_session_request_dir(sessions_root.path(), "draft-session"),
            Some(sessions_root.path().to_path_buf())
        );
        let stored = reopened
            .read_session_request_params("draft-session")
            .unwrap();
        assert_eq!(stored["provider-a"].context_window, Some(327_680));
        assert_eq!(
            stored["provider-a"].reasoning_history.as_deref(),
            Some("include")
        );
    }

    #[test]
    fn sessions_and_providers_keep_independent_request_tables() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::with_root(dir.path());
        for (session, provider, window) in [("a", "p", 320), ("a", "q", 640), ("b", "p", 960)] {
            manager
                .update_session_request_params(session, dir.path(), |params| {
                    params.insert(
                        provider.into(),
                        SessionRequestOverride {
                            model: "m".into(),
                            context_window: Some(window),
                            reasoning_history: None,
                        },
                    );
                })
                .unwrap();
        }
        assert_eq!(
            manager.read_session_request_params("a").unwrap()["p"].context_window,
            Some(320)
        );
        assert_eq!(
            manager.read_session_request_params("a").unwrap()["q"].context_window,
            Some(640)
        );
        assert_eq!(
            manager.read_session_request_params("b").unwrap()["p"].context_window,
            Some(960)
        );
    }

    #[test]
    fn deleting_a_draft_removes_its_request_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::with_root(dir.path());
        manager
            .update_session_request_params("draft", dir.path(), |params| {
                params.insert("p".into(), override_for("m"));
            })
            .unwrap();
        let lease = manager.acquire_lease("draft").unwrap();
        manager.delete(&lease).unwrap();
        assert!(!manager.session_request_path("draft").unwrap().exists());
    }

    #[test]
    fn clearing_the_last_override_removes_the_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::with_root(dir.path());
        manager
            .update_session_request_params("s", dir.path(), |params| {
                params.insert("p".into(), override_for("m"));
            })
            .unwrap();
        manager
            .update_session_request_params("s", dir.path(), |params| {
                params.remove("p");
            })
            .unwrap();
        assert!(manager.read_session_request_params("s").unwrap().is_empty());
    }
}
