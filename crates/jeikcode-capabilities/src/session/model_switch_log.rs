//! Model-switch observability sidecar: `<session>.model-switches.jsonl`.
//!
//! One line per queued/applied runtime model switch. Display-only: the marker
//! is joined onto the next assistant message id by the session-detail API and
//! never enters the kernel conversation or the provider request.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::manager::{read_jsonl_tail_lines, SessionManager, SessionResult, SessionStoreError};

pub const MODEL_SWITCH_VERSION: u32 = 1;
pub const MAX_MODEL_SWITCH_READ_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_MODEL_SWITCH_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSwitchRecord {
    #[serde(default)]
    pub v: u32,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// `queued` | `applied`
    pub status: String,
    /// Epoch ms the user requested the switch.
    pub requested_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<u64>,
    /// Assistant message (kernel round) whose first part carries the marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// `applied_at - requested_at`, for ops latency analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
}

impl SessionManager {
    pub fn model_switch_path(&self, id: &str) -> SessionResult<std::path::PathBuf> {
        self.path_for(id, "model-switches.jsonl")
    }

    pub fn append_model_switch(&self, id: &str, record: &ModelSwitchRecord) -> SessionResult<()> {
        super::manager::validate_session_id(id)?;
        #[cfg(feature = "codeintel")]
        {
            if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(self.root()) {
                db.record_model_switch(id, record);
                return Ok(());
            }
            if super::sqlite_engine::sqlite_context_for_bucket(self.root()).is_some() {
                return Ok(());
            }
        }
        let path = self.model_switch_path(id)?;
        let mut line = serde_json::to_vec(record).map_err(|error| SessionStoreError::Corrupt {
            kind: "model switch record",
            message: error.to_string(),
        })?;
        line.push(b'\n');
        self.append_jsonl_rotating_at(
            id,
            &path,
            "model switch log",
            &line,
            MAX_MODEL_SWITCH_FILE_BYTES,
        )
    }

    /// All records, oldest first, tail-bounded. Malformed lines are skipped:
    /// this is auxiliary observability and must never break session loading.
    pub fn read_model_switches(&self, id: &str) -> SessionResult<Vec<ModelSwitchRecord>> {
        super::manager::validate_session_id(id)?;
        #[cfg(feature = "codeintel")]
        {
            let in_sqlite = super::sqlite_engine::sqlite_context_for_bucket(self.root()).is_some();
            if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(self.root()) {
                let from_db = db.read_model_switches(id);
                if in_sqlite || !from_db.is_empty() {
                    return Ok(from_db);
                }
            } else if in_sqlite {
                return Ok(Vec::new());
            }
        }
        let path = self.model_switch_path(id)?;
        let mut out = Vec::new();
        for line in read_jsonl_tail_lines(&path, MAX_MODEL_SWITCH_READ_BYTES)? {
            if let Ok(record) = serde_json::from_str::<ModelSwitchRecord>(&line) {
                out.push(record);
            }
        }
        Ok(out)
    }

    /// `message_id -> (model, reasoning_effort)` for applied switches (last switch wins).
    /// Used by session-detail cold-start annotation.
    pub fn applied_model_switch_details(
        &self,
        id: &str,
    ) -> HashMap<String, (String, Option<String>)> {
        let mut out = HashMap::new();
        for record in self.read_model_switches(id).unwrap_or_default() {
            if record.status != "applied" {
                continue;
            }
            if let Some(message_id) = record.message_id.filter(|id| !id.is_empty()) {
                out.insert(message_id, (record.model, record.reasoning_effort));
            }
        }
        out
    }

    /// `message_id -> model` for applied switches (last switch wins). Used by
    /// session-detail cold-start annotation.
    pub fn applied_model_switches(&self, id: &str) -> HashMap<String, String> {
        self.applied_model_switch_details(id)
            .into_iter()
            .map(|(k, (model, _))| (k, model))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applied_records_join_by_message_and_queued_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        mgr.append_model_switch(
            "s1",
            &ModelSwitchRecord {
                v: MODEL_SWITCH_VERSION,
                provider: "a".into(),
                model: "model-a".into(),
                reasoning_effort: None,
                status: "queued".into(),
                requested_at: 10,
                applied_at: None,
                message_id: None,
                wait_ms: None,
                context_window: None,
                max_tokens: None,
                thinking_budget: None,
            },
        )
        .unwrap();
        mgr.append_model_switch(
            "s1",
            &ModelSwitchRecord {
                v: MODEL_SWITCH_VERSION,
                provider: "b".into(),
                model: "model-b".into(),
                reasoning_effort: Some("high".into()),
                status: "applied".into(),
                requested_at: 10,
                applied_at: Some(25),
                message_id: Some("m-1".into()),
                wait_ms: Some(15),
                context_window: None,
                max_tokens: None,
                thinking_budget: None,
            },
        )
        .unwrap();

        let map = mgr.applied_model_switches("s1");
        assert_eq!(map.get("m-1").map(String::as_str), Some("model-b"));
        let details = mgr.applied_model_switch_details("s1");
        assert_eq!(
            details.get("m-1"),
            Some(&("model-b".to_string(), Some("high".to_string())))
        );
        assert_eq!(mgr.read_model_switches("s1").unwrap().len(), 2);
    }
}
