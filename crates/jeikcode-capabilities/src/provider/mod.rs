//! Real `LlmProvider` adapters (L1).
//!
//! The kernel's [`LlmProvider`](jeikcode_kernel::provider::LlmProvider) trait is the
//! seam; these types implement it against real backends. Four adapters live here:
//!   - [`OpenAiCompatProvider`] — the **OpenAI-compatible** chat/completions surface
//!     (GLM / DeepSeek / any OpenAI-shaped endpoint);
//!   - [`ResponsesProvider`] — the **OpenAI Responses API** (`/v1/responses`), including
//!     native `function_call` items and `reasoning.encrypted_content` round-trip;
//!   - [`AnthropicProvider`] — the **Anthropic Messages API** (`/v1/messages`, Claude),
//!     including the signed extended-thinking round-trip;
//!   - [`GeminiProvider`] — the **Google Gemini** `generateContent` /
//!     `streamGenerateContent` surface (`thoughtSignature` + `thinkingConfig`).
//!
//! Division of labour (mechanism vs policy):
//!   - the kernel owns the *mechanism* — neutral `Message`/`StreamEvent`/`ChatOptions`
//!     and lossless `reasoning` storage;
//!   - this adapter owns the *policy* — how each neutral knob maps onto the wire, how
//!     SSE deltas assemble into whole `ToolCall`s, and whether prior-turn reasoning is
//!     echoed back ([`ReasoningPolicy`]).

mod anthropic;
mod gemini;
mod openai_compat;
mod pricing_catalog;
mod reasoning;
pub(crate) mod reasoning_compat;
mod responses;
pub(crate) mod retry;
mod sign;
mod thinking;
mod timeouts;
mod tool_schema;

pub use anthropic::{AnthropicConfig, AnthropicProvider};
pub fn signer_available() -> bool {
    false
}
pub fn is_jeikcode_gateway(_base_url: &str) -> bool {
    false
}

/// Attach the product's OWN brand session headers to an outgoing provider request.
///
/// One definition shared by EVERY transport (openai-compatible, responses,
/// anthropic, gemini): a gateway pins/reuses a conversation by this id,
/// so a probe must send the same headers a real chat does. Keeping it in one
/// place means a new protocol can never silently drop the session header, and
/// only the product's own brand is advertised. Empty id ⇒ omitted (sub-agent /
/// summary calls without a conversation).
pub(crate) fn apply_session_affinity(
    req: reqwest::RequestBuilder,
    session_id: &str,
) -> reqwest::RequestBuilder {
    if session_id.is_empty() {
        return req;
    }
    req.header("x-jeikcode-session-id", session_id)
        .header("x-session-id", session_id)
}

/// OPEN 阶段共享传输层重试：处理半开连接池重建与受管端点的 TLS 1.2 自适应降级探测。
pub(crate) async fn handle_open_transport_retry(
    client: &openai_compat::SwappableClient,
    url: &str,
    err: &reqwest::Error,
    attempt: u32,
    policy: &RetryPolicy,
    was_capped: bool,
    tls12_probe: &mut bool,
) -> Result<bool, jeikcode_kernel::stream::ProviderError> {
    if !retry::is_retryable_reqwest_error(err) || attempt >= policy.max_attempts {
        return Ok(false);
    }
    let tls_corruption = retry::chain_has_tls_corruption(err);
    let try_tls12 = jeikcode_config::tls::should_try_fallback(
        url,
        was_capped,
        err.is_connect() || tls_corruption,
    );
    let wait = retry::compute_backoff(attempt, policy);
    tokio::time::sleep(wait).await;
    if try_tls12 || retry::is_stale_connection_error(err) || tls_corruption {
        let capped = try_tls12 || was_capped;
        client.rebuild(capped)?;
        *tls12_probe = capped;
    }
    Ok(true)
}

/// Emit a structured provider-level OPEN retry/timeout span into `telemetry.db`.
pub(crate) fn record_provider_open_retry(
    session_id: Option<&str>,
    provider: &str,
    status: &str,
    http_status: Option<u16>,
    attempt: u32,
    backoff_ms: u64,
    error_message: &str,
) {
    #[cfg(all(feature = "session", feature = "codeintel", not(test)))]
    {
        let Some(sid) = session_id.filter(|s| !s.is_empty()) else {
            return;
        };
        if let Ok(db) = crate::session::telemetry_db::TelemetryDb::open_default() {
            db.record_named_event(
                sid,
                "llm_request",
                provider,
                status,
                0,
                backoff_ms,
                None,
                Some(error_message.chars().take(512).collect()),
                serde_json::json!({
                    "layer": "provider_open_retry",
                    "http_status": http_status,
                    "retry_attempt": attempt,
                    "backoff_ms": backoff_ms,
                }),
            );
        }
    }
    #[cfg(not(all(feature = "session", feature = "codeintel", not(test))))]
    let _ = (
        session_id,
        provider,
        status,
        http_status,
        attempt,
        backoff_ms,
        error_message,
    );
}
pub use gemini::{model_supports_thinking, GeminiConfig, GeminiProvider};
pub use openai_compat::{
    effort_control_applicable, model_suggests_vision, reason_effort_applicable,
    resolve_wire_effort, OpenAiCompatConfig, OpenAiCompatProvider,
};
pub use pricing_catalog::{
    ensure_models_dev_catalog, is_recommended_model_endpoint, models_dev_cache_stats_json,
    offline_mode_enabled, recommended_model_route, resolve_model_capabilities,
    resolve_model_capabilities_for_provider, resolve_models_dev_pricing,
    spawn_models_dev_catalog_refresh, sweep_idle_models_dev_cache, CapabilitySource,
    CatalogPricing, ModelCapabilities, MODELS_DEV_PARSED_IDLE_TTL,
};
pub use reasoning::{ReasoningPolicy, REASONING_PLACEHOLDER};
pub use responses::{ResponsesConfig, ResponsesProvider};
pub use retry::RetryPolicy;
pub use sign::{RequestSigner, RequestSigningError, SignedAuth};
pub use timeouts::ApplyTimeouts;

use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Fallback User-Agent when a provider config carries no explicit `user_agent`.
/// Bare (no version) on purpose: this crate is versioned independently of the
/// product (`0.0.0`), so a local `CARGO_PKG_VERSION` would be MISLEADING. The
/// host adapter injects the real `jeikcode/<version>` via `*Config::user_agent`;
/// this fallback only applies to direct/test construction.
pub(crate) const DEFAULT_USER_AGENT: &str = "jeikcode";

/// Process-local sequence so dumps sort in call order even when two land in the same
/// nanosecond (the timestamp alone isn't a tiebreaker under concurrency).
static WIRE_DUMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// BYTE-LEVEL outbound-request dump for wire diagnosis. No-op unless `JEIKCODE_WIRE_DUMP=1`.
/// Writes the EXACT JSON body an adapter built (post-projection, pre-send) to
/// `<config_dir>/wire-dump/<seq>-<ts>-<model>.req.json`. Best-effort: any failure (env unset,
/// unwritable dir) is silently ignored so diagnostics never break a real request.
///
/// This is the ADAPTER-level, provider-SPECIFIC counterpart to the neutral
/// [`WireLogHooks`](crate::hooks::WireLogHooks) (which logs the kernel `Message` view, not
/// these bytes). The kernel has NO byte seam by design — byte framing is intrinsically the
/// adapter's concern (each backend's JSON differs), so every adapter routes its built body
/// through here. Ported from core's v1 `JEIKCODE_WIRE_DUMP` (same env + `wire-dump/` dir),
/// but `config_dir()` honors `$JEIKCODE_HOME` (v1 used `$HOME`).
pub(crate) fn wire_dump_request(model: &str, body: &Value) {
    if std::env::var("JEIKCODE_WIRE_DUMP").ok().as_deref() != Some("1") {
        return;
    }
    wire_dump_to(
        &crate::paths::config_dir().join("logs").join("wire-dump"),
        model,
        body,
    );
}

#[derive(Default)]
struct WirePrefixState {
    bytes: Vec<u8>,
    sent_at_ms: u64,
}

fn wire_prefix_probe_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("JEIKCODE_PERF_TRACE").ok().as_deref() == Some("1")
            || std::env::var("JEIKCODE_WIRE_DUMP").ok().as_deref() == Some("1")
    })
}

fn wire_prefix_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, WirePrefixState>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, WirePrefixState>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn compute_common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count()
}

fn excerpt_around(bytes: &[u8], offset: usize) -> String {
    let start = offset.saturating_sub(24);
    let end = (offset + 48).min(bytes.len());
    String::from_utf8_lossy(&bytes[start..end]).replace('\n', "\\n")
}

/// Opt-in byte-prefix divergence probe (`JEIKCODE_PERF_TRACE=1` or `JEIKCODE_WIRE_DUMP=1`).
/// Zero allocations/locks when disabled; bounded to 4 sessions and 512 KiB per snapshot.
pub(crate) fn record_wire_prefix_probe(scope: &str, session_id: &str, body_bytes: &[u8]) {
    if !wire_prefix_probe_enabled() {
        return;
    }
    const MAX_SESSIONS: usize = 4;
    const MAX_SNAPSHOT_BYTES: usize = 512 * 1024;
    let key = format!("{session_id}|{scope}");
    let now_ms = now_epoch_ms();
    let keep_len = body_bytes.len().min(MAX_SNAPSHOT_BYTES);
    let curr = &body_bytes[..keep_len];
    let Ok(mut guard) = wire_prefix_cache().lock() else {
        return;
    };
    if let Some(prev) = guard.get(&key) {
        let common = compute_common_prefix_len(&prev.bytes, curr);
        let delta_ms = now_ms.saturating_sub(prev.sent_at_ms);
        if common < prev.bytes.len() && common + 64 < curr.len() {
            tracing::info!(
                target: "jeikcode_perf",
                scope = scope,
                session_id = session_id,
                common_prefix_len = common,
                prev_len = prev.bytes.len(),
                curr_len = body_bytes.len(),
                delta_ms = delta_ms,
                prev_excerpt = %excerpt_around(&prev.bytes, common),
                curr_excerpt = %excerpt_around(curr, common),
                "wire prefix diverged"
            );
        } else {
            tracing::info!(
                target: "jeikcode_perf",
                scope = scope,
                session_id = session_id,
                common_prefix_len = common,
                prev_len = prev.bytes.len(),
                curr_len = body_bytes.len(),
                delta_ms = delta_ms,
                "wire prefix stable"
            );
        }
    }
    if guard.len() >= MAX_SESSIONS && !guard.contains_key(&key) {
        guard.clear();
    }
    guard.insert(
        key,
        WirePrefixState {
            bytes: curr.to_vec(),
            sent_at_ms: now_ms,
        },
    );
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Insert OpenAI request-level cache TTL (`prompt_cache_retention` for `"24h"`,
/// else `prompt_cache_options.ttl`). Omitted entirely when `ttl` is `None`/empty.
pub(crate) fn apply_openai_request_ttl(
    ttl: Option<&str>,
    body: &mut serde_json::Map<String, Value>,
) {
    let Some(ttl) = ttl.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if ttl == "24h" {
        body.insert("prompt_cache_retention".into(), json!(ttl));
    } else {
        body.insert("prompt_cache_options".into(), json!({ "ttl": ttl }));
    }
}

const MAX_WIRE_DUMP_FILES: usize = 200;

fn prune_wire_dump_dir(dir: &std::path::Path, max_files: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, entry.path()))
        })
        .collect();
    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(mtime, _)| *mtime);
    let remove_count = files.len() - max_files;
    for (_, path) in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

/// The pure writer behind [`wire_dump_request`] — `dir`-injected so it's testable without
/// mutating the process-global `$JEIKCODE_HOME`/`$JEIKCODE_WIRE_DUMP`. Best-effort.
fn wire_dump_to(dir: &std::path::Path, model: &str, body: &Value) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("{}.{:09}", d.as_secs(), d.subsec_nanos()))
        .unwrap_or_default();
    let seq = WIRE_DUMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let safe_model: String = model
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{seq:06}-{ts}-{safe_model}.req.json"));
    if let Ok(s) = serde_json::to_string_pretty(body) {
        let _ = std::fs::write(&path, s);
    }
    if seq % 32 == 0 {
        prune_wire_dump_dir(dir, MAX_WIRE_DUMP_FILES);
    }
}

/// Push a `system` wire message, COALESCING it into the previous wire entry when that is
/// also a `system` message (joined with a blank line).
///
/// The kernel's neutral history can carry SEVERAL `Role::System` messages (persona +
/// `memory.md` + any future capability), but many OpenAI-compatible models / chat
/// templates accept only a SINGLE system message — extra ones are rejected outright or
/// silently honor just the first (dropping memory). The OpenAI-compatible adapter
/// routes its `Role::System` arm through here so a model never sees more than one. (The Anthropic adapter instead lifts+joins all System
/// messages into the top-level `system` field — same guarantee, different wire shape.)
///
/// Coalescing is over CONSECUTIVE system entries only; in practice every System message is
/// leading and contiguous, so this yields exactly one leading system block. It is pure and
/// deterministic, so the outgoing prefix stays byte-stable across rounds (cache-safe).
pub(crate) fn push_system_coalesced(out: &mut Vec<Value>, text: &str) {
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("system") {
            let prev = last.get("content").and_then(Value::as_str).unwrap_or("");
            let joined = if prev.is_empty() || text.is_empty() {
                format!("{prev}{text}")
            } else {
                format!("{prev}\n\n{text}")
            };
            last["content"] = json!(joined);
            return;
        }
    }
    out.push(json!({ "role": "system", "content": text }));
}

/// Strips the unified-diff section from successful file modification tool results
/// before projecting them into the model context layer.
///
/// This maintains clean context separation:
/// - Presentation layer (TUI, WebUI, display log) retains the full diff for user inspection.
/// - Model context layer receives only the concise success acknowledgement, preventing
///   diff-marker context degradation, token bloating, and prompt-cache invalidation.
pub(crate) fn strip_tool_result_diff_for_model(text: &str) -> std::borrow::Cow<'_, str> {
    // Partial edit results contain failure diagnostics before the presentation
    // diff; only split on unambiguous git/unified file headers so diagnostic
    // lines (like `---` or `@@ -` quotes) can never be truncated.
    if text.starts_with("Partially applied:") {
        let mut cut_idx = None;
        for marker in ["\n--- a/", "\ndiff --git "] {
            if let Some(idx) = text.find(marker) {
                cut_idx = Some(cut_idx.map_or(idx, |cur: usize| cur.min(idx)));
            }
        }
        if let Some(idx) = cut_idx {
            let concise = text[..idx].trim_end();
            if !concise.is_empty() {
                return std::borrow::Cow::Owned(concise.to_string());
            }
        }
        return std::borrow::Cow::Borrowed(text);
    }

    // Locate the diff section FIRST. Success/failure is decided from the PREAMBLE
    // only: a created/edited file may legitimately contain `failed` / `error:` in
    // its own content (inside the diff), which must not be mistaken for a failed
    // tool call — otherwise the presentation-only diff would leak into the model
    // context and bloat the prompt.
    let diff_markers = ["\n--- a/", "\n--- ", "\n@@ -", "\ndiff --git "];
    let mut cut_idx = None;
    for marker in &diff_markers {
        if let Some(idx) = text.find(marker) {
            cut_idx = Some(cut_idx.map_or(idx, |cur: usize| cur.min(idx)));
        }
    }
    let preamble = cut_idx.map_or(text, |idx| &text[..idx]);

    // Only strip if the preamble looks like a successful file edit/write result
    let is_edit_success = (preamble.contains("has been updated successfully")
        || preamble.contains("has been created")
        || preamble.contains("Edited ")
        || preamble.contains("Created ")
        || preamble.contains("Overwrote "))
        && !preamble.contains("failed")
        && !preamble.contains("error:")
        && !preamble.contains("Error:");

    if !is_edit_success {
        return std::borrow::Cow::Borrowed(text);
    }

    if let Some(idx) = cut_idx {
        let concise = text[..idx].trim_end();
        if !concise.is_empty() {
            return std::borrow::Cow::Owned(concise.to_string());
        }
    }

    std::borrow::Cow::Borrowed(text)
}

/// Map an HTTP error status to a plain-language headline so the TUI shows the
/// *cause*, not a bare `HTTP 401:` (which, when the server returns an empty
/// body, carried no hint at all). Shared by every provider protocol
/// (openai-compat, Responses, Anthropic/Claude, Gemini) so the wording stays consistent
/// regardless of which wire format hit the error.
///
/// 401/402 get a headline, and for those the provider's raw `detail` is
/// deliberately DROPPED — the headline already says it and this short form folds
/// cleanly into the interrupted-turn summary (`✗ 已中断：账户余额不足（HTTP 402）`).
/// 403 and other responses stay raw because JeikCode reuses that status for
/// session-concurrency conflicts and their structured reason must survive. 429
/// must keep the literal `HTTP 429: ` prefix the kernel rate-limit path
/// (`rate_limit_server_message`) strips. Everything else keeps
/// `HTTP {code}: {detail}` (the detail is the only signal there).
pub(crate) fn friendly_http_error(code: u16, detail: &str) -> String {
    let headline = match code {
        401 => jeikcode_config::i18n::format_agent_status_unauthorized(),
        402 => jeikcode_config::i18n::format_agent_status_insufficient_balance(),
        502 | 503 => {
            let base = jeikcode_config::i18n::format_agent_status_upstream_unavailable();
            return if detail.trim().is_empty()
                || detail.trim() == "Bad Gateway"
                || detail.trim() == "Service Unavailable"
            {
                format!("{base} (HTTP {code})")
            } else {
                format!("{base} (HTTP {code}): {detail}")
            };
        }
        504 => {
            let base = jeikcode_config::i18n::format_agent_status_response_timeout();
            return if detail.trim().is_empty() || detail.trim() == "Gateway Timeout" {
                format!("{base} (HTTP {code})")
            } else {
                format!("{base} (HTTP {code}): {detail}")
            };
        }
        _ => {
            if code != 429 && detail.trim().is_empty() {
                return format!("HTTP {code}");
            }
            return format!("HTTP {code}: {detail}");
        }
    };
    format!("{headline} (HTTP {code})")
}

// ---------------------------------------------------------------------------
// 跨协议共享 L1 基础设施（provider_scope / URL / 扩展字段 / 错误解析 / ID 清洗）
// ---------------------------------------------------------------------------

/// 构造稳定的内置协议来源作用域：`{protocol}:{endpoint_identity}::{model}`。
/// `endpoint_identity` 优先使用配置中的 `provider_identity`（如 `provider_name`），
/// 缺失时回退到规范化的 `base_url`（去末尾 `/` 并小写），均为空时回退 `"default"`。
pub(crate) fn build_provider_scope(
    protocol: &str,
    provider_identity: Option<&str>,
    base_url: &str,
    model: &str,
) -> String {
    let identity = provider_identity
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let trimmed = base_url.trim().trim_end_matches('/').to_ascii_lowercase();
            if trimmed.is_empty() {
                "default".to_string()
            } else {
                trimmed
            }
        });
    let scope = format!("{protocol}:{identity}::{model}");
    if let Some(host) = extract_url_host(base_url) {
        if let Ok(mut guard) = scope_host_store().lock() {
            if guard.len() >= MAX_SESSION_COMPAT_ENTRIES && !guard.contains_key(&scope) {
                guard.clear();
            }
            guard.insert(scope.clone(), host);
        }
    }
    scope
}

/// 从 URL 中提取标准化的 `host[:port]`（剥离协议前缀与 `/v1`、`/v1beta` 等路径及查询串）。
pub(crate) fn extract_url_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (_, rest) = trimmed.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, h)| h)
        .trim_end_matches(':')
        .to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn scope_host_store() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn lookup_scope_host(scope: &str) -> Option<String> {
    scope_host_store().lock().ok()?.get(scope).cloned()
}

/// Provider capability cache: model-level structured reasoning compatibility
/// profile. Legacy endpoint-keyed string entries remain readable as fallback;
/// new learned values are stored under the full `protocol:identity::model`
/// scope so different models on one endpoint do not pollute each other.
fn provider_capability_key(scope: &str) -> String {
    scope
        .split_once("::")
        .map(|(left, _)| left.to_string())
        .unwrap_or_else(|| scope.to_string())
}

fn provider_capability_store() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, reasoning_compat::ReasoningCompatProfile>,
> {
    static STORE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<String, reasoning_compat::ReasoningCompatProfile>,
        >,
    > = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let mut map = std::collections::HashMap::new();
        let root_dir = crate::paths::config_dir();
        let cache_path = root_dir.join("cache").join("provider-capabilities.json");
        let legacy_path = root_dir.join("provider-capabilities.json");
        let path = if cache_path.exists() {
            cache_path
        } else {
            legacy_path
        };
        if let Ok(raw) = std::fs::read(&path) {
            if let Ok(disk) =
                serde_json::from_slice::<std::collections::HashMap<String, serde_json::Value>>(&raw)
            {
                for (key, value) in disk {
                    if let Some(raw_wire) = value.as_str() {
                        let mut profile = reasoning_compat::ReasoningCompatProfile::default();
                        profile.off_wire = Some(raw_wire.to_string());
                        profile.source = Some("legacy".to_string());
                        map.insert(key, profile);
                    } else if let Ok(profile) = serde_json::from_value(value) {
                        map.insert(key, profile);
                    }
                }
            }
        }
        std::sync::Mutex::new(map)
    })
}

fn config_reasoning_override_store() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, reasoning_compat::ReasoningCompatProfile>,
> {
    static STORE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<String, reasoning_compat::ReasoningCompatProfile>,
        >,
    > = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Register user-level reasoning compatibility overrides from config.toml for
/// the exact model scope. Called by provider construction on every build/reload.
pub fn register_reasoning_compat_config_override(
    protocol: &str,
    provider_identity: Option<&str>,
    base_url: &str,
    model: &str,
    off_wire: Option<String>,
    replay_policy: Option<String>,
    tool_signature_bypass: Option<String>,
    history_echo: Option<String>,
    require_assistant_field: Option<bool>,
) {
    let scope = build_provider_scope(protocol, provider_identity, base_url, model);
    let mut guard = match config_reasoning_override_store().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if off_wire.is_none()
        && replay_policy.is_none()
        && tool_signature_bypass.is_none()
        && history_echo.is_none()
        && require_assistant_field.is_none()
    {
        guard.remove(&scope);
        return;
    }
    let mut profile = reasoning_compat::ReasoningCompatProfile::default();
    profile.off_wire = off_wire
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    profile.replay_policy = replay_policy
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    profile.tool_signature_bypass = tool_signature_bypass
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    profile.history_echo = history_echo
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| v == "include" || v == "exclude");
    profile.require_assistant_field = require_assistant_field;
    profile.source = Some("config".to_string());
    guard.insert(scope, profile);
}

/// 字段级合并：完整 scope profile 优先，缺失字段从 legacy endpoint key 补齐；
/// 避免新写入的完整 scope profile 遮蔽旧 legacy 缓存中的 `off_wire` 等信息。
fn merge_missing_profile_fields(
    dst: &mut reasoning_compat::ReasoningCompatProfile,
    src: &reasoning_compat::ReasoningCompatProfile,
) {
    if dst.off_wire.is_none() {
        dst.off_wire = src.off_wire.clone();
    }
    if dst.allowed_efforts.is_empty() {
        dst.allowed_efforts = src.allowed_efforts.clone();
    }
    if !dst.reasoning_mandatory {
        dst.reasoning_mandatory = src.reasoning_mandatory;
    }
    if dst.replay_policy.is_none() {
        dst.replay_policy = src.replay_policy.clone();
    }
    if dst.tool_signature_bypass.is_none() {
        dst.tool_signature_bypass = src.tool_signature_bypass.clone();
    }
    if dst.history_echo.is_none() {
        dst.history_echo = src.history_echo.clone();
    }
    if dst.require_assistant_field.is_none() {
        dst.require_assistant_field = src.require_assistant_field;
    }
    if dst.strict_unsupported.is_none() {
        dst.strict_unsupported = src.strict_unsupported;
    }
    if dst.source.is_none() {
        dst.source = src.source.clone();
    }
    if dst.verified_at_ms.is_none() {
        dst.verified_at_ms = src.verified_at_ms;
    }
}

fn load_learned_reasoning_compat_profile(
    scope: &str,
) -> Option<reasoning_compat::ReasoningCompatProfile> {
    let guard = provider_capability_store().lock().ok()?;
    let now_ms = now_epoch_ms();
    let fresh = |p: reasoning_compat::ReasoningCompatProfile| {
        (!reasoning_compat::is_probe_profile_expired(&p, now_ms)).then_some(p)
    };
    let exact = guard.get(scope).cloned().and_then(fresh);
    let legacy_key = provider_capability_key(scope);
    let legacy = (legacy_key != scope)
        .then(|| guard.get(&legacy_key).cloned().and_then(fresh))
        .flatten();
    match (exact, legacy) {
        (Some(mut profile), Some(legacy)) => {
            merge_missing_profile_fields(&mut profile, &legacy);
            Some(profile)
        }
        (Some(profile), None) => Some(profile),
        (None, Some(legacy)) => Some(legacy),
        (None, None) => None,
    }
}

pub(crate) fn load_reasoning_compat_profile(
    scope: &str,
) -> Option<reasoning_compat::ReasoningCompatProfile> {
    let mut learned = load_learned_reasoning_compat_profile(scope);
    let mut overrides = None;
    if let Ok(guard) = config_reasoning_override_store().lock() {
        overrides = guard.get(scope).cloned();
    }
    match (&mut learned, overrides) {
        (Some(profile), Some(config)) => {
            if config.off_wire.is_some() {
                profile.off_wire = config.off_wire;
            }
            if config.replay_policy.is_some() {
                profile.replay_policy = config.replay_policy;
            }
            if config.tool_signature_bypass.is_some() {
                profile.tool_signature_bypass = config.tool_signature_bypass;
            }
            if config.history_echo.is_some() {
                profile.history_echo = config.history_echo;
            }
            if config.require_assistant_field.is_some() {
                profile.require_assistant_field = config.require_assistant_field;
            }
            profile.source = Some("config".to_string());
            Some(profile.clone())
        }
        (None, Some(config)) => Some(config),
        (Some(profile), None) => Some(profile.clone()),
        (None, None) => None,
    }
}

fn save_provider_capability_store(
    snapshot: &std::collections::HashMap<String, reasoning_compat::ReasoningCompatProfile>,
) {
    let dir = crate::paths::config_dir().join("cache");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec_pretty(snapshot) else {
        return;
    };
    let path = dir.join("provider-capabilities.json");
    if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(&dir) {
        use std::io::Write;
        if tmp.write_all(&bytes).is_ok() && tmp.as_file_mut().sync_all().is_ok() {
            let _ = tmp.persist(&path);
        }
    }
}

pub(crate) fn store_reasoning_compat_profile(
    scope: &str,
    profile: reasoning_compat::ReasoningCompatProfile,
) {
    let snapshot = {
        let Ok(mut guard) = provider_capability_store().lock() else {
            return;
        };
        guard.insert(scope.to_string(), profile);
        guard.clone()
    };
    save_provider_capability_store(&snapshot);
}

pub(crate) fn update_reasoning_compat_profile(
    scope: &str,
    update: impl FnOnce(&mut reasoning_compat::ReasoningCompatProfile),
) {
    // Update the LEARNED profile only; config overrides remain layered on read so a
    // temporary config value never leaks into provider-capabilities.json.
    let mut profile = load_learned_reasoning_compat_profile(scope).unwrap_or_default();
    update(&mut profile);
    store_reasoning_compat_profile(scope, profile);
}

pub(crate) fn load_off_wire_override(scope: &str) -> Option<String> {
    load_reasoning_compat_profile(scope).and_then(|p| p.off_wire)
}

pub(crate) fn store_off_wire_override(scope: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    update_reasoning_compat_profile(scope, |profile| {
        profile.off_wire = Some(value.to_string());
        profile.touched_by_probe();
    });
}

pub(crate) fn store_off_recovery(
    scope: &str,
    wire: &str,
    allowed_efforts: Vec<String>,
    reasoning_mandatory: bool,
) {
    let wire = wire.trim();
    if wire.is_empty() {
        return;
    }
    update_reasoning_compat_profile(scope, |profile| {
        profile.off_wire = Some(wire.to_string());
        if !allowed_efforts.is_empty() {
            profile.allowed_efforts = allowed_efforts;
        }
        profile.reasoning_mandatory = reasoning_mandatory;
        profile.touched_by_probe();
    });
}

pub(crate) fn load_replay_policy_override(scope: &str) -> Option<String> {
    load_reasoning_compat_profile(scope).and_then(|p| p.replay_policy)
}

pub(crate) fn store_replay_policy_override(scope: &str, policy: &str) {
    update_reasoning_compat_profile(scope, |profile| {
        profile.replay_policy = Some(policy.to_string());
        profile.touched_by_probe();
    });
}

fn parse_history_echo(value: &str) -> Option<ReasoningPolicy> {
    match value.trim().to_ascii_lowercase().as_str() {
        "include" => Some(ReasoningPolicy::Include),
        "exclude" => Some(ReasoningPolicy::Exclude),
        _ => None,
    }
}

pub(crate) fn load_history_echo_override(scope: &str) -> Option<ReasoningPolicy> {
    load_reasoning_compat_profile(scope)
        .and_then(|profile| profile.history_echo.as_deref().and_then(parse_history_echo))
}

pub(crate) fn store_history_echo_override(scope: &str, value: &str) {
    let Some(policy) = parse_history_echo(value) else {
        return;
    };
    let normalized = match policy {
        ReasoningPolicy::Include => "include",
        ReasoningPolicy::Exclude => "exclude",
    };
    update_reasoning_compat_profile(scope, |profile| {
        profile.history_echo = Some(normalized.to_string());
        profile.touched_by_probe();
    });
}

pub(crate) fn load_require_assistant_field_override(scope: &str) -> bool {
    load_reasoning_compat_profile(scope)
        .and_then(|profile| profile.require_assistant_field)
        .unwrap_or(false)
}

pub(crate) fn store_require_assistant_field_override(scope: &str) {
    update_reasoning_compat_profile(scope, |profile| {
        profile.require_assistant_field = Some(true);
        profile.touched_by_probe();
    });
}

pub(crate) fn load_strict_unsupported_override(scope: &str) -> bool {
    load_reasoning_compat_profile(scope)
        .and_then(|profile| profile.strict_unsupported)
        .unwrap_or(false)
}

pub(crate) fn store_strict_unsupported_override(scope: &str) {
    update_reasoning_compat_profile(scope, |profile| {
        profile.strict_unsupported = Some(true);
        profile.touched_by_probe();
    });
}

/// 统一 resolved 历史回传策略：显式 config override > 会话级排除 > 全局 learned profile > 协议默认。
pub(crate) fn resolve_effective_history_policy(
    scope: &str,
    explicit: Option<ReasoningPolicy>,
    default_policy: ReasoningPolicy,
) -> ReasoningPolicy {
    if let Some(policy) = explicit {
        return policy;
    }
    load_history_echo_override(scope).unwrap_or(default_policy)
}

/// 判断历史中是否混入了非 `target_scope` 来源（跨协议或跨模型）的未拒绝思考块。
/// 未携带 `provider` 标记的历史旧字段（如早期快照或纯单模型测试夹具）不视为异源块，
/// 避免把原生不支持回放的陌生模型误归类为外来污染。
pub(crate) fn has_foreign_or_cross_model_reasoning(
    messages: &[jeikcode_kernel::message::Message],
    target_scope: &str,
    legacy_same_provider: Option<&str>,
) -> bool {
    messages.iter().any(|m| {
        if m.role != jeikcode_kernel::message::Role::Assistant {
            return false;
        }
        let foreign_block = m.reasoning_blocks.iter().any(|b| {
            !b.is_rejected_for(target_scope)
                && b.provider.as_deref().is_some_and(|p| {
                    p != target_scope && legacy_same_provider.is_none_or(|legacy| p != legacy)
                })
        });
        if foreign_block {
            return true;
        }
        let has_flat = m.reasoning.as_deref().is_some_and(|s| !s.is_empty());
        has_flat
            && !m.reasoning_rejected_for.iter().any(|s| s == target_scope)
            && m.reasoning_provider.as_deref().is_some_and(|p| {
                p != target_scope && legacy_same_provider.is_none_or(|legacy| p != legacy)
            })
    })
}

pub(crate) fn messages_have_reasoning_payload(
    messages: &[jeikcode_kernel::message::Message],
) -> bool {
    messages.iter().any(|message| {
        message.role == jeikcode_kernel::message::Role::Assistant
            && (message
                .reasoning
                .as_deref()
                .is_some_and(|text| !text.is_empty())
                || !message.reasoning_blocks.is_empty())
    })
}

fn parse_scope_parts(scope: &str) -> Option<(&str, &str, &str)> {
    let (left, model) = scope.split_once("::")?;
    let (protocol, identity) = left.split_once(':')?;
    Some((protocol, identity, model))
}

/// 判断历史思考块与当前请求目标是否属于“同协议 + 同提供商 Host（忽略 `/v1` 等路径差异）”。
/// 精确同模型匹配应由调用方优先判断；此函数用于识别同提供商同协议下的跨模型切换。
pub(crate) fn is_same_host_same_protocol(
    block_scope: Option<&str>,
    target_scope: &str,
    target_base_url: Option<&str>,
) -> bool {
    let Some(b_scope) = block_scope else {
        return false;
    };
    let (Some((b_proto, b_ident, _)), Some((t_proto, t_ident, _))) =
        (parse_scope_parts(b_scope), parse_scope_parts(target_scope))
    else {
        return false;
    };
    if b_proto != t_proto {
        return false;
    }
    let host_a = extract_url_host(b_ident).or_else(|| lookup_scope_host(b_scope));
    let host_b = target_base_url
        .and_then(extract_url_host)
        .or_else(|| extract_url_host(t_ident))
        .or_else(|| lookup_scope_host(target_scope));
    match (host_a, host_b) {
        (Some(ha), Some(hb)) => ha == hb,
        (None, None) => !b_ident.is_empty() && b_ident.eq_ignore_ascii_case(t_ident),
        _ => false,
    }
}

pub(crate) fn has_same_host_raw_reasoning(
    messages: &[jeikcode_kernel::message::Message],
    target_scope: &str,
    target_base_url: Option<&str>,
) -> bool {
    messages.iter().any(|m| {
        m.role == jeikcode_kernel::message::Role::Assistant
            && m.reasoning_blocks.iter().any(|b| {
                b.provider.as_deref() != Some(target_scope)
                    && b.raw_item
                        .as_ref()
                        .is_some_and(serde_json::Value::is_object)
                    && is_same_host_same_protocol(
                        b.provider.as_deref(),
                        target_scope,
                        target_base_url,
                    )
            })
    })
}

pub(crate) fn should_downgrade_same_host_raw(err: &jeikcode_kernel::stream::ProviderError) -> bool {
    matches!(err.http_status, Some(400 | 422))
        && !err.is_context_overflow()
        && !err.is_auth_or_non_compat_client_error()
}

/// 会话级协议适配记忆（按 `(session_id, provider_scope)` 隔离保存，并持久化到 `$JEIKCODE_HOME/session-compat/`）。
/// 同一会话内来回切换模型重建 Provider 或重启进程后，通过 `bind_session_id` 自动恢复已学到的
/// 后端兼容偏好（无需跨实例广播，也不会污染其他会话）。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionCompatProfile {
    #[serde(default, skip_serializing_if = "is_false")]
    pub responses_strict_unsupported: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub responses_foreign_sig_passthrough: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub gemini_omit_call_ids: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_tool_sig_bypass: Option<jeikcode_kernel::provider::ToolSignatureBypassMode>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub same_host_raw_downgraded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub chat_effort_unsupported: bool,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub chat_max_tokens_field_override: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    pub chat_stream_usage_unsupported: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub chat_strict_unsupported: bool,
    /// 会话级历史推理排除（用于模糊 400 报错，不污染全局 `provider-capabilities.json`）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub history_exclude: bool,
    /// 会话级 `prompt_cache_retention` / `prompt_cache_options` 禁用位。
    #[serde(default, skip_serializing_if = "is_false")]
    pub prompt_cache_ttl_unsupported: bool,
    /// 预留给新增厂商/定制适配器的通用扩展槽，按自定义键持久化任意兼容偏好。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub custom_flags: BTreeMap<String, Value>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

impl SessionCompatProfile {
    /// 读取自定义扩展兼容开关或配置值。
    pub fn custom_flag(&self, key: &str) -> Option<&Value> {
        self.custom_flags.get(key)
    }

    /// 写入自定义扩展兼容开关或配置值；传入 `Value::Null` 视为清除该键。
    pub fn set_custom_flag(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        if value.is_null() {
            self.custom_flags.remove(&key);
        } else {
            self.custom_flags.insert(key, value);
        }
    }

    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Default)]
struct SessionCompatCache {
    profiles: HashMap<(String, String), SessionCompatProfile>,
    loaded_sessions: HashSet<String>,
}

fn session_compat_store() -> &'static std::sync::Mutex<SessionCompatCache> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<SessionCompatCache>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(SessionCompatCache::default()))
}

const MAX_SESSION_COMPAT_ENTRIES: usize = 2048;

fn session_compat_dir() -> std::path::PathBuf {
    crate::paths::config_dir().join("session-compat")
}

fn session_compat_file_path(dir: &std::path::Path, session_id: &str) -> std::path::PathBuf {
    let prefix: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    let label = if prefix.is_empty() {
        "session"
    } else {
        prefix.as_str()
    };
    let hash = fnv1a_64(session_id, 0);
    dir.join(format!("{label}-{hash:016x}.json"))
}

#[cfg(all(feature = "session", feature = "codeintel"))]
fn sqlite_session_compat_store() -> Option<crate::session::SqliteSessionStore> {
    let home = crate::paths::config_dir();
    if crate::session::active_storage_engine_mode(&home)
        != crate::session::StorageEngineMode::Sqlite
    {
        return None;
    }
    crate::session::SqliteSessionStore::open_shared(&home.join("data")).ok()
}

fn ensure_session_loaded(cache: &mut SessionCompatCache, dir: &std::path::Path, sid: &str) {
    if cache.loaded_sessions.contains(sid) {
        return;
    }
    #[cfg(all(feature = "session", feature = "codeintel"))]
    if let Some(store) = sqlite_session_compat_store() {
        if let Ok(Some(raw)) = store.load_session_doc(sid, "provider_compat") {
            if let Ok(map) = serde_json::from_slice::<BTreeMap<String, SessionCompatProfile>>(&raw)
            {
                if cache.profiles.len().saturating_add(map.len()) >= MAX_SESSION_COMPAT_ENTRIES {
                    cache.profiles.clear();
                    cache.loaded_sessions.clear();
                }
                for (scope, profile) in map {
                    if !profile.is_empty() {
                        cache.profiles.insert((sid.to_string(), scope), profile);
                    }
                }
            }
            cache.loaded_sessions.insert(sid.to_string());
            return;
        }
    }
    let path = session_compat_file_path(dir, sid);
    if let Ok(raw) = std::fs::read(&path) {
        if let Ok(map) = serde_json::from_slice::<BTreeMap<String, SessionCompatProfile>>(&raw) {
            #[cfg(all(feature = "session", feature = "codeintel"))]
            if let Some(store) = sqlite_session_compat_store() {
                if store.save_session_doc(sid, "provider_compat", &raw).is_ok() {
                    let _ = std::fs::remove_file(&path);
                }
            }
            if cache.profiles.len().saturating_add(map.len()) >= MAX_SESSION_COMPAT_ENTRIES {
                cache.profiles.clear();
                cache.loaded_sessions.clear();
            }
            for (scope, profile) in map {
                if !profile.is_empty() {
                    cache.profiles.insert((sid.to_string(), scope), profile);
                }
            }
        }
    }
    cache.loaded_sessions.insert(sid.to_string());
}

fn persist_session_entries(cache: &SessionCompatCache, dir: &std::path::Path, sid: &str) {
    let entries: BTreeMap<String, SessionCompatProfile> = cache
        .profiles
        .iter()
        .filter(|((s, _), profile)| s == sid && !profile.is_empty())
        .map(|((_, scope), profile)| (scope.clone(), profile.clone()))
        .collect();
    #[cfg(all(feature = "session", feature = "codeintel"))]
    if let Some(store) = sqlite_session_compat_store() {
        if entries.is_empty() {
            let _ = store.delete_session_doc(sid, "provider_compat");
            let _ = std::fs::remove_file(session_compat_file_path(dir, sid));
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(&entries) {
            if store
                .save_session_doc(sid, "provider_compat", &bytes)
                .is_ok()
            {
                let _ = std::fs::remove_file(session_compat_file_path(dir, sid));
                return;
            }
        }
        tracing::warn!(
            session_id = sid,
            "failed to persist provider_compat to SQLite; skipping legacy flat file write"
        );
        return;
    }
    if entries.is_empty() {
        let _ = std::fs::remove_file(session_compat_file_path(dir, sid));
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec_pretty(&entries) else {
        return;
    };
    let path = session_compat_file_path(dir, sid);
    if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir) {
        use std::io::Write;
        if tmp.write_all(&bytes).is_ok() && tmp.as_file_mut().sync_all().is_ok() {
            let _ = tmp.persist(&path);
        }
    }
}

/// Remove cached and persisted per-session provider compatibility flags on session delete.
pub fn delete_session_compat(session_id: &str) {
    let sid = session_id.trim();
    if sid.is_empty() {
        return;
    }
    if let Ok(mut guard) = session_compat_store().lock() {
        guard.profiles.retain(|(s, _), _| s != sid);
        guard.loaded_sessions.remove(sid);
    }
    let dir = session_compat_dir();
    let _ = std::fs::remove_file(session_compat_file_path(&dir, sid));
    #[cfg(all(feature = "session", feature = "codeintel"))]
    if let Some(store) = sqlite_session_compat_store() {
        let _ = store.delete_session_doc(sid, "provider_compat");
    }
}

fn load_session_compat_in(
    cache: &mut SessionCompatCache,
    dir: &std::path::Path,
    session_id: &str,
    scope: &str,
) -> Option<SessionCompatProfile> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return None;
    }
    ensure_session_loaded(cache, dir, sid);
    cache
        .profiles
        .get(&(sid.to_string(), scope.to_string()))
        .cloned()
}

fn update_session_compat_in(
    cache: &mut SessionCompatCache,
    dir: &std::path::Path,
    session_id: &str,
    scope: &str,
    f: impl FnOnce(&mut SessionCompatProfile),
) {
    let sid = session_id.trim();
    if sid.is_empty() {
        return;
    }
    ensure_session_loaded(cache, dir, sid);
    let key = (sid.to_string(), scope.to_string());
    if cache.profiles.len() >= MAX_SESSION_COMPAT_ENTRIES && !cache.profiles.contains_key(&key) {
        cache.profiles.clear();
        cache.loaded_sessions.clear();
        ensure_session_loaded(cache, dir, sid);
    }
    let mut updated = cache.profiles.get(&key).cloned().unwrap_or_default();
    let before = updated.clone();
    f(&mut updated);
    if updated == before {
        return;
    }
    if updated.is_empty() {
        cache.profiles.remove(&key);
    } else {
        cache.profiles.insert(key, updated);
    }
    persist_session_entries(cache, dir, sid);
}

/// 读取指定 `(session_id, scope)` 已记忆的后端兼容画像（先查内存缓存，缺失时按需从磁盘加载）。
pub fn load_session_compat(session_id: &str, scope: &str) -> Option<SessionCompatProfile> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return None;
    }
    let dir = session_compat_dir();
    let mut guard = session_compat_store().lock().ok()?;
    load_session_compat_in(&mut guard, &dir, sid, scope)
}

/// 更新指定 `(session_id, scope)` 的后端兼容画像；仅在画像实际发生变化时原子落盘。
pub fn update_session_compat(
    session_id: &str,
    scope: &str,
    f: impl FnOnce(&mut SessionCompatProfile),
) {
    let sid = session_id.trim();
    if sid.is_empty() {
        return;
    }
    let dir = session_compat_dir();
    let Ok(mut guard) = session_compat_store().lock() else {
        return;
    };
    update_session_compat_in(&mut guard, &dir, sid, scope, f);
}

fn is_host_root_url(clean_base: &str) -> bool {
    let Some((_, rest)) = clean_base.split_once("://") else {
        return false;
    };
    !rest.is_empty() && !rest.contains('/')
}

/// 幂等拼接协议端点路径：
/// - 已自带目标后缀（如 `/chat/completions`、`/responses`）时不再重复拼接；
/// - 非自定义（`full_url = false`）且仅为无查询参数的主机根路径（如 `https://hk.junv.top`）时自动补齐 `/v1`；
/// - 已带 `/v1`、`/v4`、`/v1beta` 等版本段或其他非根路径/查询参数时原样保留并仅追加目标后缀。
pub(crate) fn append_endpoint_path_idempotent(base_url: &str, suffix: &str) -> String {
    let (path_raw, query_opt) = match base_url.trim().split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (base_url.trim(), None),
    };
    let clean_base = path_raw.trim_end_matches('/');
    let norm_suffix = if suffix.starts_with('/') {
        suffix.to_string()
    } else {
        format!("/{suffix}")
    };
    let full_path = if clean_base
        .to_ascii_lowercase()
        .ends_with(&norm_suffix.to_ascii_lowercase())
    {
        clean_base.to_string()
    } else if query_opt.is_none() && is_host_root_url(clean_base) {
        format!("{clean_base}/v1{norm_suffix}")
    } else {
        format!("{clean_base}{norm_suffix}")
    };
    match query_opt {
        Some(q) if !q.is_empty() => format!("{full_path}?{q}"),
        _ => full_path,
    }
}

/// 将通用配置中的自定义 Header 附加到出站请求（跳过空键）。
pub(crate) fn apply_extra_headers(
    mut req: reqwest::RequestBuilder,
    extra_headers: Option<&BTreeMap<String, String>>,
) -> reqwest::RequestBuilder {
    if let Some(headers) = extra_headers {
        for (k, v) in headers {
            let key = k.trim();
            if !key.is_empty() {
                req = req.header(key, v.as_str());
            }
        }
    }
    req
}

/// 将通用配置中的自定义 JSON 对象字段合并到请求体顶层。
pub(crate) fn merge_extra_body(body: &mut Value, extra_body: Option<&Value>) {
    if let (Some(dst), Some(Value::Object(src))) = (body.as_object_mut(), extra_body) {
        for (k, v) in src {
            if !k.trim().is_empty() {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// 剥离呈现层 diff 并将空工具输出归一化为 `"(no tool output)"`，
/// 防止严格网关拒收空 `tool_result` 或空字符串 `content`。
pub(crate) fn normalize_tool_result_text_for_wire(text: &str) -> Cow<'_, str> {
    let stripped = strip_tool_result_diff_for_model(text);
    if stripped.is_empty() {
        Cow::Borrowed("(no tool output)")
    } else {
        stripped
    }
}

/// 将对话中途出现的非首部 `Role::System` 包装为 XML 转义后的 `<system-update>` 用户提示，
/// 保持消息时序且不破坏前序 Prompt Cache，亦不触发单首部 system 模板 400。
pub(crate) fn wrap_system_update(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<system-update>\n{escaped}\n</system-update>")
}

/// 按 Unicode 标量字符数安全截断字符串（用于 `prompt_cache_key` ≤ 64 字符等约束）。
pub(crate) fn truncate_unicode_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// 生成跨轮次无碰撞的随机工具调用 ID（基于 `getrandom`，失败时回退单调序号）。
pub(crate) fn generate_random_call_id(prefix: &str) -> String {
    static FALLBACK_SEQ: AtomicU64 = AtomicU64::new(1);
    let mut bytes = [0u8; 8];
    if getrandom::getrandom(&mut bytes).is_ok() {
        let mut hex = String::with_capacity(16);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        format!("{prefix}_{hex}")
    } else {
        let seq = FALLBACK_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{prefix}_{ts:x}_{seq}")
    }
}

/// 判断 SSE `data:` 负载是否为空白、`"null"` 或保活注释（如 `: keepalive`），应静默跳过。
pub(crate) fn is_sse_keepalive_or_null(data: &str) -> bool {
    let trimmed = data.trim();
    trimmed.is_empty() || trimmed == "null" || trimmed.starts_with(':')
}

/// 统一修复出站历史中的工具参数 JSON 字符串（供 Chat / Responses 复用）。
/// - 空白归为 `"{}"`；
/// - 经 `argument_repair::repair_tool_args` 修复 Windows 路径、尾逗号等；
/// - 若仍不可解析为 JSON，安全包裹为 `{"input": raw}` 避免网关拒收非法 JSON 字符串。
pub(crate) fn repair_tool_arguments_for_wire(tool_name: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "{}".to_string();
    }
    let repaired = crate::argument_repair::repair_tool_args(tool_name, trimmed);
    if serde_json::from_str::<Value>(&repaired).is_ok() {
        return repaired;
    }
    json!({ "input": trimmed }).to_string()
}

fn truncate_error_text(s: &str) -> String {
    const CAP: usize = 2048;
    if s.len() <= CAP {
        return s.to_string();
    }
    let mut end = CAP;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn looks_like_html_page(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("<!doctype"))
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("<html"))
}

fn json_error_code_value(code: &Value) -> Option<String> {
    match code {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn format_structured_error_obj(err: &Value) -> String {
    let msg = err
        .get("message")
        .or_else(|| err.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let typ = err
        .get("type")
        .or_else(|| err.get("__type"))
        .or_else(|| err.get("status"))
        .or_else(|| err.pointer("/metadata/error_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let code = err
        .get("code")
        .and_then(json_error_code_value)
        .or_else(|| {
            err.pointer("/innererror/code")
                .and_then(json_error_code_value)
        })
        .or_else(|| {
            err.get("details")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .find_map(|d| d.get("reason").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
        });
    let tag = match (typ, code) {
        (Some(t), Some(c)) if !t.eq_ignore_ascii_case(&c) => format!("[{t}/{c}] "),
        (Some(t), _) => format!("[{t}] "),
        (None, Some(c)) => format!("[{c}] "),
        (None, None) => String::new(),
    };
    let combined = format!("{tag}{msg}");
    if combined.trim().is_empty() {
        truncate_error_text(&err.to_string())
    } else {
        truncate_error_text(combined.trim())
    }
}

fn unwrap_error_envelope(v: &Value) -> &Value {
    // Gemini 流式/HTTP 报错有时以单元素 JSON 数组 `[{"error": {...}}]` 返回。
    if let Some(first) = v.as_array().and_then(|arr| arr.first()) {
        first
    } else {
        v
    }
}

/// 统一结构化 HTTP 错误体提取（OpenAI / Anthropic / Gemini / FastAPI / AWS / GLM / HTML 网关页）。
/// HTML 错误页返回空串，避免把大段网页源码刷屏输出到终端。
pub(crate) fn extract_http_error_detail(text: &str) -> String {
    if looks_like_html_page(text) {
        return String::new();
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(text.trim()) {
        let v = unwrap_error_envelope(&parsed);
        if let Some(detail) = v.get("detail") {
            if detail.is_object() {
                return format_structured_error_obj(detail);
            }
            if let Some(s) = detail.as_str() {
                return truncate_error_text(s.trim());
            }
        }
        if let Some(err) = v.get("error") {
            if err.is_object() {
                return format_structured_error_obj(err);
            }
            if let Some(s) = err.as_str() {
                return truncate_error_text(s.trim());
            }
        }
        if let Some(first_err) = v
            .get("errors")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
        {
            if first_err.is_object() {
                return format_structured_error_obj(first_err);
            }
            if let Some(s) = first_err.as_str() {
                return truncate_error_text(s.trim());
            }
        }
        if v.get("message")
            .or_else(|| v.get("Message"))
            .and_then(Value::as_str)
            .is_some()
        {
            return format_structured_error_obj(v);
        }
    }
    truncate_error_text(text.trim())
}

fn extract_code_from_obj(err: &Value) -> Option<String> {
    err.pointer("/innererror/code")
        .and_then(json_error_code_value)
        .or_else(|| {
            err.get("details")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .find_map(|d| d.get("reason").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
        })
        .or_else(|| {
            err.pointer("/metadata/error_type")
                .and_then(json_error_code_value)
        })
        .or_else(|| err.get("code").and_then(json_error_code_value))
        .or_else(|| err.get("type").and_then(json_error_code_value))
        .or_else(|| err.get("__type").and_then(json_error_code_value))
        .or_else(|| err.get("status").and_then(json_error_code_value))
}

/// 从任意协议的错误 JSON 响应中提取结构化错误码（供 `ProviderError.code` 与分类器判定）。
pub(crate) fn extract_provider_error_code(text: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(text.trim()).ok()?;
    extract_provider_error_code_from_value(&parsed)
}

pub(crate) fn extract_provider_error_code_from_value(val: &Value) -> Option<String> {
    let v = unwrap_error_envelope(val);
    // 兼容 Responses API 的 `response.failed`（错误嵌在 `/response/error`），避免回退误读根节点的 `type: "response.failed"`。
    v.pointer("/response/error")
        .and_then(extract_code_from_obj)
        .or_else(|| v.get("error").and_then(extract_code_from_obj))
        .or_else(|| v.get("detail").and_then(extract_code_from_obj))
        .or_else(|| {
            v.get("errors")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(extract_code_from_obj)
        })
        .or_else(|| extract_code_from_obj(v))
}

/// 中流读取错误统一构造：若属于陈旧连接或 TLS 记录损坏，先重建连接池以免下一轮重连复用坏连接。
pub(crate) fn build_stream_read_error(
    client: &openai_compat::SwappableClient,
    url: &str,
    err: &reqwest::Error,
    emitted_replay_sensitive: bool,
) -> jeikcode_kernel::stream::ProviderError {
    if retry::is_stale_connection_error(err) || retry::chain_has_tls_corruption(err) {
        if let Err(rebuild_error) = client.rebuild(jeikcode_config::tls::should_cap_url(url)) {
            return rebuild_error;
        }
    }
    jeikcode_kernel::stream::ProviderError {
        retryable: false,
        resumable: true,
        message: retry::stream_read_error_message(
            err,
            if emitted_replay_sensitive {
                retry::StreamReadRecovery::PartialResponse
            } else {
                retry::StreamReadRecovery::Interrupted
            },
        ),
        ..Default::default()
    }
}

fn extract_embedded_http_status(val: &Value) -> Option<u16> {
    for key in ["status", "status_code", "http_status", "code"] {
        if let Some(v) = val.get(key) {
            let parsed = match v {
                Value::Number(n) => n.as_u64().and_then(|u| u16::try_from(u).ok()),
                Value::String(s) => s.trim().parse::<u16>().ok(),
                _ => None,
            };
            if let Some(code) = parsed.filter(|c| (400..600).contains(c)) {
                return Some(code);
            }
        }
    }
    None
}

/// 根据 SSE 流内 JSON 错误载荷判定其瞬态/限流属性，统一生成 `ProviderError`。
///
/// 约定：
/// - 上下文超窗（`is_context_overflow()`）与确定性客户端/鉴权/计费/安全错误保持
///   `retryable: false, resumable: false`，确保超窗可走压缩自愈且确定性报错不空转；
/// - 流内限流补全 `http_status: Some(429)`，交由内核 429 限流等待分支处理；
/// - 流内服务端瞬态故障设置 `resumable: true`，交由内核 `StreamDrop` 统一阶梯恢复。
pub(crate) fn build_stream_json_error(
    payload: &Value,
    message: String,
    code: Option<String>,
) -> jeikcode_kernel::stream::ProviderError {
    let mut err = jeikcode_kernel::stream::ProviderError {
        retryable: false,
        resumable: false,
        message,
        http_status: None,
        code,
        retry_after_secs: None,
    };

    if err.is_context_overflow() || err.is_auth_or_non_compat_client_error() {
        return err;
    }

    let root = unwrap_error_envelope(payload);
    let err_obj = root
        .pointer("/response/error")
        .or_else(|| root.get("error"))
        .unwrap_or(root);
    let embedded_status =
        extract_embedded_http_status(err_obj).or_else(|| extract_embedded_http_status(root));

    if let Some(s) = embedded_status {
        if (400..500).contains(&s) && !matches!(s, 408 | 425 | 429) {
            err.http_status = Some(s);
            return err;
        }
    }

    let code_lower = err
        .code
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let type_lower = err_obj
        .get("type")
        .or_else(|| err_obj.get("__type"))
        .or_else(|| err_obj.pointer("/metadata/error_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let status_str_lower = err_obj
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let msg_lower = err.message.to_ascii_lowercase();

    if matches!(
        code_lower.as_str(),
        "invalid_request_error"
            | "invalid_argument"
            | "bad_request"
            | "validation_error"
            | "not_found_error"
            | "not_found"
            | "failed_precondition"
            | "unauthenticated"
            | "permission_denied"
            | "permission_error"
            | "authentication_error"
            | "content_filter"
            | "safety"
            | "recitation"
            | "blocklist"
            | "prohibited_content"
            | "refusal"
            | "billing_hard_limit_reached"
            | "insufficient_balance"
            | "1113"
    ) || matches!(
        type_lower.as_str(),
        "invalid_request_error"
            | "invalid_argument"
            | "bad_request"
            | "not_found_error"
            | "authentication_error"
            | "permission_error"
    ) || matches!(
        status_str_lower.as_str(),
        "invalid_argument"
            | "permission_denied"
            | "unauthenticated"
            | "not_found"
            | "failed_precondition"
    ) {
        return err;
    }

    if msg_lower.contains("content_filter")
        || msg_lower.contains("safety filter")
        || msg_lower.contains("prohibited_content")
        || msg_lower.contains("invalid_request_error")
        || msg_lower.contains("(http 400,")
        || msg_lower.contains("(http 400)")
        || msg_lower.contains("billing")
        || msg_lower.contains("余额不足")
        || msg_lower.contains("请充值")
        || msg_lower.contains("无可用资源包")
    {
        return err;
    }

    let is_rate_limit = embedded_status == Some(429)
        || matches!(
            code_lower.as_str(),
            "rate_limit_error"
                | "rate_limit_exceeded"
                | "rate_limited"
                | "too_many_requests"
                | "throttling_error"
                | "throttlingexception"
                | "resource_exhausted"
        )
        || matches!(
            type_lower.as_str(),
            "rate_limit_error"
                | "rate_limit_exceeded"
                | "rate_limited"
                | "too_many_requests"
                | "throttling_error"
                | "throttlingexception"
                | "tokens_limit_exceeded"
        )
        || status_str_lower == "resource_exhausted"
        || msg_lower.contains("rate limit")
        || msg_lower.contains("too many requests");

    if is_rate_limit {
        err.http_status = Some(429);
        return err;
    }

    let is_transient = embedded_status.is_some_and(retry::is_retryable_status)
        || matches!(
            code_lower.as_str(),
            "server_error"
                | "internal_error"
                | "internal"
                | "api_error"
                | "overloaded_error"
                | "overloaded"
                | "service_unavailable"
                | "unavailable"
                | "bad_gateway"
                | "gateway_timeout"
                | "deadline_exceeded"
                | "upstream_error"
                | "model_error"
                | "engine_overloaded"
                | "aborted"
                | "timeout"
                | "network_error"
        )
        || matches!(
            type_lower.as_str(),
            "server_error"
                | "internal_error"
                | "api_error"
                | "overloaded_error"
                | "service_unavailable"
                | "bad_gateway"
                | "gateway_timeout"
                | "upstream_error"
                | "model_error"
                | "engine_overloaded"
        )
        || matches!(
            status_str_lower.as_str(),
            "unavailable" | "deadline_exceeded" | "internal" | "aborted"
        )
        || msg_lower.contains("model provider failed")
        || msg_lower.contains("please try again")
        || msg_lower.contains("try again later")
        || msg_lower.contains("retry your request")
        || msg_lower.contains("temporarily unavailable")
        || msg_lower.contains("service unavailable")
        || msg_lower.contains("server is busy")
        || msg_lower.contains("currently overloaded")
        || msg_lower.contains("overloaded")
        || msg_lower.contains("internal server error")
        || msg_lower.contains("bad gateway")
        || msg_lower.contains("gateway timeout")
        || (msg_lower.contains("upstream")
            && (msg_lower.contains("error")
                || msg_lower.contains("timeout")
                || msg_lower.contains("reset")
                || msg_lower.contains("unavailable")
                || msg_lower.contains("closed")));

    if is_transient {
        err.resumable = true;
    }
    err
}

/// 工具调用 ID 清洗方言（对齐 OpenCode 跨模型投影规范）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolIdScrubMode {
    /// Anthropic / Claude：`^[a-zA-Z0-9_-]+$`（最长 64 字符）。
    Anthropic,
    /// OpenAI / Azure：最长 40 字符。
    OpenAi40,
    /// Mistral / Devstral / Codestral / Pixtral / Mixtral：严格 9 位 `[A-Za-z0-9]`。
    Mistral9,
}

fn fnv1a_64(input: &str, salt: u32) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    if salt > 0 {
        for b in salt.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn encode_base62_fixed(mut value: u64, len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        out.push(ALPHABET[(value % 62) as usize] as char);
        value /= 62;
    }
    out.into_iter().collect()
}

fn scrub_single_tool_id(raw: &str, mode: ToolIdScrubMode, salt: u32) -> String {
    match mode {
        ToolIdScrubMode::Mistral9 => {
            if salt == 0 && raw.len() == 9 && raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return raw.to_string();
            }
            // 确定性 9 位 `[A-Za-z0-9]`（62^9 > 1.35e16，碰撞概率极低；salt 用于消歧）。
            let h = fnv1a_64(raw, salt);
            encode_base62_fixed(h, 9)
        }
        ToolIdScrubMode::Anthropic => {
            let valid = !raw.is_empty()
                && raw.len() <= 64
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if valid && salt == 0 {
                return raw.to_string();
            }
            let mut cleaned: String = raw
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if cleaned.is_empty() {
                cleaned.push_str("toolu");
            }
            let suffix = format!("_{:08x}", (fnv1a_64(raw, salt) & 0xffff_ffff) as u32);
            let max_prefix = 64usize.saturating_sub(suffix.len());
            cleaned.truncate(max_prefix);
            format!("{cleaned}{suffix}")
        }
        ToolIdScrubMode::OpenAi40 => {
            if !raw.is_empty() && raw.len() <= 40 && salt == 0 {
                return raw.to_string();
            }
            let prefix: String = raw
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .take(31)
                .collect();
            let prefix = if prefix.is_empty() {
                "call".to_string()
            } else {
                prefix
            };
            let suffix = format!("_{:08x}", (fnv1a_64(raw, salt) & 0xffff_ffff) as u32);
            let max_prefix = 40usize.saturating_sub(suffix.len());
            let truncated: String = prefix.chars().take(max_prefix).collect();
            format!("{truncated}{suffix}")
        }
    }
}

/// 为整段对话历史中的全部 `tool_call_id` 构造确定性、无碰撞的清洗映射表，
/// 保证出站时 `tool_calls[].id` 与对应 `tool_results[].tool_call_id` 100% 对齐。
pub(crate) fn scrub_tool_call_id_map(
    messages: &[jeikcode_kernel::message::Message],
    mode: ToolIdScrubMode,
) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut register = |raw: &str| {
        if map.contains_key(raw) {
            return;
        }
        let mut salt = 0u32;
        loop {
            let candidate = scrub_single_tool_id(raw, mode, salt);
            if used.insert(candidate.clone()) {
                map.insert(raw.to_string(), candidate);
                break;
            }
            salt = salt.wrapping_add(1);
        }
    };
    for msg in messages {
        for tc in &msg.tool_calls {
            register(&tc.id);
        }
        if let Some(call_id) = &msg.tool_call_id {
            register(call_id);
        }
    }
    map
}

/// Recursively clean tool parameter schemas for universal LLM wire compatibility.
///
/// Cleans external MCP artifacts (leaked headers, pseudo-objects like Brave Search),
/// converts Draft-6+ `const: "val"` to OpenAPI-3.0-standard `enum: ["val"]`, and
/// strips meta keywords like `$schema`/`$id` that cause upstream 400s. Standard
/// JSON Schema unions are preserved: protocol-specific dialect projection lives in
/// [`tool_schema`] instead of destructively flattening the schema here.
pub(crate) fn sanitize_schema_for_wire(val: &Value) -> Value {
    let sanitized = crate::schema_sanitizer::sanitize_mcp_schema(val.clone());
    sanitize_schema_for_wire_inner(&sanitized, 0)
}

const MAX_WIRE_SANITIZE_DEPTH: usize = 64;

fn sanitize_schema_for_wire_inner(val: &Value, depth: usize) -> Value {
    if depth > MAX_WIRE_SANITIZE_DEPTH {
        return val.clone();
    }
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                // Strip unsupported meta fields
                if k == "$schema" || k == "$id" {
                    continue;
                }
                // Convert const to enum
                if k == "const" {
                    out.insert("enum".to_string(), json!([v]));
                    continue;
                }
                out.insert(k.clone(), sanitize_schema_for_wire_inner(v, depth + 1));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| sanitize_schema_for_wire_inner(item, depth + 1))
                .collect(),
        ),
        _ => val.clone(),
    }
}

#[cfg(test)]
mod session_affinity_tests {
    use super::apply_session_affinity;

    fn headers(session_id: &str) -> reqwest::header::HeaderMap {
        apply_session_affinity(
            reqwest::Client::new().post("http://127.0.0.1/probe"),
            session_id,
        )
        .build()
        .expect("request builds offline")
        .headers()
        .clone()
    }

    #[test]
    fn every_transport_advertises_our_own_brand_session_header() {
        // 所有协议共用这一个定义：探测与真实对话发送完全相同的自家品牌会话头。
        let head = headers("probe-1234");
        assert_eq!(head.get("x-jeikcode-session-id").unwrap(), "probe-1234");
        assert_eq!(head.get("x-session-id").unwrap(), "probe-1234");
        assert!(
            head.get("x-opencode-session").is_none(),
            "only our own brand is advertised"
        );
    }

    #[test]
    fn unbound_requests_omit_the_session_headers() {
        let head = headers("");
        assert!(head.get("x-jeikcode-session-id").is_none());
        assert!(head.get("x-session-id").is_none());
    }
}

#[cfg(test)]
mod coalesce_tests {
    use super::push_system_coalesced;
    use serde_json::json;

    #[test]
    fn merges_runs_and_preserves_non_system_boundaries() {
        let mut out = Vec::new();
        push_system_coalesced(&mut out, "persona");
        push_system_coalesced(&mut out, "memory");
        assert_eq!(
            out,
            vec![json!({"role":"system","content":"persona\n\nmemory"})]
        );
        // A non-system entry breaks the run: a later system would start a fresh block.
        out.push(json!({"role":"user","content":"hi"}));
        push_system_coalesced(&mut out, "late");
        assert_eq!(
            out.len(),
            3,
            "system after a user is NOT merged into the leading block"
        );
        assert_eq!(out[2], json!({"role":"system","content":"late"}));
    }

    #[test]
    fn empty_text_does_not_inject_blank_separator() {
        let mut out = Vec::new();
        push_system_coalesced(&mut out, "");
        push_system_coalesced(&mut out, "real");
        assert_eq!(out, vec![json!({"role":"system","content":"real"})]);
    }
}

#[cfg(test)]
mod wire_dump_tests {
    use super::wire_dump_to;
    use serde_json::json;

    #[test]
    fn writes_body_as_req_json_into_dir() {
        let dir = tempfile::tempdir().unwrap();
        let body = json!({"model": "deepseek-v4", "messages": [{"role": "user", "content": "hi"}]});
        wire_dump_to(dir.path(), "deepseek-v4", &body);

        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 1, "one dump file written: {files:?}");
        let name = &files[0];
        assert!(name.ends_with(".req.json"), "req.json suffix: {name}");
        assert!(name.contains("deepseek-v4"), "model in filename: {name}");

        // The dumped bytes round-trip to the exact body (byte-level content preserved).
        let written = std::fs::read_to_string(dir.path().join(name)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
        assert_eq!(parsed, body, "dumped JSON equals the outbound body");
    }

    #[test]
    fn model_name_is_filename_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        // A slash / colon in a model id must not escape the dir or break the path.
        wire_dump_to(dir.path(), "org/model:v1", &json!({}));
        let name = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            !name.contains('/') && !name.contains(':'),
            "unsafe chars stripped: {name}"
        );
        assert!(
            name.contains("org_model_v1"),
            "sanitized model retained: {name}"
        );
    }

    #[test]
    fn sanitize_schema_converts_const_and_normalizes_one_of() {
        use super::sanitize_schema_for_wire;

        // Test 1: const conversion
        let s = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "object",
            "properties": {
                "kind": { "const": "working_tree" }
            }
        });
        let sanitized = sanitize_schema_for_wire(&s);
        assert!(!sanitized.as_object().unwrap().contains_key("$schema"));
        assert_eq!(
            sanitized["properties"]["kind"]["enum"],
            json!(["working_tree"])
        );

        // Test 2: standard JSON Schema unions are preserved (no synthetic
        // `kind` discriminator). Protocol-specific projection owns dialects.
        let one_of_schema = json!({
            "oneOf": [
                { "type": "object", "properties": { "kind": { "const": "working_tree" } }, "required": ["kind"] },
                { "type": "object", "properties": { "kind": { "const": "staged" } }, "required": ["kind"] },
                { "type": "object", "properties": { "kind": { "const": "range" }, "base": { "type": "string" } }, "required": ["kind", "base"] }
            ],
            "description": "Scope selection"
        });
        let res = sanitize_schema_for_wire(&one_of_schema);
        assert_eq!(res["type"], "object");
        assert_eq!(res["description"], "Scope selection");
        let variants = res["oneOf"].as_array().expect("oneOf preserved");
        assert_eq!(variants.len(), 3);
        assert_eq!(
            variants[0]["properties"]["kind"]["enum"],
            json!(["working_tree"])
        );
        assert_eq!(variants[2]["properties"]["base"]["type"], "string");
        assert!(res.get("properties").is_none(), "must not flatten oneOf");
    }

    #[test]
    fn test_sanitize_schema_cleans_headers_and_preserves_array() {
        use super::sanitize_schema_for_wire;

        let tool_schema = json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search query" },
                "goggles": { "type": "array", "items": { "type": "string" }, "description": "Goggles URLs" },
                "accept": { "type": "string", "description": "HTTP Accept header" },
                "user-agent": { "type": "string", "description": "HTTP User-Agent" }
            },
            "required": ["query", "accept"]
        });

        let sanitized = sanitize_schema_for_wire(&tool_schema);
        let props = sanitized.get("properties").unwrap().as_object().unwrap();

        // Leaked headers stripped
        assert!(!props.contains_key("accept"));
        assert!(!props.contains_key("user-agent"));

        // Required cleaned
        let req = sanitized.get("required").unwrap().as_array().unwrap();
        assert_eq!(req, &vec![json!("query")]);

        // goggles preserves type: "array" and items (vital for Gemini API)
        assert_eq!(props["goggles"]["type"], "array");
        assert_eq!(props["goggles"]["items"], json!({ "type": "string" }));
    }

    #[test]
    fn test_strip_tool_result_diff_for_model() {
        use super::strip_tool_result_diff_for_model;

        // 1. Successful edit with diff: diff is stripped, concise success is kept
        let full_edit = "The file src/main.rs has been updated successfully (1 replacement). Edited successfully.\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,3 +1,3 @@\n-old\n+new";
        let model_view = strip_tool_result_diff_for_model(full_edit);
        assert_eq!(
            model_view,
            "The file src/main.rs has been updated successfully (1 replacement). Edited successfully."
        );

        // 2. Edit with auto-heal note: note and success kept, diff stripped
        let heal_edit = "⚠️ **[Auto-heal Note]**: A conflict was resolved.\n\nThe file src/lib.rs has been updated successfully (2 replacements).\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -10,2 +10,2 @@\n-a\n+b";
        let heal_model_view = strip_tool_result_diff_for_model(heal_edit);
        assert_eq!(
            heal_model_view,
            "⚠️ **[Auto-heal Note]**: A conflict was resolved.\n\nThe file src/lib.rs has been updated successfully (2 replacements)."
        );

        // 3. Failed edit: preserved entirely for error diagnosis
        let failed_edit = "edit: hunk 1/1 failed. old_string not found in file.";
        let failed_model_view = strip_tool_result_diff_for_model(failed_edit);
        assert_eq!(failed_model_view, failed_edit);

        // 4. Non-edit output: preserved entirely
        let read_output = "Line 1\nLine 2\nLine 3";
        assert_eq!(strip_tool_result_diff_for_model(read_output), read_output);

        // 5. A created file whose CONTENT (inside the diff) contains `failed` /
        //    `error:` must still be stripped: the failure heuristic reads the
        //    preamble only, never the presentation diff.
        let created_with_failure_words = "Created src/x.rs (42 bytes, 2 lines)\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -0,0 +1,2 @@\n+fn failed() {}\n+// error: keep this out of the model view";
        assert_eq!(
            strip_tool_result_diff_for_model(created_with_failure_words),
            "Created src/x.rs (42 bytes, 2 lines)"
        );

        // 6. Partial edit result: strip trailing presentation diff while keeping
        //    the summary and [Failure k] diagnostics intact.
        let partial_edit = "Partially applied: 9/10 hunks succeeded. The file WAS modified.\nApplied: edits[0, 1, 2, 4, 5, 6, 7, 8, 9]\nFailed: edits[3]\n\n[Failure 1] edits[3]:\nCould not find old_string in src/main.rs.\n--- separator inside diagnostic\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,2 +1,2 @@\n-old\n+new";
        assert_eq!(
            strip_tool_result_diff_for_model(partial_edit),
            "Partially applied: 9/10 hunks succeeded. The file WAS modified.\nApplied: edits[0, 1, 2, 4, 5, 6, 7, 8, 9]\nFailed: edits[3]\n\n[Failure 1] edits[3]:\nCould not find old_string in src/main.rs.\n--- separator inside diagnostic"
        );
    }
}

#[cfg(test)]
mod l1_shared_compat_tests {
    use super::*;
    use jeikcode_kernel::message::Message;
    use jeikcode_kernel::tool::ToolCall;

    #[test]
    fn append_endpoint_path_idempotent_avoids_duplication_and_keeps_query() {
        assert_eq!(
            append_endpoint_path_idempotent("https://api.example.com/v1", "/chat/completions"),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            append_endpoint_path_idempotent(
                "https://api.example.com/v1/chat/completions/",
                "/chat/completions"
            ),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            append_endpoint_path_idempotent(
                "https://azure.example.com/openai/deployments/d1?api-version=2025-01-01",
                "/chat/completions"
            ),
            "https://azure.example.com/openai/deployments/d1/chat/completions?api-version=2025-01-01"
        );
        assert_eq!(
            append_endpoint_path_idempotent(
                "https://api.example.com/v1/responses?api-version=preview",
                "/responses"
            ),
            "https://api.example.com/v1/responses?api-version=preview"
        );
        assert_eq!(
            append_endpoint_path_idempotent("https://hk.junv.top", "/chat/completions"),
            "https://hk.junv.top/v1/chat/completions"
        );
        assert_eq!(
            append_endpoint_path_idempotent("https://hk.junv.top/", "/responses"),
            "https://hk.junv.top/v1/responses"
        );
        assert_eq!(
            append_endpoint_path_idempotent(
                "https://open.bigmodel.cn/api/paas/v4",
                "/chat/completions"
            ),
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert_eq!(
            append_endpoint_path_idempotent("https://proxy.example.com/v1beta", "/responses"),
            "https://proxy.example.com/v1beta/responses"
        );
        assert_eq!(
            append_endpoint_path_idempotent(
                "https://hk.junv.top?api-version=2025-01-01",
                "/chat/completions"
            ),
            "https://hk.junv.top/chat/completions?api-version=2025-01-01"
        );
    }

    #[test]
    fn build_provider_scope_uses_identity_or_normalized_base_url() {
        assert_eq!(
            build_provider_scope("responses", Some("my-grok"), "https://x/v1", "grok-4"),
            "responses:my-grok::grok-4"
        );
        assert_eq!(
            build_provider_scope("chat", None, "https://API.Example.com/v1/", "gpt-5"),
            "chat:https://api.example.com/v1::gpt-5"
        );
    }

    #[test]
    fn foreign_or_cross_model_reasoning_ignores_unattributed_legacy_and_catches_other_scopes() {
        let mut legacy = Message::assistant("ok", vec![]);
        legacy.reasoning = Some("legacy thought".into());
        assert!(!has_foreign_or_cross_model_reasoning(
            &[legacy],
            "chat:a::m2",
            None
        ));

        let mut foreign = Message::assistant("ok", vec![]);
        foreign
            .reasoning_blocks
            .push(jeikcode_kernel::message::ReasoningBlock {
                text: "other".into(),
                opaque: None,
                provider: Some("anthropic:a::claude".into()),
                id: None,
                raw_item: None,
                rejected_for: Vec::new(),
            });
        assert!(has_foreign_or_cross_model_reasoning(
            &[foreign.clone()],
            "responses:b::gpt",
            Some("openai-responses")
        ));
        foreign.mark_foreign_reasoning_rejected("responses:b::gpt");
        assert!(!has_foreign_or_cross_model_reasoning(
            &[foreign],
            "responses:b::gpt",
            Some("openai-responses")
        ));
    }

    #[test]
    fn extract_http_error_detail_strips_html_and_parses_structured_envelopes() {
        assert_eq!(
            extract_http_error_detail("<!DOCTYPE html><html><body>502 Bad Gateway</body></html>"),
            ""
        );
        assert_eq!(
            extract_http_error_detail("<html><h1>404 Not Found</h1></html>"),
            ""
        );
        assert_eq!(
            extract_http_error_detail(
                r#"{"error":{"message":"bad key","type":"invalid_request_error","code":"invalid_api_key"}}"#
            ),
            "[invalid_request_error/invalid_api_key] bad key"
        );
        assert_eq!(
            extract_http_error_detail(
                r#"[{"error":{"code":400,"message":"API key not valid","status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}]"#
            ),
            "[INVALID_ARGUMENT/400] API key not valid"
        );
        assert_eq!(
            extract_provider_error_code(
                r#"[{"error":{"code":400,"message":"API key not valid","status":"INVALID_ARGUMENT","details":[{"reason":"API_KEY_INVALID"}]}}]"#
            )
            .as_deref(),
            Some("API_KEY_INVALID")
        );
        assert_eq!(
            extract_http_error_detail(r#"{"errors":[{"message":"upstream failed"}]}"#),
            "upstream failed"
        );
    }

    #[test]
    fn normalize_tool_output_and_system_update_wrap_properly() {
        assert_eq!(normalize_tool_result_text_for_wire(""), "(no tool output)");
        assert_eq!(normalize_tool_result_text_for_wire("ok"), "ok");
        assert_eq!(
            wrap_system_update("a < b & c > d"),
            "<system-update>\na &lt; b &amp; c &gt; d\n</system-update>"
        );
        assert_eq!(truncate_unicode_chars("你好世界abcdef", 4), "你好世界");
        assert!(is_sse_keepalive_or_null("null"));
        assert!(is_sse_keepalive_or_null(": keepalive"));
        assert!(is_sse_keepalive_or_null("   "));
        assert!(!is_sse_keepalive_or_null(r#"{"id":"1"}"#));
    }

    #[test]
    fn generate_random_call_id_is_unique_across_calls() {
        let a = generate_random_call_id("gemini_call");
        let b = generate_random_call_id("gemini_call");
        assert!(a.starts_with("gemini_call_"));
        assert_ne!(a, b);
    }

    #[test]
    fn scrub_tool_call_id_map_enforces_each_dialect_without_collisions() {
        let m1 = Message::assistant(
            "",
            vec![
                ToolCall {
                    id: "call:with.dots/and spaces".into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "call_with_dots_and_spaces".into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "x".repeat(55),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
            ],
        );
        let m2 = Message::tool_result("call:with.dots/and spaces", "ok", false);
        let msgs = [m1, m2];

        let anth = scrub_tool_call_id_map(&msgs, ToolIdScrubMode::Anthropic);
        for v in anth.values() {
            assert!(!v.is_empty() && v.len() <= 64);
            assert!(v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
        }
        assert_ne!(
            anth["call:with.dots/and spaces"],
            anth["call_with_dots_and_spaces"]
        );

        let oai = scrub_tool_call_id_map(&msgs, ToolIdScrubMode::OpenAi40);
        for v in oai.values() {
            assert!(v.len() <= 40, "expected <= 40 chars, got {}", v.len());
        }

        let mis = scrub_tool_call_id_map(&msgs, ToolIdScrubMode::Mistral9);
        let mut uniq = HashSet::new();
        for v in mis.values() {
            assert_eq!(v.len(), 9);
            assert!(v.bytes().all(|b| b.is_ascii_alphanumeric()));
            assert!(uniq.insert(v.clone()));
        }
    }

    #[test]
    fn extract_url_host_and_same_host_same_protocol_ignore_paths() {
        assert_eq!(
            extract_url_host("https://API.OpenKodo.top/v1/chat/completions?k=1").as_deref(),
            Some("api.openkodo.top")
        );
        assert_eq!(
            extract_url_host("http://127.0.0.1:8080/v1beta").as_deref(),
            Some("127.0.0.1:8080")
        );
        assert!(extract_url_host("my-alias").is_none());

        let scope_a = build_provider_scope(
            "chat",
            Some("alias-a"),
            "https://gateway.example.com/v1",
            "model-a",
        );
        let scope_b = build_provider_scope(
            "chat",
            Some("alias-b"),
            "https://gateway.example.com/v2/extra",
            "model-b",
        );
        let scope_resp = build_provider_scope(
            "responses",
            Some("alias-r"),
            "https://gateway.example.com/v1",
            "model-a",
        );

        assert!(is_same_host_same_protocol(
            Some(&scope_a),
            &scope_b,
            Some("https://gateway.example.com/v2/extra")
        ));
        assert!(!is_same_host_same_protocol(
            Some(&scope_a),
            &scope_resp,
            Some("https://gateway.example.com/v1")
        ));
        assert!(!is_same_host_same_protocol(
            Some(&scope_a),
            "chat:https://other.example.com/v1::model-b",
            Some("https://other.example.com/v1")
        ));
    }

    #[test]
    fn session_compat_profile_persists_to_disk_and_reloads_on_cold_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache1 = SessionCompatCache::default();

        update_session_compat_in(&mut cache1, dir.path(), "sess-disk-1", "chat:a::m1", |p| {
            p.same_host_raw_downgraded = true;
            p.chat_effort_unsupported = true;
            p.chat_max_tokens_field_override = 2;
            p.chat_stream_usage_unsupported = true;
            p.chat_strict_unsupported = true;
            p.set_custom_flag("vendor_quirk", json!("no_top_p"));
        });
        update_session_compat_in(
            &mut cache1,
            dir.path(),
            "sess-disk-1",
            "gemini:g::m2",
            |p| {
                p.gemini_omit_call_ids = true;
                p.gemini_tool_sig_bypass =
                    Some(jeikcode_kernel::provider::ToolSignatureBypassMode::PlainSentinel);
            },
        );

        // Simulate daemon / CLI restart with a fresh empty RAM cache reading the same directory.
        let mut cache2 = SessionCompatCache::default();
        let chat = load_session_compat_in(&mut cache2, dir.path(), "sess-disk-1", "chat:a::m1")
            .expect("chat profile should reload from disk");
        assert!(chat.same_host_raw_downgraded);
        assert!(chat.chat_effort_unsupported);
        assert_eq!(chat.chat_max_tokens_field_override, 2);
        assert!(chat.chat_stream_usage_unsupported);
        assert!(chat.chat_strict_unsupported);
        assert_eq!(chat.custom_flag("vendor_quirk"), Some(&json!("no_top_p")));

        let gem = load_session_compat_in(&mut cache2, dir.path(), "sess-disk-1", "gemini:g::m2")
            .expect("gemini profile should reload from disk");
        assert!(gem.gemini_omit_call_ids);
        assert_eq!(
            gem.gemini_tool_sig_bypass,
            Some(jeikcode_kernel::provider::ToolSignatureBypassMode::PlainSentinel)
        );
        assert!(
            load_session_compat_in(&mut cache2, dir.path(), "sess-other", "chat:a::m1").is_none()
        );

        // Clearing custom flag persists cleanly too.
        update_session_compat_in(&mut cache2, dir.path(), "sess-disk-1", "chat:a::m1", |p| {
            p.set_custom_flag("vendor_quirk", Value::Null);
        });
        let mut cache3 = SessionCompatCache::default();
        let reloaded =
            load_session_compat_in(&mut cache3, dir.path(), "sess-disk-1", "chat:a::m1").unwrap();
        assert!(reloaded.custom_flag("vendor_quirk").is_none());

        // Path-traversal & delimiter characters never escape dir or collide.
        let p_colon = session_compat_file_path(dir.path(), "../evil/sess:1");
        let p_under = session_compat_file_path(dir.path(), "../evil/sess_1");
        assert_eq!(p_colon.parent(), Some(dir.path()));
        assert_eq!(p_under.parent(), Some(dir.path()));
        assert_ne!(p_colon, p_under);
    }

    #[test]
    fn stream_json_error_classifies_transient_rate_limit_and_terminal_cases() {
        // 1. OpenAI/中转常见流内瞬态故障（无显式 code）→ 走 StreamDrop 续写/重发。
        let provider_failed = json!({
            "error": {
                "message": "The model provider failed while generating this response. Please try again."
            }
        });
        let err = build_stream_json_error(
            &provider_failed,
            "provider error: The model provider failed while generating this response. Please try again.".into(),
            None,
        );
        assert!(err.resumable);
        assert!(!err.retryable);
        assert_eq!(err.http_status, None);
        assert_eq!(
            jeikcode_kernel::retry::classify_stream(&err),
            jeikcode_kernel::retry::RetryClass::StreamDrop
        );

        // 2. Anthropic overloaded_error / Responses server_error / Gemini UNAVAILABLE → StreamDrop。
        let overloaded = json!({
            "type": "error",
            "error": { "type": "overloaded_error", "message": "Overloaded" }
        });
        let err_ov = build_stream_json_error(
            &overloaded,
            "provider error: [overloaded_error] Overloaded".into(),
            Some("overloaded_error".into()),
        );
        assert!(err_ov.resumable);
        assert_eq!(err_ov.http_status, None);

        let gemini_unavailable = json!({
            "error": { "code": 503, "message": "upstream unavailable", "status": "UNAVAILABLE" }
        });
        let err_gem = build_stream_json_error(
            &gemini_unavailable,
            "[UNAVAILABLE/503] upstream unavailable".into(),
            Some("503".into()),
        );
        assert!(err_gem.resumable);
        assert_eq!(err_gem.http_status, None);

        // 3. 流内限流 → 补全 http_status=429，走内核限流等待。
        let rate_limit = json!({
            "type": "error",
            "error": { "type": "rate_limit_error", "message": "Rate limit reached" }
        });
        let err_rl = build_stream_json_error(
            &rate_limit,
            "provider error: [rate_limit_error] Rate limit reached".into(),
            Some("rate_limit_error".into()),
        );
        assert_eq!(err_rl.http_status, Some(429));
        assert!(!err_rl.resumable);

        // 4. 上下文超窗、客户端 400、鉴权、余额与安全审核 → 保持 Terminal（不阻断超窗压缩，不空转）。
        let overflow = json!({
            "type": "response.failed",
            "response": {
                "error": {
                    "code": "context_length_exceeded",
                    "message": "Your input exceeds the context window"
                }
            }
        });
        let err_of = build_stream_json_error(
            &overflow,
            "Your input exceeds the context window".into(),
            Some("context_length_exceeded".into()),
        );
        assert!(err_of.is_context_overflow());
        assert!(!err_of.resumable);
        assert!(!err_of.retryable);
        assert_eq!(err_of.http_status, None);

        let bad_req = json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": "invalid parameter" }
        });
        let err_bad = build_stream_json_error(
            &bad_req,
            "provider error: [invalid_request_error] invalid parameter".into(),
            Some("invalid_request_error".into()),
        );
        assert!(!err_bad.resumable);
        assert!(!err_bad.retryable);
        assert_eq!(err_bad.http_status, None);

        let billing = json!({
            "error": { "code": "insufficient_quota", "message": "You exceeded your current quota" }
        });
        let err_bill = build_stream_json_error(
            &billing,
            "provider error: [insufficient_quota] You exceeded your current quota".into(),
            Some("insufficient_quota".into()),
        );
        assert!(!err_bill.resumable);
        assert_eq!(err_bill.http_status, None);

        // 5. Responses `response.failed` 嵌套 `/response/error`（无 `code`，仅 `type: "invalid_request_error"`）
        // 必须提取出 `invalid_request_error` 而非根节点 `type: "response.failed"`，并归类为 Schema 抑制。
        let resp_failed_schema = json!({
            "type": "response.failed",
            "response": {
                "error": {
                    "type": "invalid_request_error",
                    "message": "The provider rejected this request."
                }
            }
        });
        let extracted_code = extract_provider_error_code_from_value(&resp_failed_schema);
        assert_eq!(extracted_code.as_deref(), Some("invalid_request_error"));
        let err_rf = build_stream_json_error(
            &resp_failed_schema,
            "The provider rejected this request.".into(),
            extracted_code,
        );
        assert!(!err_rf.resumable);
        assert!(!err_rf.retryable);
        assert_eq!(
            err_rf.classify_compaction_suppression(),
            Some(jeikcode_kernel::stream::CompactionSuppressionTier::Schema)
        );

        // 6. 内嵌数字状态码 400 回填 `http_status = Some(400)`，网关包装 `code: "upstream_error"`
        // 且消息包含 `(HTTP 400, invalid_request_error)` 时同样保持终态并归类为 Schema。
        let embedded_400 = json!({
            "error": { "status": 400, "message": "bad request" }
        });
        let err_e400 = build_stream_json_error(&embedded_400, "bad request".into(), None);
        assert_eq!(err_e400.http_status, Some(400));
        assert!(!err_e400.resumable);
        assert_eq!(
            err_e400.classify_compaction_suppression(),
            Some(jeikcode_kernel::stream::CompactionSuppressionTier::Schema)
        );

        let wrapped_400 = json!({
            "type": "response.failed",
            "response": {
                "error": {
                    "code": "upstream_error",
                    "message": "command: The provider rejected this request. (HTTP 400, invalid_request_error)"
                }
            }
        });
        let err_w400 = build_stream_json_error(
            &wrapped_400,
            "command: The provider rejected this request. (HTTP 400, invalid_request_error)".into(),
            Some("upstream_error".into()),
        );
        assert!(!err_w400.resumable);
        assert!(!err_w400.retryable);
        assert_eq!(
            err_w400.classify_compaction_suppression(),
            Some(jeikcode_kernel::stream::CompactionSuppressionTier::Schema)
        );
    }
}

#[cfg(test)]
mod reasoning_compat_config_tests {
    use super::*;

    #[test]
    fn config_reasoning_override_is_model_scoped_and_removable() {
        let identity = "cfg-reasoning-override-test-unique";
        let base = "https://compat.example/v1";
        register_reasoning_compat_config_override(
            "chat",
            Some(identity),
            base,
            "model-a",
            Some("off".into()),
            Some("strip_foreign_signatures".into()),
            None,
            Some("exclude".into()),
            Some(true),
        );
        let scope_a = build_provider_scope("chat", Some(identity), base, "model-a");
        let scope_b = build_provider_scope("chat", Some(identity), base, "model-b");
        let profile_a = load_reasoning_compat_profile(&scope_a).expect("override profile");
        assert_eq!(profile_a.off_wire.as_deref(), Some("off"));
        assert_eq!(
            profile_a.replay_policy.as_deref(),
            Some("strip_foreign_signatures")
        );
        assert_eq!(profile_a.history_echo.as_deref(), Some("exclude"));
        assert_eq!(profile_a.require_assistant_field, Some(true));
        assert_eq!(profile_a.source.as_deref(), Some("config"));
        assert!(load_reasoning_compat_profile(&scope_b).is_none());
        assert_eq!(
            resolve_effective_history_policy(&scope_a, None, ReasoningPolicy::Include,),
            ReasoningPolicy::Exclude
        );
        assert_eq!(
            resolve_effective_history_policy(
                &scope_a,
                Some(ReasoningPolicy::Include),
                ReasoningPolicy::Exclude,
            ),
            ReasoningPolicy::Include,
            "explicit config reasoning_history must beat the learned profile"
        );
        assert!(load_require_assistant_field_override(&scope_a));

        register_reasoning_compat_config_override(
            "chat",
            Some(identity),
            base,
            "model-a",
            None,
            None,
            None,
            None,
            None,
        );
        assert!(load_reasoning_compat_profile(&scope_a).is_none());
    }

    #[test]
    fn legacy_profile_fields_merge_into_exact_scope() {
        let mut exact = reasoning_compat::ReasoningCompatProfile {
            history_echo: Some("exclude".into()),
            ..Default::default()
        };
        let legacy = reasoning_compat::ReasoningCompatProfile {
            off_wire: Some("off".into()),
            allowed_efforts: vec!["off".into(), "high".into()],
            reasoning_mandatory: true,
            replay_policy: Some("strip_foreign_signatures".into()),
            require_assistant_field: Some(true),
            source: Some("legacy".into()),
            ..Default::default()
        };
        merge_missing_profile_fields(&mut exact, &legacy);
        assert_eq!(exact.off_wire.as_deref(), Some("off"));
        assert_eq!(exact.allowed_efforts.len(), 2);
        assert!(exact.reasoning_mandatory);
        assert_eq!(
            exact.replay_policy.as_deref(),
            Some("strip_foreign_signatures")
        );
        assert_eq!(exact.history_echo.as_deref(), Some("exclude"));
        assert_eq!(exact.require_assistant_field, Some(true));
    }
}
