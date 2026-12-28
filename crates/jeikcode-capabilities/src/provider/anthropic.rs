//! Anthropic Messages API (`/v1/messages`) `LlmProvider` adapter (Claude Opus / Sonnet
//! / Haiku).
//!
//! Sibling of [`openai_compat`](super::openai_compat) — same seam, different wire. Design
//! notes (grounded in the kernel contract):
//!   - Anthropic's stream is EVENT-typed SSE (`message_start` / `content_block_*` /
//!     `message_delta` / `message_stop`), not OpenAI's choice-delta chunks, so this has
//!     its own [`AnthropicSseDecoder`]. Tool-call args stream as `input_json_delta`
//!     fragments BUFFERED per content-block index and emitted as one whole
//!     [`StreamEvent::ToolCall`] at `content_block_stop` (no partial-tool-call kernel
//!     variant) — plus a live [`StreamEvent::ToolCallDelta`] per fragment.
//!   - THINKING is signed: each `thinking` block carries an opaque `signature` that MUST
//!     be echoed back VERBATIM next turn. The decoder emits the thinking text as
//!     [`StreamEvent::Reasoning`] (live + flat `Message.reasoning`) and the signature as
//!     [`StreamEvent::ReasoningItem`] at `content_block_stop`; the kernel stores one
//!     [`ReasoningBlock`](jeikcode_kernel::message::ReasoningBlock) per block, which this
//!     adapter replays as signed `thinking`/`redacted_thinking` content next request.
//!   - `system` is a TOP-LEVEL request field (not a message role); `max_tokens` is
//!     REQUIRED; tool `input_schema` (not `function.parameters`); `tool_use.input` is a
//!     JSON OBJECT (not a string). Auth is `x-api-key` + `anthropic-version`, not Bearer.
//!   - PREFIX BYTE-STABILITY for prompt caching: the body is built from a BTreeMap-backed
//!     `Map` (sorted on serialize) with no timestamps/uuids, so the same
//!     `(system, messages, tools)` always serialize identically.

use super::openai_compat::SwappableClient;
use super::reasoning::ReasoningPolicy;
use super::retry::{self, RetryPolicy};
use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use jeikcode_kernel::message::{Message, Role};
use jeikcode_kernel::provider::{ChatOptions, LlmProvider, ReasoningEffort, ToolChoice};
use jeikcode_kernel::stream::{ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::{ToolCall, ToolDef};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LEGACY_ANTHROPIC_PROVIDER: &str = "anthropic";
const INTERLEAVED_THINKING_BETA: &str = "interleaved-thinking-2025-05-14";

// ---------------------------------------------------------------------------
// Config + provider
// ---------------------------------------------------------------------------

/// Construction-time config for the Anthropic Messages API adapter. The kernel never
/// sees any of this — it enters the adapter here, off the `LlmProvider` contract.
#[derive(Clone)]
pub struct AnthropicConfig {
    pub api_key: String,
    /// API prefix. A host root (`https://api.anthropic.com`) gets `/v1/messages`.
    /// A custom version suffix (`/v1`, `/v2`, `/v3`, `/v1beta`, …) gets `/messages`
    /// on that version. A URL that already ends with `/messages` is used as-is.
    pub base_url: String,
    pub model: String,
    pub context_window: u32,
    /// REQUIRED output cap for the Messages API. Used when `ChatOptions::max_tokens` is
    /// `None` (Anthropic rejects a request with no `max_tokens`).
    pub max_tokens: u32,
    /// `anthropic-version` header value.
    pub anthropic_version: String,
    /// Enable extended thinking. Off by default. When enabled, emits standard Claude 3.7+
    /// `thinking: {type:"enabled", budget_tokens:...}` or adaptive mode if configured.
    pub thinking: bool,
    /// Explicit thinking enabled/disabled flag from model config.
    pub thinking_enabled: Option<bool>,
    /// Maximum tokens allocated to the thinking phase (`thinking.budget_tokens`).
    /// Defaults to 10000 (or the effort table) when thinking is enabled. The
    /// resolved value is a downstream constraint: it shrinks to leave
    /// [`MIN_ANSWER_TOKENS`](super::thinking::MIN_ANSWER_TOKENS) and never
    /// expands `max_tokens`.
    pub thinking_budget: Option<u32>,
    /// Thinking mode: `"enabled"` (default) or `"adaptive"`.
    pub thinking_type: Option<String>,
    /// Explicit reasoning model flag; `Some(true)` ⇒ `ReasoningPolicy::Include`, `Some(false)` ⇒ `ReasoningPolicy::Exclude`.
    pub reasoning_model: Option<bool>,
    /// Reasoning round-trip policy (`None` -> derive from model/base_url).
    pub reasoning_policy: Option<ReasoningPolicy>,
    /// 模型是否支持原生多模态图片输入（默认 `true`，透传自上层模型能力配置）。
    pub supports_vision: bool,
    /// Forward sampling params (`temperature` / future `top_p` / `top_k`) on the wire.
    /// **Off by default** because the default model is a modern Claude (Opus 4.7+),
    /// which REMOVED these — sending `temperature` 400s — and extended thinking is
    /// likewise incompatible with a custom temperature. Set `true` ONLY for an older
    /// Claude (e.g. Sonnet 3.x / Haiku 3.x) that still accepts them; do not combine
    /// with `thinking`.
    pub send_sampling_params: bool,
    /// Per-chunk stream-idle watchdog: no bytes for this long ⇒ terminal error.
    pub idle_timeout: Duration,
    pub connect_timeout: Duration,
    /// Per-ATTEMPT first-byte (TTFB) watchdog for the OPEN call — see the matching
    /// field on `OpenAiCompatConfig`. A gateway that accepts the connection but never
    /// responds would otherwise hang forever. A timeout is classified retryable.
    pub open_timeout: Duration,
    /// Retry policy for the OPEN call only (mid-stream errors are never retried).
    pub retry: RetryPolicy,
    /// User-Agent sent on every request. `None` ⇒ [`super::DEFAULT_USER_AGENT`]; the
    /// driver injects `jeikcode/<version>` for gateway attribution. See the
    /// `OpenAiCompatConfig::user_agent` doc for why a local const won't do.
    pub user_agent: Option<String>,
    /// Disable TLS certificate verification (self-signed / internal gateways).
    /// Mirrors core's `ProviderConfig::skip_tls_verify`. Default false.
    pub skip_tls_verify: bool,
    /// 稳定的配置/端点身份标识，用于构造 `anthropic:<identity>::<model>` 作用域。
    pub provider_identity: Option<String>,
    /// 鉴权模式：`"x-api-key"`（默认）| `"bearer"` | `"both"` | `"none"`。
    pub auth_mode: Option<String>,
    /// 工具参数 Schema 投影方言覆盖。
    pub tool_schema_sanitizer: Option<String>,
    /// 通用自定义 HTTP Header。
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 通用自定义请求体顶层合并字段。
    pub extra_body: Option<Value>,
    /// 出站 HTTP 策略（探活场景用于强制 DNS pinning 与禁用自动重定向）。
    pub http_policy: crate::http_pool::ProviderHttpPolicy,
    /// 为 true 时原样使用 `base_url` 作为完整请求 URL，不再自动补全 `/v1/messages`。
    pub full_url: bool,
}

impl AnthropicConfig {
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: base_url.into(),
            model: model.into(),
            context_window: 200_000,
            max_tokens: 4096,
            anthropic_version: "2023-06-01".to_string(),
            thinking: false,
            thinking_enabled: None,
            thinking_budget: None,
            thinking_type: None,
            reasoning_model: None,
            reasoning_policy: None,
            supports_vision: true,
            send_sampling_params: false,
            idle_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().idle_watchdog(),
            open_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().open,
            connect_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().connect,
            retry: RetryPolicy::default(),
            user_agent: None,
            skip_tls_verify: false,
            provider_identity: None,
            auth_mode: None,
            tool_schema_sanitizer: None,
            extra_headers: None,
            extra_body: None,
            http_policy: Default::default(),
            full_url: false,
        }
    }
}

pub struct AnthropicProvider {
    cfg: AnthropicConfig,
    policy: ReasoningPolicy,
    client: std::sync::Arc<SwappableClient>,
    url: String,
    /// Stable per-conversation id bound ONCE by the kernel; see the field on
    /// `OpenAiCompatProvider`. `OnceLock` — constant for the provider's life.
    /// Forwarded as `x-jeikcode-session-id` and `x-session-id`. Unset ⇒ omitted.
    session_id: std::sync::OnceLock<String>,
    /// 同协议同 Host 跨模型：若优先转译盲捕报文被 400/422 拒收，降级为通用字段转译。
    same_host_raw_downgraded: AtomicBool,
    /// 会话级历史推理排除（用于模糊 400 报错，不污染全局 `provider-capabilities.json`）。
    session_history_exclude: AtomicBool,
}

fn anthropic_provider_scope(cfg: &AnthropicConfig) -> String {
    super::build_provider_scope(
        "anthropic",
        cfg.provider_identity.as_deref(),
        &cfg.base_url,
        &cfg.model,
    )
}

impl AnthropicProvider {
    pub fn resolve_policy(cfg: &AnthropicConfig) -> ReasoningPolicy {
        cfg.reasoning_policy.unwrap_or_else(|| {
            if cfg.reasoning_model == Some(false) {
                ReasoningPolicy::Exclude
            } else if cfg.thinking
                || cfg.thinking_enabled == Some(true)
                || cfg.reasoning_model == Some(true)
            {
                ReasoningPolicy::Include
            } else {
                ReasoningPolicy::derive(&cfg.model, &cfg.base_url)
            }
        })
    }

    pub fn new(cfg: AnthropicConfig) -> Result<Self, ProviderError> {
        let policy = Self::resolve_policy(&cfg);
        let url = if cfg.full_url {
            cfg.base_url.trim().to_string()
        } else {
            messages_endpoint_url(&cfg.base_url)
        };
        let initial_tls12 = jeikcode_config::tls::should_cap_url(&url);
        let client = std::sync::Arc::new(SwappableClient::new_shared_with_policy(
            cfg.connect_timeout,
            cfg.skip_tls_verify,
            cfg.user_agent.clone(),
            initial_tls12,
            cfg.http_policy.clone(),
        )?);
        Ok(Self {
            cfg,
            policy,
            client,
            url,
            session_id: std::sync::OnceLock::new(),
            same_host_raw_downgraded: AtomicBool::new(false),
            session_history_exclude: AtomicBool::new(false),
        })
    }

    fn scope(&self) -> String {
        anthropic_provider_scope(&self.cfg)
    }

    fn effective_history_policy(&self, scope: &str) -> ReasoningPolicy {
        if let Some(explicit) = self.cfg.reasoning_policy {
            return explicit;
        }
        if self.session_history_exclude.load(Ordering::Relaxed) {
            return ReasoningPolicy::Exclude;
        }
        super::resolve_effective_history_policy(scope, None, self.policy)
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    fn context_window(&self) -> u32 {
        self.cfg.context_window
    }

    fn excludes_reasoning_history(&self) -> bool {
        self.effective_history_policy(&self.scope()) == ReasoningPolicy::Exclude
    }

    fn provider_scope(&self) -> String {
        self.scope()
    }

    fn supports_vision(&self) -> bool {
        self.cfg.supports_vision
    }

    fn bind_session_id(&self, session_id: &str) {
        if self.session_id.set(session_id.to_string()).is_ok() {
            if let Some(profile) = super::load_session_compat(session_id, &self.scope()) {
                if profile.same_host_raw_downgraded {
                    self.same_host_raw_downgraded.store(true, Ordering::Relaxed);
                }
                if profile.history_exclude {
                    self.session_history_exclude.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
        let scope = self.scope();
        let policy = self.cfg.retry.clone();
        let client = self.client.clone();
        let url = self.url.clone();
        let api_key = self.cfg.api_key.clone();
        let anthropic_version = self.cfg.anthropic_version.clone();
        let auth_mode = self.cfg.auth_mode.clone();
        let extra_headers = self.cfg.extra_headers.clone();
        let session_id = self.session_id.get().cloned().unwrap_or_default();
        let idle = self.cfg.idle_timeout;
        let open_timeout = self.cfg.open_timeout;
        let rate_limit_retry_owner = options.rate_limit_retry_owner;
        let mut history_policy = self.effective_history_policy(&scope);
        let mut allow_same_host_raw = !self.same_host_raw_downgraded.load(Ordering::Relaxed)
            && !super::load_replay_policy_override(&scope)
                .as_deref()
                .is_some_and(super::reasoning_compat::policy_requires_foreign_strip);
        let mut omit_thinking_disabled =
            super::load_off_wire_override(&scope).as_deref() == Some("omit");
        let mut thinking_fallback_retried = false;
        let mut history_reasoning_retried = false;
        let mut pending_history_reject_action: Option<
            super::reasoning_compat::HistoryRejectAction,
        > = None;
        let has_same_host_raw = history_policy == ReasoningPolicy::Include
            && super::has_same_host_raw_reasoning(messages, &scope, Some(&self.cfg.base_url));
        let has_foreign_or_cross_model =
            super::has_foreign_or_cross_model_reasoning(messages, &scope, None);

        let resp = loop {
            let body = build_request_body_full(
                &self.cfg.model,
                messages,
                tools,
                options,
                &self.cfg,
                history_policy,
                allow_same_host_raw,
                omit_thinking_disabled,
            );
            super::wire_dump_request(&self.cfg.model, &body); // byte-level dump (JEIKCODE_WIRE_DUMP=1)
            match open_stream(
                &client,
                &url,
                &body,
                &api_key,
                &anthropic_version,
                auth_mode.as_deref(),
                extra_headers.as_ref(),
                &session_id,
                &policy,
                rate_limit_retry_owner,
                open_timeout,
            )
            .await
            {
                Ok(resp) => {
                    if let Some(action) = pending_history_reject_action {
                        match action {
                            super::reasoning_compat::HistoryRejectAction::PromoteGlobalExclude => {
                                self.session_history_exclude.store(true, Ordering::Relaxed);
                                super::update_session_compat(&session_id, &scope, |p| {
                                    p.history_exclude = true;
                                });
                                super::store_history_echo_override(&scope, "exclude");
                            }
                            super::reasoning_compat::HistoryRejectAction::SessionExcludeOnly => {
                                self.session_history_exclude.store(true, Ordering::Relaxed);
                                super::update_session_compat(&session_id, &scope, |p| {
                                    p.history_exclude = true;
                                });
                            }
                            super::reasoning_compat::HistoryRejectAction::RejectForeignBlocksOnly => {}
                        }
                    }
                    break resp;
                }
                Err(err)
                    if allow_same_host_raw
                        && has_same_host_raw
                        && super::should_downgrade_same_host_raw(&err) =>
                {
                    self.same_host_raw_downgraded.store(true, Ordering::Relaxed);
                    super::update_session_compat(&session_id, &scope, |p| {
                        p.same_host_raw_downgraded = true;
                    });
                    allow_same_host_raw = false;
                }
                Err(err)
                    if !history_reasoning_retried
                        && history_policy == ReasoningPolicy::Include
                        && super::messages_have_reasoning_payload(messages)
                        && matches!(
                            super::reasoning_compat::classify_history_rejection(
                                &err,
                                has_foreign_or_cross_model,
                            ),
                            Some(
                                super::reasoning_compat::HistoryRejectAction::SessionExcludeOnly
                                    | super::reasoning_compat::HistoryRejectAction::PromoteGlobalExclude
                            )
                        ) =>
                {
                    let action = super::reasoning_compat::classify_history_rejection(
                        &err,
                        has_foreign_or_cross_model,
                    );
                    history_policy = ReasoningPolicy::Exclude;
                    history_reasoning_retried = true;
                    pending_history_reject_action = action;
                    tracing::info!(
                        scope = %scope,
                        action = ?action,
                        "reasoning compat: Anthropic rejected historical thinking; retrying with history excluded"
                    );
                    continue;
                }
                Err(err) if !thinking_fallback_retried => {
                    if let Some(recovery) = super::reasoning_compat::recover_off_wire_error(
                        &err,
                        options,
                        "anthropic",
                        Some(if omit_thinking_disabled {
                            "omit"
                        } else {
                            "disabled"
                        }),
                    ) {
                        omit_thinking_disabled = true;
                        thinking_fallback_retried = true;
                        super::store_off_recovery(
                            &scope,
                            &recovery.wire,
                            recovery.allowed,
                            recovery.reasoning_mandatory,
                        );
                        tracing::info!(
                            scope = %scope,
                            wire_value = recovery.wire,
                            "reasoning compat: Anthropic disabled-thinking fallback; retrying"
                        );
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        };

        let s = async_stream::stream! {
            let resp = resp;
            loop {
                let mut dec = AnthropicSseDecoder::with_scope(scope.clone());
                let mut emitted_replay_sensitive = false;
                let mut pending_metadata = Vec::new();
                let byte_stream = resp.bytes_stream();
                futures::pin_mut!(byte_stream);
                loop {
                    match tokio::time::timeout(idle, byte_stream.next()).await {
                        Err(_elapsed) => {
                            yield StreamEvent::Error(ProviderError {
                                retryable: false,
                                resumable: true,
                                message: "stream idle timeout".to_string(),
                                ..Default::default()
                            });
                            return;
                        }
                        Ok(None) => {
                            for ev in dec.finish() {
                                if !emitted_replay_sensitive && retry::is_attempt_metadata_event(&ev) {
                                    pending_metadata.push(ev);
                                    continue;
                                }
                                if retry::is_replay_sensitive_event(&ev)
                                    || matches!(ev, StreamEvent::Done { .. } | StreamEvent::Error(_))
                                {
                                    for metadata in pending_metadata.drain(..) { yield metadata; }
                                }
                                emitted_replay_sensitive |= retry::is_replay_sensitive_event(&ev);
                                yield ev;
                            }
                            return;
                        }
                        Ok(Some(Err(e))) => {
                            yield StreamEvent::Error(super::build_stream_read_error(
                                &client,
                                &url,
                                &e,
                                emitted_replay_sensitive,
                            ));
                            return;
                        }
                        Ok(Some(Ok(chunk))) => {
                            let mut saw_done = false;
                            for ev in dec.feed(chunk.as_ref()) {
                                if !emitted_replay_sensitive && retry::is_attempt_metadata_event(&ev) {
                                    pending_metadata.push(ev);
                                    continue;
                                }
                                if retry::is_replay_sensitive_event(&ev)
                                    || matches!(ev, StreamEvent::Done { .. } | StreamEvent::Error(_))
                                {
                                    for metadata in pending_metadata.drain(..) { yield metadata; }
                                }
                                emitted_replay_sensitive |= retry::is_replay_sensitive_event(&ev);
                                if matches!(ev, StreamEvent::Done { .. } | StreamEvent::Error(_)) {
                                    saw_done = true;
                                }
                                yield ev;
                            }
                            if saw_done { return; }
                        }
                    }
                }
            }
        };

        Ok(s.boxed())
    }
}

/// 根据请求体与自定义头构造 `anthropic-beta` 头（启用 thinking 时注入 `interleaved-thinking-2025-05-14`）。
fn resolve_anthropic_beta_header(
    body: &Value,
    extra_headers: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    let thinking_active = body
        .get("thinking")
        .and_then(|t| t.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|ty| ty == "enabled" || ty == "adaptive");
    let user_beta = extra_headers.and_then(|h| {
        h.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("anthropic-beta"))
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    });
    match (thinking_active, user_beta) {
        (true, Some(u)) => {
            if u.contains(INTERLEAVED_THINKING_BETA) {
                Some(u)
            } else {
                Some(format!("{u},{INTERLEAVED_THINKING_BETA}"))
            }
        }
        (true, None) => Some(INTERLEAVED_THINKING_BETA.to_string()),
        (false, Some(u)) => Some(u),
        (false, None) => None,
    }
}

fn apply_anthropic_auth_headers(
    mut req: reqwest::RequestBuilder,
    api_key: &str,
    auth_mode: Option<&str>,
) -> reqwest::RequestBuilder {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return req;
    }
    let mode = auth_mode
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("x-api-key")
        .to_ascii_lowercase();
    match mode.as_str() {
        "bearer" => {
            req = req.bearer_auth(trimmed);
        }
        "both" => {
            req = req.header("x-api-key", trimmed).bearer_auth(trimmed);
        }
        "none" => {}
        _ => {
            req = req.header("x-api-key", trimmed);
        }
    }
    req
}

/// Open one `/v1/messages` stream, retrying the OPEN (transient status /
/// transport) per `policy`.
#[allow(clippy::too_many_arguments)]
async fn open_stream(
    client: &SwappableClient,
    url: &str,
    body: &Value,
    api_key: &str,
    anthropic_version: &str,
    auth_mode: Option<&str>,
    extra_headers: Option<&BTreeMap<String, String>>,
    session_id: &str,
    policy: &RetryPolicy,
    rate_limit_retry_owner: jeikcode_kernel::provider::RateLimitRetryOwner,
    open_timeout: Duration,
) -> Result<reqwest::Response, ProviderError> {
    let mut attempt = 1u32;
    let mut tls12_probe = false;
    loop {
        let http = client.get();
        let mut req = http
            .post(url)
            .header("anthropic-version", anthropic_version)
            .json(body);
        req = apply_anthropic_auth_headers(req, api_key, auth_mode);
        if let Some(beta) = resolve_anthropic_beta_header(body, extra_headers) {
            req = req.header("anthropic-beta", beta);
        }
        if let Some(headers) = extra_headers {
            for (k, v) in headers {
                let key = k.trim();
                if !key.is_empty() && !key.eq_ignore_ascii_case("anthropic-beta") {
                    req = req.header(key, v.as_str());
                }
            }
        }
        req = super::apply_session_affinity(req, session_id);
        let was_capped = tls12_probe || jeikcode_config::tls::should_cap_url(url);
        let send = match retry::send_with_ttfb(req, open_timeout).await {
            retry::OpenSend::Timeout => {
                if attempt < policy.max_attempts {
                    let wait = retry::compute_backoff(attempt, policy);
                    super::record_provider_open_retry(
                        Some(session_id),
                        "anthropic",
                        "timeout",
                        None,
                        attempt,
                        wait.as_millis() as u64,
                        "ttfb open timeout; retrying",
                    );
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    continue;
                }
                return Err(retry::ttfb_timeout_error(open_timeout));
            }
            retry::OpenSend::Transport(e) => Err(e),
            retry::OpenSend::Response(resp) => Ok(resp),
        };
        match send {
            Ok(resp) => {
                if tls12_probe {
                    jeikcode_config::tls::latch_managed_tls12();
                    tls12_probe = false;
                }
                let code = resp.status().as_u16();
                if !resp.status().is_success() {
                    if retry::should_retry_open_status(code, rate_limit_retry_owner)
                        && attempt < policy.max_attempts
                    {
                        let wait = retry::parse_retry_after(resp.headers())
                            .unwrap_or_else(|| retry::compute_backoff(attempt, policy));
                        super::record_provider_open_retry(
                            Some(session_id),
                            "anthropic",
                            "retry",
                            Some(code),
                            attempt,
                            wait.as_millis() as u64,
                            &format!("HTTP {code} open retry"),
                        );
                        tokio::time::sleep(wait).await;
                        attempt += 1;
                        continue;
                    }
                    let retry_after_secs =
                        retry::parse_retry_after(resp.headers()).map(|d| d.as_secs());
                    let text = resp.text().await.unwrap_or_default();
                    let detail = super::extract_http_error_detail(&text);
                    let provider_code = super::extract_provider_error_code(&text);
                    return Err(ProviderError {
                        retryable: retry::is_retryable_status(code),
                        resumable: false,
                        message: super::friendly_http_error(code, &detail),
                        http_status: Some(code),
                        code: provider_code,
                        retry_after_secs,
                    });
                }
                return Ok(resp);
            }
            Err(e) => {
                if super::handle_open_transport_retry(
                    client,
                    url,
                    &e,
                    attempt,
                    policy,
                    was_capped,
                    &mut tls12_probe,
                )
                .await?
                {
                    attempt += 1;
                    continue;
                }
                return Err(open_error(e));
            }
        }
    }
}

/// Resolve the Anthropic Messages endpoint from a configured `base_url`.
///
/// - no version segment → `{base}/v1/messages`
/// - custom `/vN…` suffix (`/v1`, `/v2`, `/v1beta`, …) → `{base}/messages`
/// - already ends with `/messages` → used as-is
fn messages_endpoint_url(base_url: &str) -> String {
    let (path_raw, query_opt) = match base_url.trim().split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (base_url.trim(), None),
    };
    let base = path_raw.trim_end_matches('/');
    let full = if base.to_ascii_lowercase().ends_with("/messages") {
        base.to_string()
    } else if jeikcode_config::config::provider_preset::ends_with_api_version(base) {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    };
    match query_opt {
        Some(q) if !q.is_empty() => format!("{full}?{q}"),
        _ => full,
    }
}

// ---------------------------------------------------------------------------
// Request building (pure, deterministic)
// ---------------------------------------------------------------------------

/// Build the full Messages API request body. Deterministic: keys come from a
/// BTreeMap-backed `Map` (sorted on serialize), values are ordered literals.
#[cfg_attr(not(test), allow(dead_code))]
fn build_request_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &AnthropicConfig,
    policy: ReasoningPolicy,
) -> Value {
    build_request_body_full(model, messages, tools, options, cfg, policy, true, false)
}

fn build_request_body_full(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &AnthropicConfig,
    policy: ReasoningPolicy,
    allow_same_host_raw: bool,
    omit_thinking_disabled: bool,
) -> Value {
    let mut body = Map::new();
    let target_scope = anthropic_provider_scope(cfg);
    body.insert("model".into(), json!(model));
    // `max_tokens` is REQUIRED. Per-call override wins; else the cfg default.
    let max_tokens = options.max_tokens.unwrap_or(cfg.max_tokens);
    body.insert("max_tokens".into(), json!(max_tokens));
    body.insert("stream".into(), json!(true));

    let echo_thinking = policy == ReasoningPolicy::Include;
    let (system_blocks, mut msgs) = format_messages_for_scope_with_host(
        messages,
        echo_thinking,
        &target_scope,
        Some(&cfg.base_url),
        allow_same_host_raw,
        cfg.supports_vision,
    );

    // 动态 4-breakpoint 缓存预算分配器（Tools -> System[最多2个] -> 末尾消息），确保总计永不超 4。
    // 冷态同步摘要显式开启 `disable_cache_write` 时跳过所有 `cache_control` 注入，避免 1.25x 冷写费。
    let mut remaining_breakpoints = if options.disable_cache_write {
        0usize
    } else {
        4usize
    };

    let mut tools_payload: Option<Vec<Value>> = None;
    if !tools.is_empty() {
        let explicit_family =
            super::tool_schema::SchemaFamily::from_config(cfg.tool_schema_sanitizer.as_deref());
        let schema_family = super::tool_schema::family_for(&cfg.model, explicit_family);
        let mut t: Vec<Value> = tools
            .iter()
            .map(|td| {
                json!({
                    "name": td.name,
                    "description": td.description,
                    "input_schema": super::tool_schema::project(
                        super::sanitize_schema_for_wire(&td.parameters),
                        schema_family,
                    ),
                })
            })
            .collect();
        if remaining_breakpoints > 0 {
            if let Some(last) = t.last_mut() {
                last["cache_control"] = json!({ "type": "ephemeral" });
                remaining_breakpoints -= 1;
            }
        }
        tools_payload = Some(t);
    }

    if !system_blocks.is_empty() {
        let sys_cap = 2usize.min(remaining_breakpoints);
        let mut sys_used = 0usize;
        let mut sys_values: Vec<Value> = Vec::with_capacity(system_blocks.len());
        for text in system_blocks {
            let mut block = json!({
                "type": "text",
                "text": text,
            });
            if sys_used < sys_cap {
                block["cache_control"] = json!({ "type": "ephemeral" });
                sys_used += 1;
            }
            sys_values.push(block);
        }
        remaining_breakpoints = remaining_breakpoints.saturating_sub(sys_used);
        body.insert("system".into(), json!(sys_values));
    }

    if remaining_breakpoints > 0 {
        apply_message_cache_breakpoint(&mut msgs);
    }
    body.insert("messages".into(), json!(msgs));

    if cfg.send_sampling_params {
        if let Some(t) = options.temperature {
            body.insert("temperature".into(), json!(t));
        }
    }
    let forces_tool_use = !tools.is_empty()
        && matches!(
            &options.tool_choice,
            ToolChoice::Required | ToolChoice::Specific(_)
        );
    if !tools.is_empty() {
        match &options.tool_choice {
            ToolChoice::Auto => {}
            ToolChoice::Required => {
                body.insert("tool_choice".into(), json!({ "type": "any" }));
            }
            ToolChoice::Specific(name) => {
                body.insert(
                    "tool_choice".into(),
                    json!({ "type": "tool", "name": name }),
                );
            }
            ToolChoice::None => {
                body.insert("tool_choice".into(), json!({ "type": "none" }));
            }
        }
    }
    let is_thinking_disabled = super::thinking::is_effort_off(options.reasoning_effort.as_ref())
        || cfg.thinking_type.as_deref() == Some("disabled")
        || cfg.thinking_enabled == Some(false);

    let thinking_enabled = (cfg.thinking || policy == ReasoningPolicy::Include) && !forces_tool_use;

    let is_explicit_claude_47_plus = super::thinking::parse_claude_version(model)
        .is_some_and(|(major, minor)| major >= 5 || (major == 4 && minor >= 7));
    // Explicit thinking_budget switches non-Claude-4.7+ models to budget_tokens
    // and suppresses output_config.effort so both surfaces never ride together.
    let use_explicit_budget = cfg.thinking_budget.is_some()
        && !is_explicit_claude_47_plus
        && cfg.thinking_type.as_deref() != Some("adaptive");

    let adaptive = !use_explicit_budget
        && (matches!(
            super::thinking::anthropic_family(model),
            super::thinking::ThinkingFamily::AnthropicAdaptive
        ) || cfg.thinking_type.as_deref() == Some("adaptive"));

    if is_thinking_disabled {
        if !omit_thinking_disabled {
            body.insert("thinking".into(), json!({ "type": "disabled" }));
        }
    } else if thinking_enabled {
        if adaptive {
            body.insert("thinking".into(), json!({ "type": "adaptive" }));
        } else if let Some(plan) = super::thinking::resolve_budget(
            super::thinking::ThinkingFamily::AnthropicLegacy,
            cfg.thinking_budget,
            options.reasoning_effort.as_ref(),
            max_tokens,
        ) {
            body.insert(
                "thinking".into(),
                json!({
                    "type": "enabled",
                    "budget_tokens": plan.tokens,
                }),
            );
        }
    }
    if !is_thinking_disabled && adaptive {
        if let Some(effort) = super::openai_compat::resolve_wire_effort(model, options) {
            if !effort.eq_ignore_ascii_case("off") && !effort.eq_ignore_ascii_case("none") {
                body.insert("output_config".into(), json!({ "effort": effort }));
            }
        }
    }
    if let Some(t) = tools_payload {
        body.insert("tools".into(), json!(t));
    }
    let mut val = Value::Object(body);
    super::merge_extra_body(&mut val, cfg.extra_body.as_ref());
    val
}

/// Mark the last user/assistant content block as a cache breakpoint so the next
/// request can reuse everything up to and including this message.
fn apply_message_cache_breakpoint(messages: &mut [Value]) {
    let Some(last) = messages.last_mut() else {
        return;
    };
    match last.get_mut("content") {
        Some(Value::String(text)) => {
            if text.is_empty() {
                return;
            }
            let text = text.clone();
            last["content"] = json!([{
                "type": "text",
                "text": text,
                "cache_control": { "type": "ephemeral" },
            }]);
        }
        Some(Value::Array(blocks)) => {
            if let Some(block) = blocks.last_mut() {
                if block.is_object() {
                    block["cache_control"] = json!({ "type": "ephemeral" });
                }
            }
        }
        _ => {}
    }
}

fn is_pure_signature_anchor(block: &jeikcode_kernel::message::ReasoningBlock) -> bool {
    block
        .raw_item
        .as_ref()
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|k| matches!(k, "text_signature" | "tool_signature" | "media_signature"))
}

/// Split kernel messages into the Anthropic top-level `system` text blocks (leading
/// System messages only; mid-conversation System lowers into `<system-update>` user blocks
/// in chronological order) and the wire `messages[]`.
fn format_messages_for_scope(
    messages: &[Message],
    echo_thinking: bool,
    target_scope: &str,
) -> (Vec<String>, Vec<Value>) {
    format_messages_for_scope_with_host(messages, echo_thinking, target_scope, None, true, true)
}

fn format_messages_for_scope_with_host(
    messages: &[Message],
    echo_thinking: bool,
    target_scope: &str,
    target_base_url: Option<&str>,
    allow_same_host_raw: bool,
    supports_vision: bool,
) -> (Vec<String>, Vec<Value>) {
    // 清洗全部 tool_use.id / tool_result.tool_use_id 至 `^[a-zA-Z0-9_-]+$` 并保持配对一致。
    let id_map = super::scrub_tool_call_id_map(messages, super::ToolIdScrubMode::Anthropic);

    let mut system_blocks: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    let mut seen_non_system = false;
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        match m.role {
            Role::System => {
                let trimmed = m.text.trim();
                if !trimmed.is_empty() {
                    if !seen_non_system {
                        system_blocks.push(trimmed.to_string());
                    } else {
                        // 对话中途出现的 System 保序下沉为 `<system-update>` user 消息，
                        // 不破坏前序 system Prompt Cache。
                        out.push(json!({
                            "role": "user",
                            "content": super::wrap_system_update(trimmed),
                        }));
                    }
                }
                i += 1;
                continue;
            }
            Role::User => {
                seen_non_system = true;
                if let Some(user_msg) = format_user_message(m, supports_vision) {
                    out.push(user_msg);
                }
                i += 1;
                continue;
            }
            Role::Assistant => {
                if let Some(msg) = format_assistant_message(
                    m,
                    echo_thinking,
                    target_scope,
                    target_base_url,
                    allow_same_host_raw,
                    &id_map,
                ) {
                    seen_non_system = true;
                    out.push(msg);
                }
                i += 1;
                continue;
            }
            Role::Tool => {
                seen_non_system = true;
                let mut blocks: Vec<Value> = Vec::new();
                while i < messages.len() && messages[i].role == Role::Tool {
                    let tr = &messages[i];
                    if let Some(raw_id) = tr.tool_call_id.as_deref().filter(|s| !s.is_empty()) {
                        let mapped_id = id_map.get(raw_id).map(String::as_str).unwrap_or(raw_id);
                        let model_content = super::normalize_tool_result_text_for_wire(&tr.text);
                        let mut block = Map::new();
                        block.insert("type".into(), json!("tool_result"));
                        block.insert("tool_use_id".into(), json!(mapped_id));
                        block.insert("content".into(), json!(model_content));
                        // 仅在出错时输出 `is_error: true`，成功时省略冗余字段（对齐 OpenCode）。
                        if tr.is_error {
                            block.insert("is_error".into(), json!(true));
                        }
                        blocks.push(Value::Object(block));
                    }
                    i += 1;
                }
                if !blocks.is_empty() {
                    out.push(json!({ "role": "user", "content": blocks }));
                }
                continue;
            }
        }
    }
    let out = merge_consecutive_user(out);
    (system_blocks, out)
}

/// Merge consecutive `role:"user"` wire entries into ONE. Text-only neighbors join into a
/// STRING (prefix-cache parity with the no-block path); any block/array content promotes the
/// merged entry to a single blocks array.
fn merge_consecutive_user(messages: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for m in messages {
        let is_user = m.get("role").and_then(Value::as_str) == Some("user");
        let prev_user = out
            .last()
            .and_then(|p| p.get("role").and_then(Value::as_str))
            == Some("user");
        if is_user && prev_user {
            let last = out.last_mut().unwrap();
            let merged = merge_user_content(
                last.get("content").cloned().unwrap_or(Value::Null),
                m.get("content").cloned().unwrap_or(Value::Null),
            );
            last["content"] = merged;
        } else {
            out.push(m);
        }
    }
    out
}

/// Combine two user `content` values into ONE array of blocks.
fn merge_user_content(a: Value, b: Value) -> Value {
    let mut blocks = content_to_blocks(a);
    blocks.extend(content_to_blocks(b));
    Value::Array(blocks)
}

fn content_to_blocks(content: Value) -> Vec<Value> {
    match content {
        Value::Array(arr) => arr,
        Value::String(s) if !s.trim().is_empty() => vec![json!({ "type": "text", "text": s })],
        _ => vec![],
    }
}

/// A `user` message. 严禁发出 `"content": ""` 空用户消息（Anthropic 必报 400）；
/// 纯空白且无图片时返回 `None` 跳过；模型不支持视觉时剥离 `image` 块仅保留文本。
fn format_user_message(m: &Message, supports_vision: bool) -> Option<Value> {
    let text = crate::reminder::unwrap_strong_reminders(&m.text);
    let has_text = !text.trim().is_empty();
    if m.images.is_empty() || !supports_vision {
        if has_text {
            return Some(json!({ "role": "user", "content": text }));
        }
        return (!m.images.is_empty()).then(|| {
            json!({
                "role": "user",
                "content": "[Image omitted: active model lacks vision support.]"
            })
        });
    }
    let mut parts: Vec<Value> = Vec::with_capacity(m.images.len() + 1);
    if has_text {
        parts.push(json!({ "type": "text", "text": text }));
    }
    for img in &m.images {
        if img.data.is_empty() {
            continue;
        }
        let media_type = match img.media_type.as_str() {
            "image/jpeg" | "image/png" | "image/gif" | "image/webp" => img.media_type.as_str(),
            "image/jpg" => "image/jpeg",
            _ => {
                if img.media_type.is_empty() || img.media_type.starts_with("image/") {
                    "image/png"
                } else {
                    "application/octet-stream"
                }
            }
        };
        parts.push(json!({
            "type": "image",
            "source": { "type": "base64", "media_type": media_type, "data": img.data },
        }));
    }
    if parts.is_empty() {
        has_text.then(|| json!({ "role": "user", "content": text }))
    } else {
        Some(json!({ "role": "user", "content": parts }))
    }
}

/// An `assistant` message. Plain text (no tool calls, no echoed thinking) → `content`
/// STRING. Otherwise an ARRAY in Anthropic's required order: thinking blocks
/// (only when `echo_thinking`), then the text block, then `tool_use` blocks.
/// 彻底移除 `is_official_anthropic` 静态豁免与盲插 `REASONING_PLACEHOLDER`：
/// 同源按 `raw_item["type"]` 原样还包，跨源按可读文本乐观转译，由内核 400 自愈兜底。
fn format_assistant_message(
    m: &Message,
    echo_thinking: bool,
    target_scope: &str,
    target_base_url: Option<&str>,
    allow_same_host_raw: bool,
    id_map: &HashMap<String, String>,
) -> Option<Value> {
    let has_text = !m.text.trim().is_empty();
    if !has_text && m.tool_calls.is_empty() {
        return None;
    }
    let mut parts: Vec<Value> = Vec::new();
    let mut has_thinking_blocks = false;

    if echo_thinking {
        for b in &m.reasoning_blocks {
            let is_exact_anthropic = b.provider.as_deref() == Some(target_scope)
                || b.provider.as_deref() == Some(LEGACY_ANTHROPIC_PROVIDER);
            let is_same_host_anthropic = allow_same_host_raw
                && super::is_same_host_same_protocol(
                    b.provider.as_deref(),
                    target_scope,
                    target_base_url,
                );
            if is_exact_anthropic || is_same_host_anthropic {
                if let Some(Value::Object(raw_map)) = &b.raw_item {
                    let ty = raw_map.get("type").and_then(Value::as_str).unwrap_or("");
                    if !ty.is_empty() && ty != "text" && ty != "tool_use" {
                        let mut clean = raw_map.clone();
                        clean.remove("status");
                        parts.push(Value::Object(clean));
                        if ty == "thinking" || ty == "redacted_thinking" {
                            has_thinking_blocks = true;
                        }
                        continue;
                    }
                }
                // 向后兼容旧版无 raw_item 的 Anthropic 快照。
                let opaque = b.opaque.as_deref().unwrap_or_default();
                if b.text.is_empty() && !opaque.is_empty() {
                    parts.push(json!({ "type": "redacted_thinking", "data": opaque }));
                    has_thinking_blocks = true;
                } else if !b.text.is_empty() || !opaque.is_empty() {
                    parts.push(
                        json!({ "type": "thinking", "thinking": b.text, "signature": opaque }),
                    );
                    has_thinking_blocks = true;
                }
            } else {
                // 跨源块：跳过纯签名锚点（例如 Gemini text/tool/media 签名）与空正文块，
                // 对真实可读思考优先携带原块签名做乐观转译（无原签名时 fallback 为 ""）；
                // 若严格端验签报 400/422，由内核自愈整块剥离思考内容与签名并重试。
                if is_pure_signature_anchor(b) || b.text.trim().is_empty() {
                    continue;
                }
                let sig = b.opaque.as_deref().unwrap_or("");
                parts.push(json!({
                    "type": "thinking",
                    "thinking": b.text,
                    "signature": sig,
                }));
                has_thinking_blocks = true;
            }
        }
        // 若无 `reasoning_blocks` 但存在真实可读扁平 `m.reasoning`，乐观转译（绝不盲插占位符）。
        if !has_thinking_blocks && m.reasoning_blocks.is_empty() {
            if let Some(text) = m.reasoning.as_deref().filter(|s| !s.trim().is_empty()) {
                parts.push(json!({
                    "type": "thinking",
                    "thinking": text,
                    "signature": "",
                }));
                has_thinking_blocks = true;
            }
        }
    }

    if m.tool_calls.is_empty() && !has_thinking_blocks {
        if !has_text {
            return None;
        }
        return Some(json!({ "role": "assistant", "content": m.text }));
    }

    if has_text {
        parts.push(json!({ "type": "text", "text": m.text }));
    }
    for tc in &m.tool_calls {
        let input: Value = serde_json::from_str(tc.arguments.trim())
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let mapped_id = id_map.get(&tc.id).map(String::as_str).unwrap_or(&tc.id);
        parts.push(json!({
            "type": "tool_use",
            "id": mapped_id,
            "name": tc.name,
            "input": input,
        }));
    }
    if parts.is_empty() {
        return None;
    }
    Some(json!({ "role": "assistant", "content": parts }))
}

fn effort_str(e: &ReasoningEffort) -> &str {
    e.as_str()
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

fn open_error(e: reqwest::Error) -> ProviderError {
    ProviderError {
        retryable: retry::is_retryable_reqwest_error(&e),
        message: format!("open failed: {}", retry::err_chain(&e)),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// SSE decoding (unit-testable, no network)
// ---------------------------------------------------------------------------

/// In-flight state for one content block (by index).
#[derive(Default)]
struct BlockState {
    kind: String,
    // tool_use:
    id: String,
    name: String,
    input_json: String,
    /// `content_block_start` 中已预填充非空 `input` 时置 true；若后续来了 delta 则切换为流式拼接。
    has_prefilled_input: bool,
    /// 是否已在首条 `ToolCallDelta` 上附带过 `id`/`name`。
    announced_tool_meta: bool,
    // thinking / redacted_thinking:
    thinking_text: String,
    signature: String,
    redacted_data: String,
    extra_fields: Map<String, Value>,
}

fn is_non_passthrough_anthropic_block_key(key: &str) -> bool {
    matches!(
        key,
        "type"
            | "index"
            | "status"
            | "text"
            | "thinking"
            | "signature"
            | "thought_signature"
            | "thoughtSignature"
            | "data"
            | "id"
            | "name"
            | "input"
            | "partial_json"
    )
}

fn merge_anthropic_extra_fields(dst: &mut Map<String, Value>, src: &Map<String, Value>) {
    for (k, v) in src {
        if is_non_passthrough_anthropic_block_key(k)
            || v.is_null()
            || matches!(v, Value::String(s) if s.is_empty())
        {
            continue;
        }
        match (dst.get_mut(k), v) {
            (Some(Value::String(existing)), Value::String(piece)) => {
                existing.push_str(piece);
            }
            (Some(Value::Array(existing)), Value::Array(items)) => {
                existing.extend(items.iter().cloned());
            }
            (Some(Value::Object(existing)), Value::Object(map)) => {
                for (mk, mv) in map {
                    existing.insert(mk.clone(), mv.clone());
                }
            }
            (_, val) => {
                dst.insert(k.clone(), val.clone());
            }
        }
    }
}

/// Stateful Anthropic SSE decoder. Feed raw byte chunks; get whole kernel
/// `StreamEvent`s.
struct AnthropicSseDecoder {
    provider_scope: String,
    buf: Vec<u8>,
    blocks: Vec<BlockState>,
    input_tokens: u32,
    cache_read: u32,
    cache_creation: u32,
    output_tokens: u32,
    truncated: bool,
    done: bool,
    response_id_seen: bool,
}

impl AnthropicSseDecoder {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_scope("anthropic:default::test".to_string())
    }

    fn with_scope(provider_scope: String) -> Self {
        Self {
            provider_scope,
            buf: Vec::new(),
            blocks: Vec::new(),
            input_tokens: 0,
            cache_read: 0,
            cache_creation: 0,
            output_tokens: 0,
            truncated: false,
            done: false,
            response_id_seen: false,
        }
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<StreamEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&raw);
            let text = text.trim_end_matches('\n').trim_end_matches('\r');
            self.process_line(text, &mut out);
            if self.done {
                break;
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.done {
            return out;
        }
        if self.input_tokens > 0 || self.output_tokens > 0 || self.cached_total() > 0 {
            out.push(StreamEvent::Usage(self.usage()));
        }
        out.push(StreamEvent::Done {
            truncated: self.truncated,
        });
        self.done = true;
        out
    }

    fn cached_total(&self) -> u32 {
        self.cache_read
    }

    fn usage(&self) -> TokenUsage {
        TokenUsage {
            prompt: self.input_tokens + self.cache_read + self.cache_creation,
            completion: self.output_tokens,
            cached: self.cache_read,
        }
    }

    fn block_mut(&mut self, index: usize) -> &mut BlockState {
        while self.blocks.len() <= index {
            self.blocks.push(BlockState::default());
        }
        &mut self.blocks[index]
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<StreamEvent>) {
        let Some(data) = line.strip_prefix("data:") else {
            return;
        };
        if super::is_sse_keepalive_or_null(data) {
            return;
        }
        let v: Value = match serde_json::from_str(data.trim()) {
            Ok(v) => v,
            Err(_) => return,
        };
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        // 兼容未带 `"type"` 但包含 `"error"` 对象的代理报错帧，绝不静默丢弃。
        if ty.is_empty() && v.get("error").is_some() {
            let detail = super::extract_http_error_detail(&v.to_string());
            let code = super::extract_provider_error_code_from_value(&v);
            let message = format!(
                "provider error: {}",
                if detail.is_empty() {
                    "unknown error"
                } else {
                    &detail
                }
            );
            out.push(StreamEvent::Error(super::build_stream_json_error(
                &v, message, code,
            )));
            self.done = true;
            return;
        }
        match ty {
            "message_start" => {
                let msg = v.get("message");
                if !self.response_id_seen {
                    if let Some(id) = msg
                        .and_then(|m| m.get("id"))
                        .and_then(|i| i.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        self.response_id_seen = true;
                        out.push(StreamEvent::ResponseId(id.to_string()));
                    }
                }
                if let Some(u) = msg.and_then(|m| m.get("usage")) {
                    self.input_tokens = u32_at(u, "input_tokens");
                    self.cache_read = u32_at(u, "cache_read_input_tokens");
                    self.cache_creation = u32_at(u, "cache_creation_input_tokens");
                }
            }
            "content_block_start" => {
                let index = usize_at(&v, "index");
                let cb = v.get("content_block");
                let kind = cb
                    .and_then(|c| c.get("type"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string();
                let id = cb
                    .and_then(|c| c.get("id"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = cb
                    .and_then(|c| c.get("name"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let data = cb
                    .and_then(|c| c.get("data"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let sig = cb
                    .and_then(|c| {
                        c.get("signature")
                            .or_else(|| c.get("thought_signature"))
                            .or_else(|| c.get("thoughtSignature"))
                    })
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                // P0 修复：提取 `content_block_start` 中网关预填充的 text / thinking / input。
                let initial_text = cb
                    .and_then(|c| c.get("text"))
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let initial_thinking = cb
                    .and_then(|c| c.get("thinking"))
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let initial_input = cb.and_then(|c| c.get("input")).and_then(|inp| match inp {
                    Value::Object(map) if !map.is_empty() => serde_json::to_string(inp).ok(),
                    Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                    _ => None,
                });

                let b = self.block_mut(index);
                b.kind = kind.clone();
                b.id = id;
                b.name = name;
                b.redacted_data = data;
                if let Some(obj) = cb.and_then(Value::as_object) {
                    merge_anthropic_extra_fields(&mut b.extra_fields, obj);
                }
                if !sig.is_empty() {
                    b.signature = sig;
                }
                if let Some(t) = initial_text {
                    if kind == "text" {
                        out.push(StreamEvent::TextDelta(t));
                    }
                }
                if let Some(t) = initial_thinking {
                    if kind == "thinking" {
                        b.thinking_text.push_str(&t);
                        out.push(StreamEvent::Reasoning(t));
                    }
                }
                if let Some(inp_str) = initial_input {
                    if kind == "tool_use" {
                        b.input_json = inp_str;
                        b.has_prefilled_input = true;
                    }
                }
            }
            "content_block_delta" => {
                let index = usize_at(&v, "index");
                let delta = v.get("delta");
                let dtype = delta
                    .and_then(|d| d.get("type"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                match dtype {
                    "text_delta" => {
                        if let Some(t) = delta.and_then(|d| d.get("text")).and_then(|s| s.as_str())
                        {
                            if !t.is_empty() {
                                out.push(StreamEvent::TextDelta(t.to_string()));
                            }
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta
                            .and_then(|d| d.get("thinking"))
                            .and_then(|s| s.as_str())
                        {
                            if !t.is_empty() {
                                self.block_mut(index).thinking_text.push_str(t);
                                out.push(StreamEvent::Reasoning(t.to_string()));
                            }
                        }
                    }
                    "signature_delta" => {
                        if let Some(s) = delta
                            .and_then(|d| {
                                d.get("signature")
                                    .or_else(|| d.get("thought_signature"))
                                    .or_else(|| d.get("thoughtSignature"))
                            })
                            .and_then(|s| s.as_str())
                        {
                            self.block_mut(index).signature.push_str(s);
                        }
                    }
                    "input_json_delta" => {
                        let frag = delta
                            .and_then(|d| d.get("partial_json"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        let b = self.block_mut(index);
                        if !frag.is_empty() {
                            if b.has_prefilled_input {
                                // 若服务端先在 start 发了初始对象后又补流式 delta，切回以流式为准防双拼接。
                                b.input_json.clear();
                                b.has_prefilled_input = false;
                            }
                            b.input_json.push_str(&frag);
                        }
                        let (delta_id, delta_name) =
                            if !b.announced_tool_meta && (!b.id.is_empty() || !b.name.is_empty()) {
                                b.announced_tool_meta = true;
                                (
                                    (!b.id.is_empty()).then(|| b.id.clone()),
                                    (!b.name.is_empty()).then(|| b.name.clone()),
                                )
                            } else {
                                (None, None)
                            };
                        out.push(StreamEvent::ToolCallDelta {
                            index: index as u32,
                            id: delta_id,
                            name: delta_name,
                            arguments: frag,
                        });
                    }
                    _ => {}
                }
                if dtype != "signature_delta" {
                    if let Some(s) = delta
                        .and_then(|d| {
                            d.get("signature")
                                .or_else(|| d.get("thought_signature"))
                                .or_else(|| d.get("thoughtSignature"))
                        })
                        .and_then(|s| s.as_str())
                    {
                        if !s.is_empty() {
                            let b = self.block_mut(index);
                            if b.signature.is_empty() {
                                b.signature.push_str(s);
                            } else if b.signature != s && !b.signature.contains(s) {
                                b.signature.push_str(s);
                            }
                        }
                    }
                }
                if let Some(obj) = delta.and_then(Value::as_object) {
                    merge_anthropic_extra_fields(&mut self.block_mut(index).extra_fields, obj);
                }
            }
            "content_block_stop" => {
                let index = usize_at(&v, "index");
                if index >= self.blocks.len() {
                    return;
                }
                if let Some(s) = v
                    .get("signature")
                    .or_else(|| v.get("thought_signature"))
                    .or_else(|| v.get("thoughtSignature"))
                    .or_else(|| {
                        v.get("content_block").and_then(|c| {
                            c.get("signature")
                                .or_else(|| c.get("thought_signature"))
                                .or_else(|| c.get("thoughtSignature"))
                        })
                    })
                    .and_then(|s| s.as_str())
                {
                    if !s.is_empty() && self.blocks[index].signature.is_empty() {
                        self.blocks[index].signature = s.to_string();
                    }
                }
                if let Some(obj) = v.get("content_block").and_then(Value::as_object) {
                    merge_anthropic_extra_fields(&mut self.blocks[index].extra_fields, obj);
                }
                let b = std::mem::take(&mut self.blocks[index]);
                match b.kind.as_str() {
                    "tool_use" => {
                        let args = if b.input_json.trim().is_empty() {
                            "{}".to_string()
                        } else {
                            b.input_json
                        };
                        out.push(StreamEvent::ToolCall(ToolCall {
                            id: b.id,
                            name: b.name,
                            arguments: args,
                        }));
                    }
                    "thinking" => {
                        let mut raw_map = b.extra_fields;
                        raw_map.remove("status");
                        raw_map.insert("type".into(), json!("thinking"));
                        raw_map.insert("thinking".into(), json!(b.thinking_text));
                        raw_map.insert("signature".into(), json!(b.signature));
                        out.push(StreamEvent::ReasoningItem {
                            text: (!b.thinking_text.is_empty()).then_some(b.thinking_text),
                            opaque: (!b.signature.is_empty()).then_some(b.signature),
                            provider: self.provider_scope.clone(),
                            id: None,
                            raw_item: Some(Value::Object(raw_map)),
                        });
                    }
                    "redacted_thinking" => {
                        let mut raw_map = b.extra_fields;
                        raw_map.remove("status");
                        raw_map.insert("type".into(), json!("redacted_thinking"));
                        raw_map.insert("data".into(), json!(b.redacted_data));
                        out.push(StreamEvent::ReasoningItem {
                            text: None,
                            opaque: (!b.redacted_data.is_empty()).then_some(b.redacted_data),
                            provider: self.provider_scope.clone(),
                            id: None,
                            raw_item: Some(Value::Object(raw_map)),
                        });
                    }
                    "text" | "" => {}
                    other => {
                        let mut raw_map = b.extra_fields;
                        raw_map.remove("status");
                        raw_map.insert("type".into(), json!(other));
                        out.push(StreamEvent::ReasoningItem {
                            text: None,
                            opaque: None,
                            provider: self.provider_scope.clone(),
                            id: (!b.id.is_empty()).then_some(b.id),
                            raw_item: Some(Value::Object(raw_map)),
                        });
                    }
                }
            }
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    let o = u32_at(u, "output_tokens");
                    if o > 0 {
                        self.output_tokens = o;
                    }
                    let inp = u32_at(u, "input_tokens");
                    if inp > 0 {
                        self.input_tokens = inp;
                    }
                    let cr = u32_at(u, "cache_read_input_tokens");
                    if cr > 0 {
                        self.cache_read = cr;
                    }
                    let cc = u32_at(u, "cache_creation_input_tokens");
                    if cc > 0 {
                        self.cache_creation = cc;
                    }
                }
                if let Some(sr) = v
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(|s| s.as_str())
                {
                    match sr {
                        "max_tokens" | "model_context_window_exceeded" => {
                            self.truncated = true;
                        }
                        "refusal" => {
                            out.push(StreamEvent::Error(ProviderError {
                                retryable: false,
                                resumable: false,
                                message: "anthropic refusal: response refused by safety policy"
                                    .to_string(),
                                http_status: None,
                                code: Some("refusal".to_string()),
                                retry_after_secs: None,
                            }));
                            self.done = true;
                        }
                        _ => {}
                    }
                }
            }
            "message_stop" => {
                out.push(StreamEvent::Usage(self.usage()));
                out.push(StreamEvent::Done {
                    truncated: self.truncated,
                });
                self.done = true;
            }
            "error" => {
                let detail = super::extract_http_error_detail(&v.to_string());
                let code = super::extract_provider_error_code_from_value(&v);
                let message = format!(
                    "provider error: {}",
                    if detail.is_empty() {
                        "unknown error"
                    } else {
                        &detail
                    }
                );
                out.push(StreamEvent::Error(super::build_stream_json_error(
                    &v, message, code,
                )));
                self.done = true;
            }
            _ => {}
        }
    }
}

fn u32_at(v: &Value, key: &str) -> u32 {
    v.get(key).and_then(|n| n.as_u64()).unwrap_or(0) as u32
}

fn usize_at(v: &Value, key: &str) -> usize {
    v.get(key).and_then(|n| n.as_u64()).unwrap_or(0) as usize
}

// ---------------------------------------------------------------------------
// Tests (deterministic, no network)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::{ImageContent, ReasoningBlock};

    fn format_messages(messages: &[Message], echo_thinking: bool) -> (Vec<String>, Vec<Value>) {
        super::format_messages_for_scope(
            messages,
            echo_thinking,
            "anthropic:default::claude-opus-4-8",
        )
    }

    fn build_request_body(
        model: &str,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
        cfg: &AnthropicConfig,
    ) -> Value {
        let policy = AnthropicProvider::resolve_policy(cfg);
        super::build_request_body(model, messages, tools, options, cfg, policy)
    }

    fn cfg() -> AnthropicConfig {
        AnthropicConfig::new("k", "https://api.anthropic.test", "claude-opus-4-8")
    }

    fn roles(out: &[Value]) -> Vec<String> {
        out.iter()
            .filter_map(|m| m.get("role").and_then(|r| r.as_str()).map(str::to_string))
            .collect()
    }
    fn has_consecutive_user(out: &[Value]) -> bool {
        roles(out)
            .windows(2)
            .any(|w| w[0] == "user" && w[1] == "user")
    }

    #[test]
    fn messages_endpoint_url_joins_default_or_custom_version() {
        assert_eq!(
            messages_endpoint_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("https://api.anthropic.com/"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046"),
            "http://127.0.0.1:8046/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046/v1"),
            "http://127.0.0.1:8046/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046/v1/"),
            "http://127.0.0.1:8046/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046/v2"),
            "http://127.0.0.1:8046/v2/messages"
        );
        assert_eq!(
            messages_endpoint_url("https://gateway.example/anthropic/v3"),
            "https://gateway.example/anthropic/v3/messages"
        );
        assert_eq!(
            messages_endpoint_url(" https://gateway.example/anthropic/v1beta "),
            "https://gateway.example/anthropic/v1beta/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046/custom/messages"),
            "http://127.0.0.1:8046/custom/messages"
        );
        assert_eq!(
            messages_endpoint_url("http://127.0.0.1:8046/api"),
            "http://127.0.0.1:8046/api/v1/messages"
        );
        assert_eq!(
            messages_endpoint_url("https://v2.example.com"),
            "https://v2.example.com/v1/messages"
        );
    }

    #[test]
    fn no_consecutive_user_after_tool_fold_then_reminder() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::tool::ToolCall;
        // tool result folds into a user message; the injected reminder is another user
        // message right after — Anthropic would 400 without merging them.
        let msgs = vec![
            Message::user("do X"),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                }],
            ),
            Message::tool_result("c1", "result text", false),
            Message::user("<system-reminder>\nstatus\n</system-reminder>"),
        ];
        let (_system, out) = format_messages(&msgs, false);
        assert!(
            !has_consecutive_user(&out),
            "no consecutive user on the wire: {:?}",
            roles(&out)
        );
        let wire = serde_json::to_string(&out).unwrap();
        assert!(
            wire.contains("system-reminder"),
            "reminder preserved (merged): {wire}"
        );
        assert!(
            wire.contains("result text"),
            "tool result preserved: {wire}"
        );
    }

    #[test]
    fn no_consecutive_user_post_compaction_summary_beside_user() {
        use jeikcode_kernel::message::Message;
        // After compaction: synthetic-summary (user) sits beside the real user turn.
        let mut summary = Message::user("summary of prior work");
        summary.synthetic = true;
        let msgs = vec![
            Message::user("prompt1"),
            summary,
            Message::user("follow up"),
        ];
        let (_system, out) = format_messages(&msgs, false);
        assert!(
            !has_consecutive_user(&out),
            "merged into one user: {:?}",
            roles(&out)
        );
        assert_eq!(out.len(), 1, "three consecutive users → one");
        assert_eq!(
            out[0]["content"],
            json!([
                {"type": "text", "text": "prompt1"},
                {"type": "text", "text": "summary of prior work"},
                {"type": "text", "text": "follow up"}
            ])
        );
    }

    #[test]
    fn reminder_above_query_merges_with_query_last() {
        let msgs = vec![
            Message::synthetic_user(
                "<system-reminder>\nCurrent date: 2026-08-22\n</system-reminder>",
            ),
            Message::user("the real question"),
        ];
        let (_system, out) = format_messages(&msgs, false);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0]["content"],
            json!([
                {"type": "text", "text": "<system-reminder>\nCurrent date: 2026-08-22\n</system-reminder>"},
                {"type": "text", "text": "the real question"}
            ]),
            "merged Anthropic user block must preserve discrete blocks"
        );
    }

    #[test]
    fn memory_and_instructions_stay_as_discrete_user_blocks_not_system() {
        let msgs = vec![
            Message::system("be terse"),
            Message::synthetic_user(
                "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nagents",
            ),
            Message::synthetic_user("=== MEMORY ===\n- prefers tabs"),
            Message::user("the real question"),
        ];
        let (system, out) = format_messages(&msgs, false);
        assert_eq!(
            system,
            vec!["be terse".to_string()],
            "only true system messages stay in system blocks"
        );
        assert_eq!(out.len(), 1, "consecutive users fold into one user turn");
        assert_eq!(out[0]["role"], "user");
        let content = out[0]["content"]
            .as_array()
            .expect("must be array of blocks");
        assert_eq!(
            content.len(),
            3,
            "preserves instructions, memory, and query as distinct blocks"
        );
        assert_eq!(
            content[0]["text"],
            "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nagents"
        );
        assert_eq!(content[1]["text"], "=== MEMORY ===\n- prefers tabs");
        assert_eq!(content[2]["text"], "the real question");
    }

    fn line(event: &str, v: Value) -> String {
        format!("event: {event}\ndata: {v}\n\n")
    }

    // ---- request building ----

    #[test]
    fn system_is_lifted_to_top_level_and_roles_map_to_content() {
        let msgs = vec![
            Message::system("be terse"),
            Message::user("hi"),
            Message::assistant(
                "ans",
                vec![ToolCall {
                    id: "tc1".into(),
                    name: "read".into(),
                    arguments: "{\"p\":\"a\"}".into(),
                }],
            ),
            Message::tool_result("tc1", "file body", false),
        ];
        let (system, out) = format_messages(&msgs, false);
        assert_eq!(
            system,
            vec!["be terse".to_string()],
            "leading System lifts to top-level system blocks"
        );
        // text-only user → content STRING (prefix-cache parity with no-block path).
        assert_eq!(out[0], json!({"role":"user","content":"hi"}));
        // assistant with a tool call → content ARRAY: text block then tool_use (input is an OBJECT).
        assert_eq!(out[1]["role"], "assistant");
        assert_eq!(out[1]["content"][0], json!({"type":"text","text":"ans"}));
        assert_eq!(
            out[1]["content"][1],
            json!({"type":"tool_use","id":"tc1","name":"read","input":{"p":"a"}})
        );
        // tool result → a USER message carrying a tool_result block (`is_error` omitted when false).
        assert_eq!(
            out[2],
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"tc1","content":"file body"}]})
        );
    }

    #[test]
    fn consecutive_tool_results_fold_into_one_user_message() {
        let msgs = vec![
            Message::user("go"),
            Message::assistant(
                "",
                vec![
                    ToolCall {
                        id: "a".into(),
                        name: "x".into(),
                        arguments: "{}".into(),
                    },
                    ToolCall {
                        id: "b".into(),
                        name: "y".into(),
                        arguments: "{}".into(),
                    },
                ],
            ),
            Message::tool_result("a", "ra", false),
            Message::tool_result("b", "rb", true),
        ];
        let (_sys, out) = format_messages(&msgs, false);
        // user, assistant, then ONE user with two tool_result blocks.
        assert_eq!(
            out.len(),
            3,
            "two consecutive tool results fold into one user message"
        );
        let blocks = out[2]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["tool_use_id"], "a");
        assert_eq!(blocks[1]["tool_use_id"], "b");
        assert_eq!(blocks[1]["is_error"], true, "tool failure flag is echoed");
    }

    #[test]
    fn assistant_signed_thinking_is_echoed_when_enabled() {
        let mut a = Message::assistant(
            "answer",
            vec![ToolCall {
                id: "t".into(),
                name: "n".into(),
                arguments: "{}".into(),
            }],
        );
        a.reasoning_blocks = vec![
            ReasoningBlock {
                text: "let me think".into(),
                opaque: Some("sig-1".into()),
                provider: Some("anthropic".into()),
                id: None,
                raw_item: Some(
                    json!({"type":"thinking","thinking":"let me think","signature":"sig-1"}),
                ),
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: String::new(),
                opaque: Some("redacted-data".into()),
                provider: Some("anthropic".into()),
                id: None,
                raw_item: Some(json!({"type":"redacted_thinking","data":"redacted-data"})),
                rejected_for: vec![],
            },
        ];
        let (_s, out) = format_messages(&[Message::user("hi"), a], true);
        let content = out[1]["content"].as_array().unwrap();
        // thinking blocks FIRST (signed), redacted next, then text, then tool_use.
        assert_eq!(
            content[0],
            json!({"type":"thinking","thinking":"let me think","signature":"sig-1"})
        );
        assert_eq!(
            content[1],
            json!({"type":"redacted_thinking","data":"redacted-data"})
        );
        assert_eq!(content[2], json!({"type":"text","text":"answer"}));
        assert_eq!(content[3]["type"], "tool_use");
    }

    #[test]
    fn signed_thinking_is_dropped_when_thinking_disabled() {
        let mut a = Message::assistant("answer", vec![]);
        a.reasoning_blocks = vec![ReasoningBlock {
            text: "x".into(),
            opaque: Some("s".into()),
            provider: Some("anthropic".into()),
            id: None,
            raw_item: None,
            rejected_for: vec![],
        }];
        let (_s, out) = format_messages(&[Message::user("hi"), a], false);
        // thinking disabled → no signed blocks echoed; plain text content.
        assert_eq!(out[1], json!({"role":"assistant","content":"answer"}));
    }

    #[test]
    fn foreign_thinking_optimistically_forwards_foreign_signature_and_skips_anchors() {
        // 跨源块：有真实可读思考时，优先携带原签名做乐观转译（无原签名则留 ""），
        // 由严格端 400/422 + 内核自愈整体剥离；Gemini 纯签名锚点仍跳过。
        let mut a = Message::assistant("answer", vec![]);
        a.reasoning_blocks = vec![
            ReasoningBlock {
                text: "from openai".into(),
                opaque: Some("oai-sig".into()),
                provider: Some("responses:default::gpt-5".into()),
                id: None,
                raw_item: None,
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: "plain chat".into(),
                opaque: None,
                provider: Some("chat:default::deepseek-chat".into()),
                id: None,
                raw_item: None,
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: String::new(),
                opaque: Some("gem-sig".into()),
                provider: Some("gemini:default::gemini-3-pro".into()),
                id: None,
                raw_item: Some(
                    json!({"protocol":"gemini","kind":"tool_signature","signature":"gem-sig"}),
                ),
                rejected_for: vec![],
            },
        ];
        let (_s, out) = format_messages(&[Message::user("hi"), a], true);
        let content = out[1]["content"].as_array().unwrap();
        assert_eq!(
            content[0],
            json!({"type":"thinking","thinking":"from openai","signature":"oai-sig"})
        );
        assert_eq!(
            content[1],
            json!({"type":"thinking","thinking":"plain chat","signature":""})
        );
        assert_eq!(content[2], json!({"type":"text","text":"answer"}));
        assert_eq!(
            content.len(),
            3,
            "Gemini pure signature anchor must be skipped"
        );
    }

    #[test]
    fn same_scope_raw_item_distinguishes_empty_thinking_from_redacted_thinking() {
        let scope = "anthropic:default::claude-opus-4-8";
        let mut a = Message::assistant("answer", vec![]);
        a.reasoning_blocks = vec![
            ReasoningBlock {
                text: String::new(),
                opaque: Some("sig-empty-thinking".into()),
                provider: Some(scope.into()),
                id: None,
                raw_item: Some(
                    json!({"type":"thinking","thinking":"","signature":"sig-empty-thinking"}),
                ),
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: String::new(),
                opaque: Some("enc-redacted".into()),
                provider: Some(scope.into()),
                id: None,
                raw_item: Some(json!({"type":"redacted_thinking","data":"enc-redacted"})),
                rejected_for: vec![],
            },
        ];
        let (_s, out) = format_messages(&[Message::user("hi"), a], true);
        let content = out[1]["content"].as_array().unwrap();
        assert_eq!(
            content[0],
            json!({"type":"thinking","thinking":"","signature":"sig-empty-thinking"})
        );
        assert_eq!(
            content[1],
            json!({"type":"redacted_thinking","data":"enc-redacted"})
        );
    }

    #[test]
    fn no_blind_reasoning_placeholder_synthesized_on_tool_calls_without_reasoning() {
        let a = Message::assistant(
            "",
            vec![ToolCall {
                id: "t1".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            }],
        );
        let (_s, out) = format_messages(&[Message::user("hi"), a], true);
        let content = out[1]["content"]
            .as_array()
            .expect("array of content blocks");
        assert_eq!(
            content.len(),
            1,
            "must not synthesize blind placeholder thinking block"
        );
        assert_eq!(content[0]["type"], "tool_use");
    }

    #[test]
    fn thinking_request_body_emits_enabled_with_budget() {
        let mut c = cfg();
        c.thinking = true;
        c.max_tokens = 16384;
        c.thinking_budget = Some(5000);
        let body = build_request_body(
            // 4.6 and earlier keep the legacy manual budget shape.
            "claude-sonnet-4-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        assert_eq!(
            body["thinking"],
            json!({
                "type": "enabled",
                "budget_tokens": 5000,
            })
        );
    }

    #[test]
    fn thinking_request_body_emits_adaptive_when_configured() {
        let mut c = cfg();
        c.thinking = true;
        c.thinking_type = Some("adaptive".into());
        let body = build_request_body(
            "claude-opus-4-8",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
    }

    #[test]
    fn thinking_enabled_by_reasoning_policy_include() {
        let mut c = cfg();
        c.thinking = false;
        c.max_tokens = 8192;
        c.reasoning_policy = Some(ReasoningPolicy::Include);
        let body = build_request_body(
            "claude-sonnet-4-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        assert_eq!(body["thinking"]["type"], "enabled");
        // Default 10000 shrinks to leave MIN_ANSWER_TOKENS (1024): 8192 - 1024.
        assert_eq!(body["thinking"]["budget_tokens"], 7168);
    }

    #[test]
    fn high_budget_is_clamped_to_answer_room_without_expanding_max_tokens() {
        let mut c = cfg();
        c.thinking = true;
        c.max_tokens = 16384;
        c.thinking_budget = Some(16384);
        let body = build_request_body(
            "claude-sonnet-4-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        // The budget is a downstream constraint: 16384 - MIN_ANSWER_TOKENS.
        assert_eq!(body["thinking"]["budget_tokens"], 15360);
        // ... and max_tokens must stay exactly the kernel-resolved budget.
        assert_eq!(body["max_tokens"].as_u64(), Some(16384));
    }

    #[test]
    fn thinking_request_body_emits_disabled_when_off() {
        let mut c = cfg();
        c.thinking = true;
        c.reasoning_policy = Some(ReasoningPolicy::Include);
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Off);
        let body = build_request_body("claude-opus-4-8", &[Message::user("hi")], &[], &opts, &c);
        assert_eq!(body["thinking"], json!({ "type": "disabled" }));
        assert!(body.get("output_config").is_none());
    }

    #[test]
    fn user_images_become_base64_image_blocks() {
        let m = Message::user_with_images(
            "look",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        let (_s, out) = format_messages(&[m], false);
        let c = out[0]["content"].as_array().unwrap();
        assert_eq!(c[0], json!({"type":"text","text":"look"}));
        assert_eq!(
            c[1],
            json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}})
        );
    }

    #[test]
    fn user_images_degrade_when_supports_vision_false() {
        let m = Message::user_with_images(
            "check screenshot",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        let (_s, out) = super::format_messages_for_scope_with_host(
            &[m],
            false,
            "anthropic:default::claude-text-only",
            None,
            true,
            false,
        );
        assert_eq!(out[0]["content"], json!("check screenshot"));
    }

    #[test]
    fn body_has_required_max_tokens_stream_and_system() {
        let mut c = cfg();
        c.max_tokens = 1000;
        let body = build_request_body(
            "claude-opus-4-8",
            &[Message::system("s"), Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        assert_eq!(body["model"], "claude-opus-4-8");
        assert_eq!(
            body["max_tokens"].as_u64(),
            Some(1000),
            "max_tokens from cfg when options has none"
        );
        assert_eq!(body["stream"], true);
        assert_eq!(
            body["system"][0]["text"], "s",
            "system is a cached text block"
        );
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(
            body["messages"][0]["content"][0]["cache_control"]["type"], "ephemeral",
            "last message is a cache breakpoint"
        );
        assert!(body.get("tools").is_none(), "empty tools omitted");
        assert!(body.get("tool_choice").is_none(), "Auto omits tool_choice");
        assert!(body.get("thinking").is_none(), "thinking off by default");
    }

    #[test]
    fn multi_segment_system_has_two_cache_breakpoints() {
        let c = cfg();
        let body = build_request_body(
            "claude-opus-4-8",
            &[
                Message::system("block1"),
                Message::system("block2"),
                Message::system("block3"),
                Message::user("hi"),
            ],
            &[],
            &ChatOptions::default(),
            &c,
        );
        let sys = body["system"].as_array().expect("system is array");
        assert_eq!(sys.len(), 3);
        assert_eq!(sys[0]["text"], "block1");
        assert_eq!(sys[0]["cache_control"]["type"], "ephemeral");
        assert_eq!(sys[1]["text"], "block2");
        assert_eq!(sys[1]["cache_control"]["type"], "ephemeral");
        assert_eq!(sys[2]["text"], "block3");
        assert!(sys[2].get("cache_control").is_none());
    }

    #[test]
    fn body_options_and_tools_mapped() {
        let mut c = cfg();
        c.thinking = true;
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            max_tokens: Some(2048),
            temperature: Some(0.5),
            tool_choice: ToolChoice::Required,
            rate_limit_retry_owner: Default::default(),
            ..Default::default()
        };
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "d".into(),
            parameters: json!({"type":"object"}),
        }];
        let body = build_request_body("claude-opus-4-8", &[Message::user("hi")], &tools, &opts, &c);
        assert_eq!(
            body["max_tokens"].as_u64(),
            Some(2048),
            "options.max_tokens overrides cfg"
        );
        assert!(
            body.get("temperature").is_none(),
            "sampling params omitted by default (Opus 4.7+ reject temperature)"
        );
        assert_eq!(body["tool_choice"], json!({"type":"any"}), "Required → any");
        assert!(
            body.get("thinking").is_none(),
            "forced tool use must suppress incompatible thinking for this request"
        );
        assert_eq!(body["output_config"]["effort"], "high");
        // tools use input_schema, NOT function.parameters.
        assert_eq!(
            body["tools"][0],
            json!({
                "name":"read",
                "description":"d",
                "input_schema":{"type":"object"},
                "cache_control":{"type":"ephemeral"}
            })
        );
    }

    #[test]
    fn specific_tool_choice_uses_anthropic_tool_shape() {
        let mut c = cfg();
        c.thinking = true;
        let opts = ChatOptions {
            tool_choice: ToolChoice::Specific("todowrite".into()),
            ..Default::default()
        };
        let tools = vec![ToolDef {
            name: "todowrite".into(),
            description: "t".into(),
            parameters: json!({"type": "object"}),
        }];
        let body = build_request_body("claude-opus-4-8", &[Message::user("hi")], &tools, &opts, &c);
        assert_eq!(body["tool_choice"]["type"], "tool");
        assert_eq!(body["tool_choice"]["name"], "todowrite");
        assert!(body.get("thinking").is_none());
    }

    #[test]
    fn unfamiliar_model_defaults_to_adaptive_and_honors_explicit_budget() {
        let mut c = cfg();
        c.thinking = true;

        // Default (no effort, no budget): adaptive only, no output_config.
        let body_default = build_request_body(
            "deepseek-v4-pro",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &c,
        );
        assert_eq!(body_default["thinking"], json!({ "type": "adaptive" }));
        assert!(body_default.get("output_config").is_none());

        // Effort selected, no budget: adaptive + output_config.effort.
        let opts_effort = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            ..Default::default()
        };
        let body_effort = build_request_body(
            "MiniMax-M3.1-Flash",
            &[Message::user("hi")],
            &[],
            &opts_effort,
            &c,
        );
        assert_eq!(body_effort["thinking"], json!({ "type": "adaptive" }));
        assert_eq!(body_effort["output_config"], json!({ "effort": "high" }));

        // Explicit budget: enabled + budget_tokens only, no output_config.
        c.max_tokens = 32768;
        c.thinking_budget = Some(16384);
        let body_budget = build_request_body(
            "deepseek-v4-pro",
            &[Message::user("hi")],
            &[],
            &opts_effort,
            &c,
        );
        assert_eq!(
            body_budget["thinking"],
            json!({ "type": "enabled", "budget_tokens": 16384 })
        );
        assert!(body_budget.get("output_config").is_none());
    }

    #[test]
    fn tool_choice_none_maps() {
        let opts = ChatOptions {
            tool_choice: ToolChoice::None,
            ..Default::default()
        };
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "r".into(),
            parameters: json!({"type": "object"}),
        }];
        let body = build_request_body(
            "claude-opus-4-8",
            &[Message::user("hi")],
            &tools,
            &opts,
            &cfg(),
        );
        assert_eq!(body["tool_choice"], json!({"type":"none"}));
    }

    #[test]
    fn tool_choice_none_omitted_when_tools_empty() {
        let opts = ChatOptions {
            tool_choice: ToolChoice::None,
            ..Default::default()
        };
        let body = build_request_body(
            "claude-opus-4-8",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg(),
        );
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn temperature_sent_only_when_sampling_params_enabled() {
        let opts = ChatOptions {
            temperature: Some(0.5),
            ..Default::default()
        };
        // Default cfg (modern Claude): temperature is OMITTED — Opus 4.7+ 400 on it.
        let off = build_request_body(
            "claude-opus-4-8",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg(),
        );
        assert!(off.get("temperature").is_none(), "omitted by default");
        // Opt in for an older Claude that still accepts sampling params.
        let mut c = cfg();
        c.send_sampling_params = true;
        let on = build_request_body("claude-3-5-sonnet", &[Message::user("hi")], &[], &opts, &c);
        assert_eq!(on["temperature"], 0.5, "forwarded when opted in");
    }

    #[test]
    fn body_serialization_is_deterministic() {
        let mut c = cfg();
        c.thinking = true;
        let opts = ChatOptions {
            temperature: Some(0.7),
            tool_choice: ToolChoice::Required,
            ..Default::default()
        };
        let tools = vec![
            ToolDef {
                name: "b".into(),
                description: "db".into(),
                parameters: json!({"type":"object","properties":{"z":{"type":"string"},"a":{"type":"number"}}}),
            },
            ToolDef {
                name: "a".into(),
                description: "da".into(),
                parameters: json!({"type":"object"}),
            },
        ];
        let msgs = vec![Message::system("s"), Message::user("u")];
        let first = serde_json::to_string(&build_request_body(
            "claude-opus-4-8",
            &msgs,
            &tools,
            &opts,
            &c,
        ))
        .unwrap();
        for _ in 0..100 {
            let again = serde_json::to_string(&build_request_body(
                "claude-opus-4-8",
                &msgs,
                &tools,
                &opts,
                &c,
            ))
            .unwrap();
            assert_eq!(
                first, again,
                "request body serialization must be deterministic"
            );
        }
    }

    #[test]
    fn prefix_is_append_only_across_turns() {
        let h1 = vec![Message::system("s"), Message::user("u1")];
        let mut h2 = h1.clone();
        h2.push(Message::assistant("a1", vec![]));
        let (_s1, f1) = format_messages(&h1, false);
        let (_s2, f2) = format_messages(&h2, false);
        for i in 0..f1.len() {
            assert_eq!(
                serde_json::to_string(&f1[i]).unwrap(),
                serde_json::to_string(&f2[i]).unwrap(),
                "shared prefix message {i} must serialize identically"
            );
        }
    }

    // ---- SSE decoding ----

    fn kinds(ev: &[StreamEvent]) -> Vec<&'static str> {
        ev.iter()
            .map(|e| match e {
                StreamEvent::Reasoning(_) => "reason",
                StreamEvent::ReasoningItem { .. } => "reasonsig",
                StreamEvent::TextDelta(_) => "text",
                StreamEvent::ToolCall(_) => "tool",
                StreamEvent::ToolCallDelta { .. } => "tooldelta",
                StreamEvent::Usage(_) => "usage",
                StreamEvent::ResponseId(_) => "response_id",
                StreamEvent::ResponseModel(_) => "response_model",
                StreamEvent::Done { .. } => "done",
                StreamEvent::Error(_) => "error",
                StreamEvent::Malformed => "malformed",
            })
            .collect()
    }

    #[test]
    fn sse_text_then_usage_then_done() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("message_start", json!({"type":"message_start","message":{"id":"msg_1","usage":{"input_tokens":10,"cache_read_input_tokens":3}}})).as_bytes()));
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );
        ev.extend(d.feed(line("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}})).as_bytes()));
        ev.extend(d.feed(line("message_stop", json!({"type":"message_stop"})).as_bytes()));

        assert!(matches!(&ev[0], StreamEvent::ResponseId(id) if id == "msg_1"));
        assert!(matches!(&ev[1], StreamEvent::TextDelta(s) if s == "Hel"));
        assert!(matches!(&ev[2], StreamEvent::TextDelta(s) if s == "lo"));
        let u = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::Usage(u) = e {
                    Some(*u)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            u.prompt, 13,
            "prompt = input + cache_read (+ cache_creation)"
        );
        assert_eq!(u.completion, 5);
        assert_eq!(u.cached, 3);
        assert!(matches!(
            ev.last().unwrap(),
            StreamEvent::Done { truncated: false }
        ));
    }

    #[test]
    fn sse_tool_call_assembled_from_input_json_deltas() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tu_1","name":"search","input":{}}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"q\":"}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"hi\"}"}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );

        // live fragments for display
        let deltas: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, StreamEvent::ToolCallDelta { .. }))
            .collect();
        assert_eq!(deltas.len(), 2, "one ToolCallDelta per input_json_delta");
        // one whole call at content_block_stop
        let tc = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::ToolCall(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(tc.id, "tu_1");
        assert_eq!(tc.name, "search");
        assert_eq!(tc.arguments, "{\"q\":\"hi\"}");
    }

    #[test]
    fn sse_thinking_emits_reasoning_then_signature() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"step 1"}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-xyz"}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );
        assert_eq!(kinds(&ev), vec!["reason", "reasonsig"]);
        assert!(matches!(&ev[0], StreamEvent::Reasoning(s) if s == "step 1"));
        assert!(matches!(
            &ev[1],
            StreamEvent::ReasoningItem { opaque, provider, raw_item, .. }
                if opaque.as_deref() == Some("sig-xyz")
                    && provider.starts_with("anthropic:")
                    && raw_item.as_ref().and_then(|v| v.get("type")).and_then(Value::as_str) == Some("thinking")
        ));
    }

    #[test]
    fn sse_thinking_captures_signature_from_content_block_start() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(
                    "content_block_start",
                    json!({
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {
                            "type": "thinking",
                            "thinking": "",
                            "thought_signature": "gemini-sig-start"
                        }
                    }),
                )
                .as_bytes(),
            ),
        );
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"thinking..."}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );
        assert_eq!(kinds(&ev), vec!["reason", "reasonsig"]);
        assert!(matches!(
            &ev[1],
            StreamEvent::ReasoningItem { opaque, .. } if opaque.as_deref() == Some("gemini-sig-start")
        ));
    }

    #[test]
    fn sse_thinking_captures_thought_signature_from_delta() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_delta",
                    json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {
                            "type": "thinking_delta",
                            "thinking": "thinking...",
                            "thoughtSignature": "gemini-sig-delta"
                        }
                    }),
                )
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );
        assert_eq!(kinds(&ev), vec!["reason", "reasonsig"]);
        assert!(matches!(
            &ev[1],
            StreamEvent::ReasoningItem { opaque, .. } if opaque.as_deref() == Some("gemini-sig-delta")
        ));
    }

    #[test]
    fn sse_redacted_thinking_emits_signature_only() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"enc-data"}})).as_bytes()));
        ev.extend(
            d.feed(
                line(
                    "content_block_stop",
                    json!({"type":"content_block_stop","index":0}),
                )
                .as_bytes(),
            ),
        );
        assert_eq!(kinds(&ev), vec!["reasonsig"]);
        assert!(matches!(
            &ev[0],
            StreamEvent::ReasoningItem { opaque, raw_item, .. }
                if opaque.as_deref() == Some("enc-data")
                    && raw_item.as_ref().and_then(|v| v.get("type")).and_then(Value::as_str) == Some("redacted_thinking")
        ));
    }

    #[test]
    fn sse_max_tokens_sets_truncated() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})).as_bytes()));
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"x"}})).as_bytes()));
        ev.extend(d.feed(line("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":1}})).as_bytes()));
        ev.extend(d.feed(line("message_stop", json!({"type":"message_stop"})).as_bytes()));
        assert!(matches!(
            ev.last().unwrap(),
            StreamEvent::Done { truncated: true }
        ));
    }

    #[test]
    fn sse_mid_stream_error_surfaces_and_terminates() {
        let mut d = AnthropicSseDecoder::new();
        let ev = d.feed(
            line(
                "error",
                json!({"type":"error","error":{"type":"overloaded_error","message":"overloaded"}}),
            )
            .as_bytes(),
        );
        let e = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::Error(e) = e {
                    Some(e.clone())
                } else {
                    None
                }
            })
            .expect("error surfaced");
        assert!(e.message.contains("overloaded_error"));
        assert!(e.message.contains("overloaded"));
        assert_eq!(e.code.as_deref(), Some("overloaded_error"));
        assert!(!e.retryable);
        assert!(
            e.resumable,
            "transient overloaded_error should be resumable"
        );

        let mut d_bad = AnthropicSseDecoder::new();
        let ev_bad = d_bad.feed(
            line(
                "error",
                json!({"type":"error","error":{"type":"invalid_request_error","message":"bad field"}}),
            )
            .as_bytes(),
        );
        let e_bad = ev_bad
            .iter()
            .find_map(|e| match e {
                StreamEvent::Error(e) => Some(e.clone()),
                _ => None,
            })
            .expect("client error surfaced");
        assert!(!e_bad.retryable && !e_bad.resumable);
    }

    #[test]
    fn sse_byte_split_robust_and_utf8_safe() {
        let payload = format!(
            "{}{}{}{}",
            line(
                "content_block_start",
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})
            ),
            line(
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"héllo世界"}})
            ),
            line(
                "content_block_stop",
                json!({"type":"content_block_stop","index":0})
            ),
            line("message_stop", json!({"type":"message_stop"})),
        );
        let mut d1 = AnthropicSseDecoder::new();
        let whole = d1.feed(payload.as_bytes());
        let mut d2 = AnthropicSseDecoder::new();
        let mut split = Vec::new();
        for b in payload.as_bytes() {
            split.extend(d2.feed(&[*b]));
        }
        assert_eq!(format!("{whole:?}"), format!("{split:?}"));
        assert!(matches!(&whole[0], StreamEvent::TextDelta(s) if s == "héllo世界"));
    }

    #[test]
    fn sse_full_fixture_thinking_text_tool_usage() {
        let mut d = AnthropicSseDecoder::new();
        let mut sse = String::new();
        sse.push_str(&line(
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_x","usage":{"input_tokens":7}}}),
        ));
        sse.push_str(&line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})));
        sse.push_str(&line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}})));
        sse.push_str(&line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"s1"}})));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ));
        sse.push_str(&line("content_block_start", json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})));
        sse.push_str(&line("content_block_delta", json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hi"}})));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":1}),
        ));
        sse.push_str(&line("content_block_start", json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu","name":"now","input":{}}})));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":2}),
        ));
        sse.push_str(&line("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4}})));
        sse.push_str(&line("message_stop", json!({"type":"message_stop"})));

        let ev = d.feed(sse.as_bytes());
        assert_eq!(
            kinds(&ev),
            vec![
                "response_id",
                "reason",
                "reasonsig",
                "text",
                "tool",
                "usage",
                "done"
            ]
        );
        // a tool_use block that received NO input_json_delta defaults to "{}".
        let tc = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::ToolCall(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(tc.arguments, "{}");
    }

    #[test]
    fn sse_finish_without_message_stop_flushes_done() {
        let mut d = AnthropicSseDecoder::new();
        let mut ev = d.feed(line("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})).as_bytes());
        ev.extend(d.feed(line("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"x"}})).as_bytes()));
        // stream EOF without message_stop → finish() flushes a Done.
        ev.extend(d.finish());
        assert!(matches!(ev.last().unwrap(), StreamEvent::Done { .. }));
    }

    // ---- mid-stream failures ----

    /// Capture the first request's head, drain its body, then answer 200 + close so
    /// `chat_stream` resolves and the stream ends on EOF (provider-agnostic).
    fn capture_then_ok(
        port_back: std::sync::mpsc::Sender<u16>,
    ) -> (
        std::sync::Arc<std::sync::Mutex<String>>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        port_back
            .send(listener.local_addr().unwrap().port())
            .unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let cap = captured.clone();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = match s.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            *cap.lock().unwrap() = String::from_utf8_lossy(&buf)
                .split("\r\n\r\n")
                .next()
                .unwrap_or("")
                .to_string();
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            let _ = s.flush();
            drop(s);
        });
        (captured, handle)
    }

    #[tokio::test]
    async fn forwards_session_id_and_product_ua_alongside_anthropic_auth() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (captured, handle) = capture_then_ok(tx);
        let port = rx.recv().unwrap();

        let mut cfg = AnthropicConfig::new("ak", format!("http://127.0.0.1:{port}"), "claude-test");
        cfg.user_agent = Some("jeikcode/9.9.9".to_string());
        let provider = AnthropicProvider::new(cfg).unwrap();
        provider.bind_session_id("sess-anthropic");
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("open should succeed");
        let _: Vec<StreamEvent> = stream.collect().await;
        let _ = handle.join();

        let head = captured.lock().unwrap().to_lowercase();
        assert!(
            head.contains("x-api-key: ak"),
            "anthropic auth must remain: {head}"
        );
        assert!(
            head.contains("x-jeikcode-session-id: sess-anthropic"),
            "product session header must be forwarded: {head}"
        );
        assert!(
            head.contains("x-session-id: sess-anthropic"),
            "gateway cache-affinity header must be forwarded: {head}"
        );
        assert!(
            head.contains("user-agent: jeikcode/9.9.9"),
            "product UA must be sent: {head}"
        );
    }

    #[test]
    fn reasoning_only_model_round_is_dropped_on_gateways() {
        let mut lost = Message::assistant("", vec![]);
        lost.reasoning = Some("partial thinking".into());
        let msgs = vec![Message::user("first"), lost, Message::user("retry")];
        let (_sys, out) = format_messages(&msgs, true);
        assert_eq!(out.len(), 1, "thinking-only assistant must be dropped");
        assert_eq!(out[0]["role"], "user");
    }

    #[test]
    fn sse_content_block_start_extracts_prefilled_text_thinking_and_tool_input() {
        let mut d = AnthropicSseDecoder::new();
        let mut sse = String::new();
        sse.push_str(&line(
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"prefilled thought","signature":"sig0"}}),
        ));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ));
        sse.push_str(&line(
            "content_block_start",
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"prefilled text"}}),
        ));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":1}),
        ));
        sse.push_str(&line(
            "content_block_start",
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu_pre","name":"read","input":{"path":"a.rs"}}}),
        ));
        sse.push_str(&line(
            "content_block_stop",
            json!({"type":"content_block_stop","index":2}),
        ));
        sse.push_str(&line("message_stop", json!({"type":"message_stop"})));

        let ev = d.feed(sse.as_bytes());
        assert!(ev
            .iter()
            .any(|e| matches!(e, StreamEvent::Reasoning(t) if t == "prefilled thought")));
        assert!(ev
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "prefilled text")));
        let tc = ev
            .iter()
            .find_map(|e| match e {
                StreamEvent::ToolCall(tc) => Some(tc),
                _ => None,
            })
            .expect("tool call emitted");
        assert_eq!(tc.arguments, r#"{"path":"a.rs"}"#);
    }

    #[test]
    fn tool_ids_are_scrubbed_empty_user_dropped_and_mid_system_becomes_system_update() {
        let msgs = vec![
            Message::system("lead sys"),
            Message::user("   "), // 空用户消息绝不发出 content:""
            Message::user("hi"),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "bad:id.with/slashes".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                }],
            ),
            Message::tool_result("bad:id.with/slashes", "", false),
            Message::system("mid prompt update"),
        ];
        let (sys, out) = format_messages(&msgs, false);
        assert_eq!(sys, vec!["lead sys"]);
        assert_eq!(out[0]["content"], "hi");
        let tool_id = out[1]["content"][0]["id"].as_str().unwrap();
        assert!(tool_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
        let user_blocks = out[2]["content"].as_array().unwrap();
        assert_eq!(user_blocks[0]["tool_use_id"], tool_id);
        assert_eq!(user_blocks[0]["content"], "(no tool output)");
        assert!(user_blocks[0].get("is_error").is_none());
        assert!(user_blocks[1]["text"]
            .as_str()
            .unwrap()
            .contains("<system-update>\nmid prompt update\n</system-update>"));
    }

    #[test]
    fn sse_handles_model_context_window_exceeded_refusal_and_interleaved_beta_header() {
        let mut d1 = AnthropicSseDecoder::new();
        let ev1 = d1.feed(
            format!(
                "{}{}",
                line(
                    "message_delta",
                    json!({"type":"message_delta","delta":{"stop_reason":"model_context_window_exceeded"},"usage":{"output_tokens":2}})
                ),
                line("message_stop", json!({"type":"message_stop"}))
            )
            .as_bytes(),
        );
        assert!(matches!(
            ev1.last(),
            Some(StreamEvent::Done { truncated: true })
        ));

        let mut d2 = AnthropicSseDecoder::new();
        let ev2 = d2.feed(
            line(
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"refusal"}}),
            )
            .as_bytes(),
        );
        assert!(ev2.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if err.code.as_deref() == Some("refusal")
        )));

        let body_thinking = json!({"thinking": {"type": "enabled", "budget_tokens": 2048}});
        assert_eq!(
            resolve_anthropic_beta_header(&body_thinking, None).as_deref(),
            Some(INTERLEAVED_THINKING_BETA)
        );
        let body_off = json!({"thinking": {"type": "disabled"}});
        assert_eq!(resolve_anthropic_beta_header(&body_off, None), None);
    }

    #[test]
    fn lost_model_round_is_dropped_and_users_merge() {
        let msgs = vec![
            Message::user("first"),
            Message::assistant("", vec![]),
            Message::user("retry"),
        ];
        let (sys, out) = format_messages(&msgs, false);
        assert!(sys.is_empty());
        assert_eq!(out.len(), 1, "an empty assistant turn must be dropped");
        assert_eq!(out[0]["role"], "user");
        let content = out[0]["content"].as_array().expect("must be blocks");
        assert_eq!(
            content.len(),
            2,
            "both user messages stay as discrete blocks"
        );
        assert_eq!(content[0]["text"], "first");
        assert_eq!(content[1]["text"], "retry");
    }

    #[test]
    fn test_project_instructions_stay_as_first_user_block_and_merge_with_user_input() {
        let msgs = vec![
            Message::system("<environment>env</environment>"),
            Message::synthetic_user(
                "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nagents",
            ),
            Message::user("hello world"),
        ];
        let (sys, wire_msgs) = format_messages(&msgs, false);
        assert_eq!(sys, vec!["<environment>env</environment>"]);
        assert_eq!(
            wire_msgs.len(),
            1,
            "consecutive users must be merged into one user message"
        );
        assert_eq!(wire_msgs[0]["role"], "user");
        let content = wire_msgs[0]["content"]
            .as_array()
            .expect("must be array of blocks");
        assert_eq!(content.len(), 2, "must contain two distinct blocks");
        assert_eq!(content[0]["type"], "text");
        assert!(content[0]["text"]
            .as_str()
            .unwrap()
            .contains("AUTHORITATIVE PROJECT INSTRUCTIONS"));
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "hello world");
    }

    #[test]
    fn blind_capture_preserves_unknown_thinking_fields_and_strips_status() {
        let mut dec = AnthropicSseDecoder::with_scope("anthropic:custom::claude-x".to_string());
        let sse = concat!(
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"status\":\"in_progress\",\"vendor_meta\":{\"k\":1}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"ponder\",\"custom_tag\":\"abc\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-1\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0,\"content_block\":{\"status\":\"completed\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"custom_block\",\"status\":\"completed\",\"payload\":\"z\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        );
        let events = dec.feed(sse.as_bytes());
        let items: Vec<(Option<String>, Option<String>, String, Value)> = events
            .into_iter()
            .filter_map(|e| match e {
                StreamEvent::ReasoningItem {
                    text,
                    opaque,
                    provider,
                    raw_item,
                    ..
                } => Some((text, opaque, provider, raw_item?)),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].3["vendor_meta"], json!({"k": 1}));
        assert_eq!(items[0].3["custom_tag"], json!("abc"));
        assert!(items[0].3.get("status").is_none());
        assert_eq!(items[1].3["type"], json!("custom_block"));
        assert_eq!(items[1].3["payload"], json!("z"));
        assert!(items[1].3.get("status").is_none());

        let mut msg = Message::assistant("ok", vec![]);
        msg.reasoning_blocks = items
            .into_iter()
            .map(|(text, opaque, provider, raw_item)| ReasoningBlock {
                text: text.unwrap_or_default(),
                opaque,
                provider: Some(provider),
                id: None,
                raw_item: Some(raw_item),
                rejected_for: vec![],
            })
            .collect();
        let (_s, same_out) = format_messages_for_scope(&[msg], true, "anthropic:custom::claude-x");
        let blocks = same_out[0]["content"].as_array().unwrap();
        assert_eq!(blocks[0]["vendor_meta"], json!({"k": 1}));
        assert_eq!(blocks[0]["custom_tag"], json!("abc"));
        assert!(blocks[0].get("status").is_none());
        assert_eq!(blocks[1]["type"], json!("custom_block"));
        assert_eq!(blocks[1]["payload"], json!("z"));
        assert!(blocks[1].get("status").is_none());
    }

    #[test]
    fn workspace_migrated_reminder_survives_model_history_and_merges_into_anthropic_user_blocks() {
        let mut convo = jeikcode_kernel::message::Conversation::new();
        convo.push(Message::system("sys"));
        convo.push(Message::user("first"));
        convo.push(Message::assistant("reply", Vec::new()));
        let mut migrated = Message::synthetic_user(
            "<system-reminder>\nThe user has switched this session to a new working directory.\n</system-reminder>",
        );
        migrated.internal_origin =
            Some(jeikcode_kernel::message::WORKSPACE_MIGRATED_ORIGIN.to_string());
        convo.push(migrated);
        convo.push(Message::user("next"));

        let wire = convo.model_history();
        let (_sys, msgs) = format_messages(&wire, false);
        let tail = msgs.last().expect("merged user content");
        assert_eq!(tail["role"], json!("user"));
        let blocks = tail["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], json!("text"));
        assert!(blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("switched this session to a new working directory"));
        assert_eq!(blocks[1], json!({ "type": "text", "text": "next" }));
    }
}
