//! Opt-in backend read/cache performance tracer gated by `JEIKCODE_PERF_TRACE=1`.
//!
//! When unset (the default for all production users), [`perf_trace_enabled`] resolves
//! once to `false` with zero locks, zero allocations, zero background tasks, and zero
//! extra files.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const MAX_SLOW_EVENTS: usize = 64;
const MAX_HTTP_OPS: usize = 128;
const MAX_PHASE_MARKS: usize = 128;
const SLOW_READ_MS: f64 = 20.0;
const SLOW_READ_BYTES: u64 = 2 * 1024 * 1024;
const SLOW_HTTP_MS: f64 = 100.0;
const SLOW_HTTP_BYTES: u64 = 512 * 1024;

type PhaseMemProbe = fn() -> (u64, u64);

static PHASE_MEM_PROBE: OnceLock<PhaseMemProbe> = OnceLock::new();

#[derive(Clone)]
struct PhaseMark {
    stage: String,
    rss_bytes: u64,
    commit_bytes: u64,
    rss_delta_bytes: i64,
    commit_delta_bytes: i64,
    at_uptime_ms: u64,
}

#[derive(Clone, Default)]
struct OpStat {
    calls: u64,
    bytes: u64,
    total_ms: f64,
    max_ms: f64,
    max_bytes: u64,
}

#[derive(Clone)]
struct SlowEvent {
    label: String,
    session_prefix: String,
    bytes: u64,
    elapsed_ms: f64,
    at_uptime_ms: u64,
}

#[derive(Clone)]
struct HttpEvent {
    label: String,
    status: u16,
    bytes: u64,
    elapsed_ms: f64,
    at_uptime_ms: u64,
}

struct PerfState {
    started_at: Instant,
    ops: HashMap<String, OpStat>,
    recent_slow: VecDeque<SlowEvent>,
    http_ops: HashMap<String, OpStat>,
    http_errors: u64,
    recent_http: VecDeque<HttpEvent>,
    phase_marks: VecDeque<PhaseMark>,
    last_phase_rss: u64,
    last_phase_commit: u64,
}

impl PerfState {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            ops: HashMap::new(),
            recent_slow: VecDeque::new(),
            http_ops: HashMap::new(),
            http_errors: 0,
            recent_http: VecDeque::new(),
            phase_marks: VecDeque::new(),
            last_phase_rss: 0,
            last_phase_commit: 0,
        }
    }
}

/// Register a lightweight `(rss_bytes, commit_bytes)` probe for [`record_phase_mem`].
pub fn register_phase_mem_probe(probe: PhaseMemProbe) {
    let _ = PHASE_MEM_PROBE.set(probe);
}

/// Read the current `(rss_bytes, commit_bytes)` sample when tracing is enabled.
#[inline]
pub fn sample_phase_mem() -> Option<(u64, u64)> {
    if !perf_trace_enabled() {
        return None;
    }
    PHASE_MEM_PROBE.get().map(|probe| probe())
}

/// Record a phase memory mark only when the local `(before_commit, after_commit)`
/// jump meets `min_delta_bytes` — catches surprise multi-MB allocators without noise.
#[inline]
pub fn record_phase_mem_delta(
    stage: &str,
    before_commit: u64,
    after_commit: u64,
    min_delta_bytes: i64,
) {
    if !perf_trace_enabled() {
        return;
    }
    let delta = after_commit as i64 - before_commit as i64;
    if delta.abs() < min_delta_bytes {
        return;
    }
    record_phase_mem(&format!(
        "{stage}:{}{}M",
        if delta >= 0 { "+" } else { "" },
        delta / (1024 * 1024)
    ));
}

/// Capture a bounded phase memory mark (no-op unless `JEIKCODE_PERF_TRACE` is set).
#[inline]
pub fn record_phase_mem(stage: &str) {
    if !perf_trace_enabled() {
        return;
    }
    let Some(probe) = PHASE_MEM_PROBE.get() else {
        return;
    };
    let (rss_bytes, commit_bytes) = probe();
    let Ok(mut guard) = state().lock() else {
        return;
    };
    let rss_delta_bytes = rss_bytes as i64 - guard.last_phase_rss as i64;
    let commit_delta_bytes = commit_bytes as i64 - guard.last_phase_commit as i64;
    guard.last_phase_rss = rss_bytes;
    guard.last_phase_commit = commit_bytes;
    let at_uptime_ms = guard.started_at.elapsed().as_millis() as u64;
    if guard.phase_marks.len() >= MAX_PHASE_MARKS {
        guard.phase_marks.pop_front();
    }
    guard.phase_marks.push_back(PhaseMark {
        stage: stage.to_string(),
        rss_bytes,
        commit_bytes,
        rss_delta_bytes,
        commit_delta_bytes,
        at_uptime_ms,
    });
}

fn state() -> &'static Mutex<PerfState> {
    static STATE: OnceLock<Mutex<PerfState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(PerfState::new()))
}

/// Returns `true` only when `JEIKCODE_PERF_TRACE` is explicitly enabled (`1`/`true`/`on`).
#[inline]
pub fn perf_trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        matches!(
            std::env::var("JEIKCODE_PERF_TRACE")
                .ok()
                .as_deref()
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref(),
            Some("1") | Some("true") | Some("on")
        )
    })
}

/// Record one backend read/cache/span operation (no-op unless `JEIKCODE_PERF_TRACE` is set).
#[inline]
pub fn record_op(label: &str, session_id: Option<&str>, bytes: u64, elapsed_ms: f64) {
    if !perf_trace_enabled() {
        return;
    }
    let Ok(mut guard) = state().lock() else {
        return;
    };
    let stat = guard.ops.entry(label.to_string()).or_default();
    stat.calls = stat.calls.saturating_add(1);
    stat.bytes = stat.bytes.saturating_add(bytes);
    stat.total_ms += elapsed_ms;
    if elapsed_ms > stat.max_ms {
        stat.max_ms = elapsed_ms;
    }
    if bytes > stat.max_bytes {
        stat.max_bytes = bytes;
    }
    if elapsed_ms >= SLOW_READ_MS || bytes >= SLOW_READ_BYTES {
        let at_uptime_ms = guard.started_at.elapsed().as_millis() as u64;
        let session_prefix = session_id
            .map(|id| id.chars().take(8).collect::<String>())
            .unwrap_or_default();
        if guard.recent_slow.len() >= MAX_SLOW_EVENTS {
            guard.recent_slow.pop_front();
        }
        guard.recent_slow.push_back(SlowEvent {
            label: label.to_string(),
            session_prefix,
            bytes,
            elapsed_ms,
            at_uptime_ms,
        });
    }
}

/// Record one HTTP request/response summary (route template, never raw query strings or tokens).
#[inline]
pub fn record_http(method: &str, route: &str, status: u16, bytes: u64, elapsed_ms: f64) {
    if !perf_trace_enabled() {
        return;
    }
    let Ok(mut guard) = state().lock() else {
        return;
    };
    let label = format!("{method} {route}");
    if status >= 400 {
        guard.http_errors = guard.http_errors.saturating_add(1);
    }
    let stat = if guard.http_ops.contains_key(&label) || guard.http_ops.len() < MAX_HTTP_OPS {
        guard.http_ops.entry(label.clone()).or_default()
    } else {
        guard
            .http_ops
            .entry(format!("{method} <other>"))
            .or_default()
    };
    stat.calls = stat.calls.saturating_add(1);
    stat.bytes = stat.bytes.saturating_add(bytes);
    stat.total_ms += elapsed_ms;
    if elapsed_ms > stat.max_ms {
        stat.max_ms = elapsed_ms;
    }
    if bytes > stat.max_bytes {
        stat.max_bytes = bytes;
    }
    if elapsed_ms >= SLOW_HTTP_MS || bytes >= SLOW_HTTP_BYTES || status >= 400 {
        let at_uptime_ms = guard.started_at.elapsed().as_millis() as u64;
        if guard.recent_http.len() >= MAX_SLOW_EVENTS {
            guard.recent_http.pop_front();
        }
        guard.recent_http.push_back(HttpEvent {
            label,
            status,
            bytes,
            elapsed_ms,
            at_uptime_ms,
        });
    }
}

/// Normalize a request path so session IDs, UUIDs, and hex hashes collapse into `:id`.
pub fn normalize_route_label(path: &str) -> String {
    let mut parts = Vec::new();
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let is_hex_or_uuid = seg.len() >= 8
            && seg
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'_');
        let is_digits = !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit());
        if is_digits || (is_hex_or_uuid && seg.bytes().any(|b| b.is_ascii_digit())) {
            parts.push(":id");
        } else {
            parts.push(seg);
        }
        if parts.len() >= 6 {
            break;
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Return a bounded JSON snapshot of counters sorted by total bytes descending.
pub fn snapshot_json() -> serde_json::Value {
    if !perf_trace_enabled() {
        return serde_json::json!({ "enabled": false });
    }
    let Ok(guard) = state().lock() else {
        return serde_json::json!({ "enabled": true, "error": "lock_poisoned" });
    };
    let mut ops: Vec<(&String, &OpStat)> = guard.ops.iter().collect();
    ops.sort_by(|a, b| {
        b.1.bytes
            .cmp(&a.1.bytes)
            .then_with(|| b.1.calls.cmp(&a.1.calls))
    });
    let total_bytes: u64 = ops.iter().map(|(_, s)| s.bytes).sum();
    let ops_json: Vec<serde_json::Value> = ops
        .into_iter()
        .map(|(label, s)| {
            serde_json::json!({
                "label": label,
                "calls": s.calls,
                "bytes": s.bytes,
                "total_ms": (s.total_ms * 100.0).round() / 100.0,
                "max_ms": (s.max_ms * 100.0).round() / 100.0,
                "max_bytes": s.max_bytes,
            })
        })
        .collect();
    let slow_json: Vec<serde_json::Value> = guard
        .recent_slow
        .iter()
        .rev()
        .take(32)
        .map(|ev| {
            serde_json::json!({
                "label": ev.label,
                "session": ev.session_prefix,
                "bytes": ev.bytes,
                "elapsed_ms": (ev.elapsed_ms * 100.0).round() / 100.0,
                "uptime_ms": ev.at_uptime_ms,
            })
        })
        .collect();
    let mut http_ops: Vec<(&String, &OpStat)> = guard.http_ops.iter().collect();
    http_ops.sort_by(|a, b| {
        b.1.total_ms
            .partial_cmp(&a.1.total_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.calls.cmp(&a.1.calls))
    });
    let http_ops_json: Vec<serde_json::Value> = http_ops
        .into_iter()
        .take(40)
        .map(|(label, s)| {
            serde_json::json!({
                "label": label,
                "calls": s.calls,
                "bytes": s.bytes,
                "total_ms": (s.total_ms * 100.0).round() / 100.0,
                "max_ms": (s.max_ms * 100.0).round() / 100.0,
                "max_bytes": s.max_bytes,
            })
        })
        .collect();
    let recent_http_json: Vec<serde_json::Value> = guard
        .recent_http
        .iter()
        .rev()
        .take(32)
        .map(|ev| {
            serde_json::json!({
                "label": ev.label,
                "status": ev.status,
                "bytes": ev.bytes,
                "elapsed_ms": (ev.elapsed_ms * 100.0).round() / 100.0,
                "uptime_ms": ev.at_uptime_ms,
            })
        })
        .collect();
    let phase_marks_json: Vec<serde_json::Value> = guard
        .phase_marks
        .iter()
        .map(|m| {
            serde_json::json!({
                "stage": m.stage,
                "rss_bytes": m.rss_bytes,
                "commit_bytes": m.commit_bytes,
                "rss_delta_bytes": m.rss_delta_bytes,
                "commit_delta_bytes": m.commit_delta_bytes,
                "uptime_ms": m.at_uptime_ms,
            })
        })
        .collect();
    serde_json::json!({
        "enabled": true,
        "uptime_ms": guard.started_at.elapsed().as_millis() as u64,
        "total_bytes": total_bytes,
        "ops": ops_json,
        "recent_slow": slow_json,
        "http_errors": guard.http_errors,
        "http_ops": http_ops_json,
        "recent_http": recent_http_json,
        "phase_marks": phase_marks_json,
    })
}
