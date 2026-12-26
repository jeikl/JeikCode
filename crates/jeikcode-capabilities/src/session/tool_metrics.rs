//! Per-tool execution metrics sidecar: `<session>.toolmetrics.jsonl`.
//!
//! Observability-only. These records NEVER enter the kernel conversation or the
//! provider request, so prompt context / prefix caching stay byte-identical.
//! The daemon appends one record when a tool starts and another when its
//! execution settles; the UI uses them to paint a live cost stopwatch anchored
//! on the server clock and a frozen `switch` latency, and to rehydrate the same
//! values after a refresh, a cold start, or from another WebUI instance.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::manager::{read_jsonl_tail_lines, SessionManager, SessionResult, SessionStoreError};

/// Additive record schema version (same forward-compat seam as the transcript).
pub const TOOL_METRIC_VERSION: u32 = 1;

/// Only the tail is needed: a lookup map is "last record per call wins", and a
/// long-lived session's oldest tool calls are no longer rendered.
pub const MAX_TOOL_METRIC_READ_BYTES: u64 = 8 * 1024 * 1024;

/// 单个工具指标账本轮转上限（16 MiB），避免超长会话无限膨胀。
pub const MAX_TOOL_METRIC_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Lifecycle state of one tool call, mirrored to the UI timing badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMetricStatus {
    Running,
    Done,
    Error,
    Incomplete,
    Promoted,
    Detached,
}

impl Default for ToolMetricStatus {
    fn default() -> Self {
        Self::Running
    }
}

impl ToolMetricStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Error => "error",
            Self::Incomplete => "incomplete",
            Self::Promoted => "promoted",
            Self::Detached => "detached",
        }
    }
}

/// One append-only metric line. The LAST record for a `call_id` is authoritative.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMetricRecord {
    /// Record schema version; older lines deserialize as 0.
    #[serde(default)]
    pub v: u32,
    /// Kernel tool-call id (joins the display transcript / history tool row).
    pub call_id: String,
    pub name: String,
    /// Epoch milliseconds (server clock) when execution started.
    pub started_at: u64,
    /// Epoch milliseconds when execution returned; absent while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// Execution wall-clock measured by the daemon (authoritative on freeze).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Gap from the previous turn activity (model delta / previous tool
    /// completion) to this tool's start. Frozen once execution starts.
    #[serde(default)]
    pub switch_ms: u64,
    #[serde(default)]
    pub status: ToolMetricStatus,
    /// 等待人工或策略审批的耗时（毫秒，不含工具本身执行耗时）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_wait_ms: Option<u64>,
    /// 本次调用是否命中本地 JSON 参数自动修复。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired_args: Option<bool>,
    /// 脱敏且截断至 80 字符以内的操作目标摘要（路径/命令/检索词/URL）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_hint: Option<String>,
    /// 工具返回在折叠或长度上限截断前的原始字节大小。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_bytes: Option<usize>,
    /// 返回内容是否发生过产物折叠或长度截断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// 关联的 Turn ID（与快照及显示账本关联）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<u64>,
    /// 关联的 Turn 内 Round 序号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// 20s 退让或 `background: true` 关联的后台任务编号（六态恢复主键）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// 后台任务类型（`promoted_foreground` | `detached_service`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_kind: Option<jeikcode_kernel::tool::TaskKind>,
    /// Error summary captured when `status == ToolMetricStatus::Error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

const MAX_TARGET_HINT_CHARS: usize = 80;

fn mask_inline_secret(raw: &str) -> String {
    let mut out = raw.to_string();
    for marker in ["Bearer ", "token=", "password=", "api_key=", "apikey="] {
        let needle = marker.to_ascii_lowercase();
        let mut search_from = 0usize;
        while search_from < out.len() {
            let lower_tail = out[search_from..].to_ascii_lowercase();
            let Some(rel_pos) = lower_tail.find(&needle) else {
                break;
            };
            let pos = search_from + rel_pos;
            let start = pos + marker.len();
            if start > out.len() || !out.is_char_boundary(start) {
                break;
            }
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | '"' | '\''))
                .map(|off| start + off)
                .unwrap_or(out.len());
            if end > start {
                out.replace_range(start..end, "***");
                search_from = start + 3;
            } else {
                search_from = start;
            }
        }
    }
    out
}

/// 从工具调用参数中抽取单行、脱敏、不超过 80 字符的目标摘要，避免把大段代码或凭据写入指标账本。
pub fn sanitize_target_hint(tool_name: &str, args_json: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(args_json).ok()?;
    let obj = value.as_object()?;
    if tool_name.eq_ignore_ascii_case("task") {
        if let Some(arr) = obj.get("tasks").and_then(|v| v.as_array()) {
            return Some(format!("{} subtask(s)", arr.len()));
        }
    }
    let raw = [
        "file_path",
        "path",
        "target",
        "command",
        "cmd",
        "pattern",
        "query",
        "url",
        "uri",
        "symbol",
    ]
    .iter()
    .find_map(|key| obj.get(*key).and_then(|v| v.as_str()))?;
    let single_line: String = mask_inline_secret(raw)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = single_line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let count = trimmed.chars().count();
    if count <= MAX_TARGET_HINT_CHARS {
        Some(trimmed.to_string())
    } else {
        let head: String = trimmed
            .chars()
            .take(MAX_TARGET_HINT_CHARS.saturating_sub(1))
            .collect();
        Some(format!("{head}…"))
    }
}

impl ToolMetricRecord {
    pub fn running(
        call_id: impl Into<String>,
        name: impl Into<String>,
        started_at: u64,
        switch_ms: u64,
    ) -> Self {
        Self {
            v: TOOL_METRIC_VERSION,
            call_id: call_id.into(),
            name: name.into(),
            started_at,
            finished_at: None,
            duration_ms: None,
            switch_ms,
            status: ToolMetricStatus::Running,
            approval_wait_ms: None,
            repaired_args: None,
            target_hint: None,
            result_bytes: None,
            truncated: None,
            turn_id: None,
            round: None,
            task_id: None,
            background_kind: None,
            error_message: None,
        }
    }

    pub fn finished(
        mut self,
        status: ToolMetricStatus,
        finished_at: u64,
        duration_ms: u64,
    ) -> Self {
        self.status = status;
        self.finished_at = Some(finished_at);
        self.duration_ms = Some(duration_ms);
        self
    }
}

impl SessionManager {
    /// `<id>.toolmetrics.jsonl` inside the session's project bucket.
    pub fn tool_metrics_path(&self, id: &str) -> SessionResult<std::path::PathBuf> {
        self.path_for(id, "toolmetrics.jsonl")
    }

    /// Append one metric line. Best-effort auxiliary data: callers must treat a
    /// failure as an observability warning, never as a turn failure.
    pub fn append_tool_metric(&self, id: &str, record: &ToolMetricRecord) -> SessionResult<()> {
        super::manager::validate_session_id(id)?;
        #[cfg(feature = "codeintel")]
        {
            if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(self.root()) {
                db.record_tool_metric(id, record);
                return Ok(());
            }
            if super::sqlite_engine::sqlite_context_for_bucket(self.root()).is_some() {
                return Ok(());
            }
        }
        let path = self.tool_metrics_path(id)?;
        let mut line = serde_json::to_vec(record).map_err(|error| SessionStoreError::Corrupt {
            kind: "tool metric record",
            message: error.to_string(),
        })?;
        line.push(b'\n');
        self.append_jsonl_rotating_at(id, &path, "tool metrics", &line, MAX_TOOL_METRIC_FILE_BYTES)
    }

    /// 按时序读取会话工具指标账本中的合法记录（尾部定界读取，跳过损坏或半截行）。
    pub fn read_tool_metrics_events(&self, id: &str) -> SessionResult<Vec<ToolMetricRecord>> {
        super::manager::validate_session_id(id)?;
        #[cfg(feature = "codeintel")]
        {
            let in_sqlite = super::sqlite_engine::sqlite_context_for_bucket(self.root()).is_some();
            if let Ok(db) = super::telemetry_db::TelemetryDb::for_sessions_root(self.root()) {
                let from_db = db.read_tool_metrics_events(id);
                if in_sqlite || !from_db.is_empty() {
                    return Ok(from_db);
                }
            } else if in_sqlite {
                return Ok(Vec::new());
            }
        }
        let path = self.tool_metrics_path(id)?;
        let mut out = Vec::new();
        for line in read_jsonl_tail_lines(&path, MAX_TOOL_METRIC_READ_BYTES)? {
            let Ok(record) = serde_json::from_str::<ToolMetricRecord>(&line) else {
                continue;
            };
            if record.call_id.is_empty() {
                continue;
            }
            out.push(record);
        }
        Ok(out)
    }

    /// Read the tail of the metrics log and return the LAST record per call id.
    /// Malformed/partial lines are skipped: this is auxiliary observability data
    /// and must never break session loading.
    pub fn read_tool_metrics(&self, id: &str) -> SessionResult<HashMap<String, ToolMetricRecord>> {
        let mut out: HashMap<String, ToolMetricRecord> = HashMap::new();
        for record in self.read_tool_metrics_events(id)? {
            out.insert(record.call_id.clone(), record);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_record_per_call_wins_and_missing_log_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        assert!(mgr.read_tool_metrics("s1").unwrap().is_empty());

        let started = ToolMetricRecord::running("call-1", "run_command", 1_000, 250);
        mgr.append_tool_metric("s1", &started).unwrap();
        let mid = mgr.read_tool_metrics("s1").unwrap();
        assert_eq!(mid["call-1"].status, ToolMetricStatus::Running);
        assert_eq!(mid["call-1"].switch_ms, 250);

        let done = started.clone().finished(ToolMetricStatus::Done, 1_750, 750);
        mgr.append_tool_metric("s1", &done).unwrap();
        let final_state = mgr.read_tool_metrics("s1").unwrap();
        assert_eq!(final_state["call-1"].status, ToolMetricStatus::Done);
        assert_eq!(final_state["call-1"].duration_ms, Some(750));
        assert_eq!(final_state["call-1"].finished_at, Some(1_750));
    }

    #[test]
    fn malformed_lines_are_skipped_without_failing_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = SessionManager::with_root(dir.path());
        let path = mgr.tool_metrics_path("s1").unwrap();
        std::fs::write(
            &path,
            "not json\n{\"call_id\":\"c1\",\"name\":\"bash\",\"started_at\":5}\n",
        )
        .unwrap();
        let map = mgr.read_tool_metrics("s1").unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map["c1"].started_at, 5);
        // Missing v/status deserialize to the additive defaults.
        assert_eq!(map["c1"].v, 0);
        assert_eq!(map["c1"].status, ToolMetricStatus::Running);
    }

    #[test]
    fn mask_inline_secret_redacts_multiple_occurrences() {
        let masked = mask_inline_secret(
            "curl 'https://a.test?api_key=one&token=two&api_key=three' -H 'Authorization: Bearer sec1' -H 'Authorization: Bearer sec2'",
        );
        assert!(!masked.contains("one"));
        assert!(!masked.contains("two"));
        assert!(!masked.contains("three"));
        assert!(!masked.contains("sec1"));
        assert!(!masked.contains("sec2"));
        assert_eq!(masked.matches("***").count(), 5);
    }
}
