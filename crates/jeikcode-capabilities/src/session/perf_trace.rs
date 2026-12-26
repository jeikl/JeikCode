//! Opt-in backend read/cache performance tracer gated by `JEIKCODE_PERF_TRACE=1`.
//!
//! When unset (the default for all production users), [`perf_trace_enabled`] resolves
//! once to `false` with zero locks, zero allocations, zero background tasks, and zero
//! extra files.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const MAX_SLOW_EVENTS: usize = 64;
const SLOW_READ_MS: f64 = 20.0;
const SLOW_READ_BYTES: u64 = 2 * 1024 * 1024;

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

struct PerfState {
    started_at: Instant,
    ops: HashMap<String, OpStat>,
    recent_slow: VecDeque<SlowEvent>,
}

impl PerfState {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            ops: HashMap::new(),
            recent_slow: VecDeque::new(),
        }
    }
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

/// Record one backend read/cache operation (no-op unless `JEIKCODE_PERF_TRACE` is set).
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
    serde_json::json!({
        "enabled": true,
        "uptime_ms": guard.started_at.elapsed().as_millis() as u64,
        "total_bytes": total_bytes,
        "ops": ops_json,
        "recent_slow": slow_json,
    })
}
