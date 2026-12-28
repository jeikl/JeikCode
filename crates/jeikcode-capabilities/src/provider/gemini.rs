//! Google Gemini native `generateContent` / `streamGenerateContent` adapter.
//!
//! Sibling of [`openai_compat`](super::openai_compat) and [`anthropic`](super::anthropic).
//! The kernel still speaks `Message` / `StreamEvent` / `ChatOptions`; this maps:
//!   - thinking text → [`StreamEvent::Reasoning`]
//!   - `thoughtSignature` → [`StreamEvent::ReasoningItem`] (`provider = "gemini:..."`)
//!   - `thinkingConfig.thinkingLevel` / `thinkingBudget` / `includeThoughts` from
//!     `thinking_enabled` + `reasoning_effort` + `thinking_budget`
//!   - `usageMetadata` (incl. `thoughtsTokenCount` + cache) → [`StreamEvent::Usage`]
//!   - tools as `functionDeclarations` / `functionCall` / `functionResponse`

use super::openai_compat::SwappableClient;
use super::reasoning::ReasoningPolicy;
use super::retry::{self, RetryPolicy};
use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use jeikcode_kernel::message::{Message, Role};
use jeikcode_kernel::provider::{
    ChatOptions, LlmProvider, ReasoningEffort, ToolChoice, ToolSignatureBypassMode,
};
use jeikcode_kernel::stream::{ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::{ToolCall, ToolDef};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

const LEGACY_GEMINI_PROVIDER: &str = "gemini";
const DEFAULT_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
/// Proto3 JSON 网关（Antigravity / Vertex 等）使用的 Base64 编码跳过验签哨兵。
const GEMINI_THOUGHT_SIG_SENTINEL_BASE64: &str = "c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=";
/// Google AI Studio REST 官方文档定义的明文跳过验签哨兵。
const GEMINI_THOUGHT_SIG_SENTINEL_PLAIN: &str = "skip_thought_signature_validator";
const MAX_CONTINUATION_HOPS: u32 = 4;

#[derive(Clone)]
pub struct GeminiConfig {
    pub api_key: String,
    /// Host root (`https://generativelanguage.googleapis.com`) or versioned prefix
    /// (`…/v1beta`). A URL already containing `:streamGenerateContent` is used as-is.
    pub base_url: String,
    pub model: String,
    pub context_window: u32,
    pub max_tokens: Option<u32>,
    /// `Some(false)` forces thinking off (`thinkingBudget: 0` / `MINIMAL`).
    /// `None` follows the model heuristic (Gemini 2.5 / 3 think by default).
    pub thinking_enabled: Option<bool>,
    /// Explicit 2.5-style token budget. Ignored when thinking is off.
    pub thinking_budget: Option<u32>,
    pub reasoning_model: Option<bool>,
    pub reasoning_policy: Option<ReasoningPolicy>,
    pub idle_timeout: Duration,
    pub connect_timeout: Duration,
    pub open_timeout: Duration,
    pub retry: RetryPolicy,
    pub user_agent: Option<String>,
    pub skip_tls_verify: bool,
    pub supports_vision: bool,
    /// 稳定的配置/端点身份标识，用于构造 `gemini:<identity>::<model>` 作用域。
    pub provider_identity: Option<String>,
    /// 控制是否发送 temperature 等采样参数（`Some(false)` 时省略）。
    pub send_sampling_params: Option<bool>,
    /// 工具参数 Schema 投影方言覆盖（默认 Gemini 方言）。
    pub tool_schema_sanitizer: Option<String>,
    /// 通用自定义 HTTP Header。
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 通用自定义请求体顶层合并字段。
    pub extra_body: Option<Value>,
    /// 出站 HTTP 策略（探活场景用于强制 DNS pinning 与禁用自动重定向）。
    pub http_policy: crate::http_pool::ProviderHttpPolicy,
    /// 为 true 时原样使用 `base_url` 作为完整请求 URL，不再自动补全 `/v1beta/models/...`。
    pub full_url: bool,
}

impl GeminiConfig {
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let model = model.into();
        Self {
            api_key: api_key.into(),
            base_url: base_url.into(),
            model,
            context_window: 1_048_576,
            max_tokens: None,
            thinking_enabled: None,
            thinking_budget: None,
            reasoning_model: None,
            reasoning_policy: None,
            idle_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().idle_watchdog(),
            connect_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().connect,
            open_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().open,
            retry: RetryPolicy::default(),
            user_agent: None,
            skip_tls_verify: false,
            supports_vision: true,
            provider_identity: None,
            send_sampling_params: None,
            tool_schema_sanitizer: None,
            extra_headers: None,
            extra_body: None,
            http_policy: Default::default(),
            full_url: false,
        }
    }
}

pub struct GeminiProvider {
    cfg: GeminiConfig,
    policy: ReasoningPolicy,
    client: std::sync::Arc<SwappableClient>,
    url: String,
    session_id: std::sync::OnceLock<String>,
    /// 跨协议无签名历史工具触发 400 时由内核切换的哨兵模式（None -> Base64 -> Plain）。
    tool_sig_bypass: AtomicU8,
    /// 会话级自适应降级：当旧版端点拒收 `functionCall.id`/`functionResponse.id` 时置 true。
    omit_call_ids_override: AtomicBool,
    /// 会话级历史推理排除（用于模糊 400 报错，不污染全局 `provider-capabilities.json`）。
    session_history_exclude: AtomicBool,
}

impl GeminiProvider {
    pub fn new(cfg: GeminiConfig) -> Result<Self, ProviderError> {
        // Gemini 协议默认需要回传思考与 `thoughtSignature`，不再错误调用 Chat 的 `ReasoningPolicy::derive`。
        let policy = cfg
            .reasoning_policy
            .unwrap_or(if cfg.reasoning_model == Some(false) {
                ReasoningPolicy::Exclude
            } else {
                ReasoningPolicy::Include
            });
        let connect_timeout = cfg.connect_timeout;
        let skip_tls_verify = cfg.skip_tls_verify;
        let user_agent = cfg.user_agent.clone();
        let url = if cfg.full_url {
            cfg.base_url.trim().to_string()
        } else {
            stream_endpoint_url(&cfg.base_url, &cfg.model)
        };
        let initial_tls12 = jeikcode_config::tls::should_cap_url(&url);
        let client = std::sync::Arc::new(SwappableClient::new_shared_with_policy(
            connect_timeout,
            skip_tls_verify,
            user_agent,
            initial_tls12,
            cfg.http_policy.clone(),
        )?);
        let scope = gemini_provider_scope(&cfg);
        let initial_bypass = super::load_reasoning_compat_profile(&scope)
            .and_then(|profile| profile.tool_signature_bypass)
            .and_then(|value| match value.as_str() {
                "none" => Some(ToolSignatureBypassMode::None),
                "base64" => Some(ToolSignatureBypassMode::Base64Sentinel),
                "plain" => Some(ToolSignatureBypassMode::PlainSentinel),
                _ => None,
            })
            .unwrap_or_else(|| default_tool_signature_bypass_mode(&cfg.model));
        Ok(Self {
            cfg,
            policy,
            client,
            url,
            session_id: std::sync::OnceLock::new(),
            tool_sig_bypass: AtomicU8::new(initial_bypass as u8),
            omit_call_ids_override: AtomicBool::new(false),
            session_history_exclude: AtomicBool::new(false),
        })
    }

    fn scope(&self) -> String {
        gemini_provider_scope(&self.cfg)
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

fn gemini_provider_scope(cfg: &GeminiConfig) -> String {
    super::build_provider_scope(
        "gemini",
        cfg.provider_identity.as_deref(),
        &cfg.base_url,
        &cfg.model,
    )
}

/// Gemini 1.x / 2.x（含 `gemini-live-2.x`）统一省略 `functionCall.id` / `functionResponse.id`；
/// Gemini 3+ 与非 Gemini 兼容端点保留 `id`（若陌生端点拒收 `id`，运行时仍会自动退避并记忆）。
pub(crate) fn omits_function_call_ids(model: &str) -> bool {
    jeikcode_config::config::provider::gemini_major_version(model).is_some_and(|v| v < 3)
}

/// 明确属于强验签世代的 Gemini 模型（2.5+ / 3+）首轮即预设官方明文跳过验签哨兵，
/// 省去跨协议切换后的首次 400 往返；若上游 Proto3 网关仅认 Base64 哨兵，会在
/// `chat_stream` 内原地自动切换为 `Base64Sentinel` 重试。
/// 非 `gemini-*` 命名的通用兼容模型与 Gemini 1.x/2.0 保持 `None`（按需 400 自愈）。
pub(crate) fn default_tool_signature_bypass_mode(model: &str) -> ToolSignatureBypassMode {
    let enforces_signature = match jeikcode_config::config::provider::gemini_major_version(model) {
        Some(v) if v >= 3 => true,
        Some(2) => {
            let lower = model.to_ascii_lowercase().replace('_', "-");
            lower.contains("gemini-2.5") || lower.contains("gemini2.5")
        }
        _ => false,
    };
    if enforces_signature {
        ToolSignatureBypassMode::PlainSentinel
    } else {
        ToolSignatureBypassMode::None
    }
}

fn is_unknown_function_id_error(err: &ProviderError) -> bool {
    if err.http_status != Some(400) {
        return false;
    }
    let m = err.message.to_ascii_lowercase();
    m.contains("unknown name \"id\"")
        || (m.contains("cannot find field") && m.contains("id") && m.contains("function"))
}

fn is_signature_format_error(err: &ProviderError) -> bool {
    if err.http_status != Some(400) {
        return false;
    }
    let m = err.message.to_ascii_lowercase();
    m.contains("thought_signature")
        || m.contains("thoughtsignature")
        || (m.contains("signature")
            && (m.contains("base64") || m.contains("invalid") || m.contains("decode")))
}

#[async_trait]
impl LlmProvider for GeminiProvider {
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

    fn supports_tool_signature_bypass_retry(&self) -> bool {
        true
    }

    fn set_tool_signature_bypass_mode(&self, mode: ToolSignatureBypassMode) {
        self.tool_sig_bypass.store(mode as u8, Ordering::Relaxed);
        if let Some(sid) = self.session_id.get() {
            let scope = self.scope();
            super::update_session_compat(sid, &scope, |p| {
                p.gemini_tool_sig_bypass = Some(mode);
            });
        }
    }

    fn tool_signature_bypass_mode(&self) -> ToolSignatureBypassMode {
        ToolSignatureBypassMode::from_u8(self.tool_sig_bypass.load(Ordering::Relaxed))
    }

    fn bind_session_id(&self, session_id: &str) {
        if self.session_id.set(session_id.to_string()).is_ok() {
            if let Some(profile) = super::load_session_compat(session_id, &self.scope()) {
                if profile.gemini_omit_call_ids {
                    self.omit_call_ids_override.store(true, Ordering::Relaxed);
                }
                if let Some(mode) = profile.gemini_tool_sig_bypass {
                    self.tool_sig_bypass.store(mode as u8, Ordering::Relaxed);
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
        let idle = self.cfg.idle_timeout;
        let open_timeout = self.cfg.open_timeout;
        let policy = self.cfg.retry.clone();
        let client = self.client.clone();
        let url = self.url.clone();
        let api_key = self.cfg.api_key.clone();
        let session_id = self.session_id.get().cloned().unwrap_or_default();
        let rate_limit_retry_owner = options.rate_limit_retry_owner;
        let extra_headers = self.cfg.extra_headers.clone();

        let mut omit_call_ids = omits_function_call_ids(&self.cfg.model)
            || self.omit_call_ids_override.load(Ordering::Relaxed);
        let mut bypass_mode = self.tool_signature_bypass_mode();
        let stored_off_wire = super::thinking::is_effort_off(options.reasoning_effort.as_ref())
            .then(|| super::load_off_wire_override(&scope))
            .flatten();
        let mut omit_thinking_config = stored_off_wire.as_deref() == Some("omit");
        let mut thinking_level_override = stored_off_wire.as_deref().and_then(|value| {
            matches!(
                value,
                "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
            )
            .then(|| value.to_string())
        });
        let mut history_policy = self.effective_history_policy(&scope);
        let mut call_id_retried = false;
        let mut bypass_retried = false;
        let mut thinking_recovery_retried = false;
        let mut history_reasoning_retried = false;
        let mut pending_history_reject_action: Option<
            super::reasoning_compat::HistoryRejectAction,
        > = None;
        let has_foreign_or_cross_model =
            super::has_foreign_or_cross_model_reasoning(messages, &scope, None);

        // 先在建流前完成 HTTP OPEN，使 400 超窗、429 限流与瞬时故障作为 `Err(ProviderError)`
        // 返回给内核；同时支持 `Unknown name "id"`、双哨兵与 thinking 能力原地自适应重试。
        let mut body = Value::Null;
        let resp = loop {
            body = build_request_body_full(
                &self.cfg,
                messages,
                tools,
                options,
                history_policy,
                &scope,
                omit_call_ids,
                bypass_mode,
                omit_thinking_config,
                thinking_level_override.as_deref(),
            );
            super::wire_dump_request(&self.cfg.model, &body);
            match open_stream(
                &client,
                &url,
                &body,
                &api_key,
                &session_id,
                extra_headers.as_ref(),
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
                    if !call_id_retried && !omit_call_ids && is_unknown_function_id_error(&err) =>
                {
                    self.omit_call_ids_override.store(true, Ordering::Relaxed);
                    super::update_session_compat(&session_id, &scope, |p| {
                        p.gemini_omit_call_ids = true;
                    });
                    omit_call_ids = true;
                    call_id_retried = true;
                }
                Err(err)
                    if !bypass_retried
                        && matches!(
                            bypass_mode,
                            ToolSignatureBypassMode::Base64Sentinel
                                | ToolSignatureBypassMode::PlainSentinel
                        )
                        && is_signature_format_error(&err) =>
                {
                    // Proto3 Base64 哨兵若遭 AI Studio REST 拒收则切明文哨兵；反之则切 Base64。
                    bypass_mode = match bypass_mode {
                        ToolSignatureBypassMode::Base64Sentinel => {
                            ToolSignatureBypassMode::PlainSentinel
                        }
                        ToolSignatureBypassMode::PlainSentinel => {
                            ToolSignatureBypassMode::Base64Sentinel
                        }
                        ToolSignatureBypassMode::None => ToolSignatureBypassMode::None,
                    };
                    self.set_tool_signature_bypass_mode(bypass_mode);
                    super::update_reasoning_compat_profile(&scope, |profile| {
                        profile.tool_signature_bypass = Some(
                            match bypass_mode {
                                ToolSignatureBypassMode::None => "none",
                                ToolSignatureBypassMode::Base64Sentinel => "base64",
                                ToolSignatureBypassMode::PlainSentinel => "plain",
                            }
                            .to_string(),
                        );
                        profile.touched_by_probe();
                    });
                    bypass_retried = true;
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
                        "reasoning compat: Gemini rejected historical reasoning; retrying with history excluded"
                    );
                    continue;
                }
                Err(err) if !thinking_recovery_retried => {
                    if let Some(recovery) = super::reasoning_compat::recover_off_wire_error(
                        &err,
                        options,
                        "gemini",
                        super::load_off_wire_override(&scope).as_deref(),
                    ) {
                        super::store_off_recovery(
                            &scope,
                            &recovery.wire,
                            recovery.allowed,
                            recovery.reasoning_mandatory,
                        );
                        match recovery.wire.as_str() {
                            "omit" => {
                                omit_thinking_config = true;
                                thinking_level_override = None;
                            }
                            level => {
                                omit_thinking_config = false;
                                thinking_level_override = Some(level.to_string());
                            }
                        }
                        thinking_recovery_retried = true;
                        tracing::info!(
                            scope = %scope,
                            wire_value = recovery.wire,
                            "reasoning compat: Gemini thinking fallback; retrying"
                        );
                    } else {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        };

        let s = async_stream::stream! {
            let mut current_resp = resp;
            let mut continuation_hops = 0u32;
            let mut dec = GeminiSseDecoder::with_scope(scope);
            let mut emitted_replay_sensitive = false;
            let mut pending_metadata = Vec::new();

            loop {
                let mut stream_done = false;
                let byte_stream = current_resp.bytes_stream();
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
                            break;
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
                                    stream_done = true;
                                }
                                yield ev;
                            }
                            if stream_done { return; }
                        }
                    }
                }

                // 若上游返回 `CONTINUATION` 且带 `continuationToken`，自动续拉后续分片。
                if let Some(token) = dec.take_continuation_token() {
                    if continuation_hops < MAX_CONTINUATION_HOPS {
                        continuation_hops += 1;
                        let mut next_body = body.clone();
                        if let Some(obj) = next_body.as_object_mut() {
                            obj.insert("continuationToken".into(), json!(token));
                        }
                        match open_stream(
                            &client,
                            &url,
                            &next_body,
                            &api_key,
                            &session_id,
                            extra_headers.as_ref(),
                            &policy,
                            rate_limit_retry_owner,
                            open_timeout,
                        )
                        .await
                        {
                            Ok(next_resp) => {
                                current_resp = next_resp;
                                continue;
                            }
                            Err(mut err) => {
                                if err.retryable
                                    && err.http_status != Some(429)
                                    && !err.is_context_overflow()
                                {
                                    // 续拉阶段的瞬态错交还内核 `StreamDrop` 在已产出前缀基础上续写。
                                    err.http_status = None;
                                    err.resumable = true;
                                }
                                yield StreamEvent::Error(err);
                                return;
                            }
                        }
                    }
                }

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
        };
        Ok(s.boxed())
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_stream(
    client: &SwappableClient,
    url: &str,
    body: &Value,
    api_key: &str,
    session_id: &str,
    extra_headers: Option<&BTreeMap<String, String>>,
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
            .header("Content-Type", "application/json")
            .json(body);
        let trimmed_key = api_key.trim();
        if !trimmed_key.is_empty() {
            req = req
                .header("x-goog-api-key", trimmed_key)
                .bearer_auth(trimmed_key);
        }
        req = super::apply_session_affinity(req, session_id);
        req = super::apply_extra_headers(req, extra_headers);
        let was_capped = tls12_probe || jeikcode_config::tls::should_cap_url(url);
        match super::retry::send_with_ttfb(req, open_timeout).await {
            super::retry::OpenSend::Timeout => {
                if attempt < policy.max_attempts {
                    let wait = retry::compute_backoff(attempt, policy);
                    super::record_provider_open_retry(
                        Some(session_id),
                        "gemini",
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
                return Err(super::retry::ttfb_timeout_error(open_timeout));
            }
            super::retry::OpenSend::Transport(e) => {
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
                return Err(ProviderError {
                    retryable: retry::is_retryable_reqwest_error(&e),
                    message: format!("gemini request failed: {}", retry::err_chain(&e)),
                    ..Default::default()
                });
            }
            super::retry::OpenSend::Response(resp) => {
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
                            "gemini",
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
                    let structured = super::extract_provider_error_code(&text);
                    return Err(ProviderError {
                        retryable: retry::is_retryable_status(code),
                        resumable: false,
                        message: super::friendly_http_error(code, &detail),
                        http_status: Some(code),
                        code: structured,
                        retry_after_secs,
                    });
                }
                return Ok(resp);
            }
        }
    }
}

pub(crate) fn stream_endpoint_url(base_url: &str, model: &str) -> String {
    let base = normalize_gemini_base(base_url);
    let model = model.trim().strip_prefix("models/").unwrap_or(model.trim());
    if base.contains(":streamGenerateContent") || base.contains(":generateContent") {
        if base.contains("alt=sse") {
            return base;
        }
        return if base.contains('?') {
            format!("{base}&alt=sse")
        } else {
            format!("{base}?alt=sse")
        };
    }
    format!("{base}/models/{model}:streamGenerateContent?alt=sse")
}

fn normalize_gemini_base(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    if b.is_empty() {
        return DEFAULT_BASE.to_string();
    }
    if b.contains("/models/")
        || b.contains(":streamGenerateContent")
        || b.contains(":generateContent")
        || jeikcode_config::config::provider_preset::ends_with_api_version(b)
    {
        return b.to_string();
    }
    format!("{b}/v1beta")
}

pub fn model_supports_thinking(model: &str) -> bool {
    jeikcode_config::config::provider::gemini_defaults_thinking(model)
}

fn thinking_is_on(cfg: &GeminiConfig, options: &ChatOptions) -> bool {
    if cfg.thinking_enabled == Some(false) {
        return false;
    }
    if cfg.thinking_budget == Some(0) {
        return false;
    }
    if options.reasoning_effort.as_ref().is_some_and(|e| {
        matches!(e, ReasoningEffort::Off)
            || e.as_str().eq_ignore_ascii_case("off")
            || e.as_str().eq_ignore_ascii_case("none")
            || e.as_str().eq_ignore_ascii_case("disabled")
            || e.as_str() == "0"
    }) {
        return false;
    }
    if cfg.thinking_enabled == Some(true) {
        return true;
    }
    if cfg.thinking_budget.is_some_and(|b| b > 0) {
        return true;
    }
    if cfg.reasoning_model == Some(false) && options.reasoning_effort.is_none() {
        return false;
    }
    if cfg.reasoning_model == Some(true) || options.reasoning_effort.is_some() {
        return true;
    }
    model_supports_thinking(&cfg.model)
}

fn thinking_level_for(effort: &ReasoningEffort) -> String {
    match effort {
        ReasoningEffort::Off => "LOW".to_string(),
        ReasoningEffort::Minimal => "MINIMAL".to_string(),
        ReasoningEffort::Low => "LOW".to_string(),
        ReasoningEffort::Medium => "MEDIUM".to_string(),
        ReasoningEffort::High => "HIGH".to_string(),
        ReasoningEffort::XHigh => "XHIGH".to_string(),
        ReasoningEffort::Max => "MAX".to_string(),
        ReasoningEffort::Custom(s) => s.to_ascii_uppercase(),
    }
}

fn max_output_tokens(cfg: &GeminiConfig, options: &ChatOptions) -> u32 {
    options.max_tokens.or(cfg.max_tokens).unwrap_or(65536)
}

pub(crate) fn thinking_config_value(cfg: &GeminiConfig, options: &ChatOptions) -> Value {
    let mut obj = Map::new();
    if !thinking_is_on(cfg, options) {
        obj.insert("includeThoughts".into(), json!(false));
        if jeikcode_config::config::provider::gemini_major_version(&cfg.model)
            .is_some_and(|v| v >= 3)
        {
            obj.insert("thinkingLevel".into(), json!("LOW"));
        } else {
            obj.insert("thinkingBudget".into(), json!(0));
        }
        return Value::Object(obj);
    }
    obj.insert("includeThoughts".into(), json!(true));

    let family = super::thinking::gemini_family(&cfg.model);

    // Explicit thinking_budget always takes precedence over thinkingLevel so
    // the two mutually-exclusive control surfaces never mix.
    if cfg.thinking_budget.is_some() || matches!(family, super::thinking::ThinkingFamily::Gemini25)
    {
        let budget_family = if matches!(family, super::thinking::ThinkingFamily::Gemini25) {
            super::thinking::ThinkingFamily::Gemini25
        } else {
            // Non-Gemini-2.5 models with an explicit budget: preserve answer-room
            // clamping without imposing Gemini 2.5's 32K ceiling.
            super::thinking::ThinkingFamily::OpenAiChat
        };
        match super::thinking::resolve_budget(
            budget_family,
            cfg.thinking_budget,
            options.reasoning_effort.as_ref(),
            max_output_tokens(cfg, options),
        ) {
            Some(plan) => {
                obj.insert("thinkingBudget".into(), json!(plan.tokens));
            }
            None => {
                // Not enough output room for a legal budget + answer: disable
                // thinking for this request rather than emit an invalid value.
                obj.insert("thinkingBudget".into(), json!(0));
                obj.insert("includeThoughts".into(), json!(false));
            }
        }
        return Value::Object(obj);
    }

    // Default strategy: send thinkingLevel without thinkingBudget.
    let level = options
        .reasoning_effort
        .as_ref()
        .map(thinking_level_for)
        .unwrap_or_else(|| "HIGH".to_string());
    obj.insert("thinkingLevel".into(), json!(level));
    Value::Object(obj)
}

#[cfg(test)]
fn build_request_body(
    cfg: &GeminiConfig,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    policy: ReasoningPolicy,
) -> Value {
    let scope = gemini_provider_scope(cfg);
    build_request_body_full(
        cfg,
        messages,
        tools,
        options,
        policy,
        &scope,
        omits_function_call_ids(&cfg.model),
        ToolSignatureBypassMode::None,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_request_body_full(
    cfg: &GeminiConfig,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    policy: ReasoningPolicy,
    target_scope: &str,
    omit_call_ids: bool,
    bypass_mode: ToolSignatureBypassMode,
    omit_thinking_config: bool,
    thinking_level_override: Option<&str>,
) -> Value {
    let echo = matches!(policy, ReasoningPolicy::Include);
    let (system_blocks, contents) = format_contents_full(
        messages,
        echo,
        cfg.supports_vision,
        target_scope,
        omit_call_ids,
        bypass_mode,
    );
    let mut body = Map::new();
    body.insert("contents".into(), json!(contents));
    if !system_blocks.is_empty() {
        let parts: Vec<Value> = system_blocks
            .into_iter()
            .map(|text| json!({ "text": text }))
            .collect();
        body.insert("systemInstruction".into(), json!({ "parts": parts }));
    }
    let mut gen = Map::new();
    let max_tokens = max_output_tokens(cfg, options);
    gen.insert("maxOutputTokens".into(), json!(max_tokens));
    if cfg.send_sampling_params != Some(false) {
        if let Some(t) = options.temperature {
            gen.insert("temperature".into(), json!(t));
        }
    }
    if !omit_thinking_config
        && (model_supports_thinking(&cfg.model)
            || cfg.thinking_enabled.is_some()
            || cfg.reasoning_model == Some(true)
            || options.reasoning_effort.is_some()
            || thinking_level_override.is_some())
    {
        if let Some(level) = thinking_level_override {
            gen.insert(
                "thinkingConfig".into(),
                json!({ "includeThoughts": true, "thinkingLevel": level }),
            );
        } else {
            gen.insert("thinkingConfig".into(), thinking_config_value(cfg, options));
        }
    }
    body.insert("generationConfig".into(), Value::Object(gen));

    if !tools.is_empty() {
        let schema_family =
            super::tool_schema::SchemaFamily::from_config(cfg.tool_schema_sanitizer.as_deref())
                .unwrap_or(super::tool_schema::SchemaFamily::Gemini);
        let decls: Vec<Value> = tools
            .iter()
            .map(|td| {
                json!({
                    "name": td.name,
                    "description": td.description,
                    "parametersJsonSchema": super::tool_schema::project(
                        super::sanitize_schema_for_wire(&td.parameters),
                        schema_family,
                    ),
                })
            })
            .collect();
        body.insert("tools".into(), json!([{ "functionDeclarations": decls }]));
        let mut fcc = Map::new();
        match &options.tool_choice {
            ToolChoice::None => {
                fcc.insert("mode".into(), json!("NONE"));
            }
            ToolChoice::Required => {
                fcc.insert("mode".into(), json!("ANY"));
            }
            ToolChoice::Specific(name) => {
                fcc.insert("mode".into(), json!("ANY"));
                fcc.insert("allowedFunctionNames".into(), json!([name]));
            }
            ToolChoice::Auto => {
                fcc.insert("mode".into(), json!("AUTO"));
            }
        }
        body.insert("toolConfig".into(), json!({ "functionCallingConfig": fcc }));
    }
    let mut val = Value::Object(body);
    super::merge_extra_body(&mut val, cfg.extra_body.as_ref());
    val
}

#[cfg(test)]
fn format_contents(
    messages: &[Message],
    echo_thinking: bool,
    vision: bool,
) -> (Vec<String>, Vec<Value>) {
    format_contents_full(
        messages,
        echo_thinking,
        vision,
        "gemini:default::gemini-3-flash",
        false,
        ToolSignatureBypassMode::None,
    )
}

fn format_contents_full(
    messages: &[Message],
    echo_thinking: bool,
    vision: bool,
    target_scope: &str,
    omit_call_ids: bool,
    bypass_mode: ToolSignatureBypassMode,
) -> (Vec<String>, Vec<Value>) {
    let mut system_blocks = Vec::new();
    let mut contents = Vec::new();
    let mut seen_non_system = false;
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        match m.role {
            Role::System => {
                if !m.text.trim().is_empty() {
                    if !seen_non_system {
                        system_blocks.push(m.text.clone());
                    } else {
                        // 对话中途的 System 保序下沉为 `<system-update>` user 轮，
                        // 既不破坏前序 Prompt Cache，也不会与前面的 functionResponse 轮强并。
                        contents.push(json!({
                            "role": "user",
                            "parts": [{ "text": super::wrap_system_update(&m.text) }],
                        }));
                    }
                }
                i += 1;
            }
            Role::User => {
                seen_non_system = true;
                contents.push(json!({
                    "role": "user",
                    "parts": user_parts(m, vision),
                }));
                i += 1;
            }
            Role::Assistant => {
                if m.text.is_empty() && m.tool_calls.is_empty() {
                    i += 1;
                    continue;
                }
                seen_non_system = true;
                let parts = model_parts(m, echo_thinking, target_scope, omit_call_ids, bypass_mode);
                if !parts.is_empty() {
                    contents.push(json!({
                        "role": "model",
                        "parts": parts,
                    }));
                }
                i += 1;
            }
            Role::Tool => {
                seen_non_system = true;
                let mut parts = Vec::new();
                while i < messages.len() && messages[i].role == Role::Tool {
                    let name = tool_name_for(messages, i);
                    parts.push(function_response_part(&messages[i], &name, omit_call_ids));
                    i += 1;
                }
                contents.push(json!({ "role": "user", "parts": parts }));
            }
        }
    }
    let contents = merge_consecutive_user(contents);
    (system_blocks, contents)
}

fn turn_has_function_response(item: &Value) -> bool {
    item.get("parts")
        .and_then(Value::as_array)
        .is_some_and(|parts| parts.iter().any(|p| p.get("functionResponse").is_some()))
}

/// Merge consecutive `role:"user"` wire entries into ONE with concatenated discrete parts.
/// 关键约束：包含 `functionResponse` 的 `user` 轮只能与同为 `functionResponse` 的 `user` 轮合并，
/// 绝不能与普通用户文本或 `<system-update>` 强并，否则 Gemini API 返回 400。
fn merge_consecutive_user(contents: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(contents.len());
    for item in contents {
        let is_user = item.get("role").and_then(Value::as_str) == Some("user");
        let prev_can_merge = out.last().is_some_and(|p| {
            p.get("role").and_then(Value::as_str) == Some("user")
                && turn_has_function_response(p) == turn_has_function_response(&item)
        });
        if is_user && prev_can_merge {
            let last = out.last_mut().unwrap();
            let mut last_parts = last
                .get("parts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let item_parts = item
                .get("parts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            if last_parts.len() == 1
                && last_parts[0].get("text").and_then(Value::as_str) == Some("")
                && !item_parts.is_empty()
            {
                last_parts.clear();
            }
            if !(item_parts.len() == 1
                && item_parts[0].get("text").and_then(Value::as_str) == Some("")
                && !last_parts.is_empty())
            {
                last_parts.extend(item_parts);
            }
            if last_parts.is_empty() {
                last_parts.push(json!({ "text": "" }));
            }
            last["parts"] = Value::Array(last_parts);
        } else {
            out.push(item);
        }
    }
    out
}

fn user_parts(m: &Message, vision: bool) -> Vec<Value> {
    let mut parts = Vec::new();
    let text = crate::reminder::unwrap_strong_reminders(&m.text);
    if !text.is_empty() {
        parts.push(json!({ "text": text }));
    }
    if vision {
        for img in &m.images {
            if img.data.is_empty() {
                continue;
            }
            parts.push(json!({
                "inlineData": {
                    "mimeType": img.media_type,
                    "data": img.data,
                }
            }));
        }
    }
    if parts.is_empty() {
        parts.push(json!({ "text": "" }));
    }
    parts
}

fn is_pure_signature_anchor(block: &jeikcode_kernel::message::ReasoningBlock) -> bool {
    block
        .raw_item
        .as_ref()
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|k| matches!(k, "text_signature" | "tool_signature" | "media_signature"))
}

fn model_parts(
    m: &Message,
    echo_thinking: bool,
    target_scope: &str,
    omit_call_ids: bool,
    bypass_mode: ToolSignatureBypassMode,
) -> Vec<Value> {
    let mut parts = Vec::new();
    let mut text_sig: Option<(bool, String)> = None;
    let mut tool_sigs_by_id: HashMap<String, String> = HashMap::new();
    let mut tool_sigs_by_index: HashMap<u32, String> = HashMap::new();
    let mut legacy_tool_sigs: VecDeque<String> = VecDeque::new();
    let mut legacy_first_tool_fallback_sig: Option<String> = None;
    let mut media_parts: Vec<Value> = Vec::new();
    let mut emitted_thought = false;

    if echo_thinking {
        for b in &m.reasoning_blocks {
            let is_same_gemini = b.provider.as_deref() == Some(target_scope)
                || b.provider.as_deref() == Some(LEGACY_GEMINI_PROVIDER);
            if is_same_gemini {
                if let Some(raw) = &b.raw_item {
                    let kind = raw.get("kind").and_then(Value::as_str).unwrap_or("");
                    let sig = raw
                        .get("signature")
                        .and_then(Value::as_str)
                        .or_else(|| b.opaque.as_deref())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    match kind {
                        "text_signature" => {
                            if let Some(sig) = sig {
                                let empty_text = raw
                                    .get("empty_text")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                text_sig = Some((empty_text, sig));
                            }
                            continue;
                        }
                        "tool_signature" => {
                            if let Some(sig) = sig {
                                if let Some(cid) = raw
                                    .get("tool_call_id")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                {
                                    tool_sigs_by_id.insert(cid.to_string(), sig.clone());
                                }
                                if let Some(idx) = raw.get("tool_index").and_then(Value::as_u64) {
                                    tool_sigs_by_index.insert(idx as u32, sig);
                                }
                            }
                            continue;
                        }
                        "media_signature" => {
                            if let Some(raw_part) = raw.get("raw_part") {
                                media_parts.push(raw_part.clone());
                            }
                            continue;
                        }
                        "thought" => {
                            if !b.text.is_empty() || sig.is_some() {
                                let mut part = Map::new();
                                part.insert("text".into(), json!(b.text));
                                part.insert("thought".into(), json!(true));
                                if let Some(sig) = sig {
                                    part.insert("thoughtSignature".into(), json!(sig));
                                }
                                parts.push(Value::Object(part));
                                emitted_thought = true;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                // 向后兼容旧版无 raw_item 的 Gemini 快照。
                let opaque = b.opaque.clone().unwrap_or_default();
                if b.text.is_empty() {
                    if !opaque.is_empty() {
                        legacy_tool_sigs.push_back(opaque);
                    }
                    continue;
                }
                let mut part = Map::new();
                part.insert("text".into(), json!(b.text));
                part.insert("thought".into(), json!(true));
                if !opaque.is_empty() {
                    part.insert("thoughtSignature".into(), json!(opaque));
                    legacy_first_tool_fallback_sig = Some(opaque);
                }
                parts.push(Value::Object(part));
                emitted_thought = true;
            } else {
                // 跨来源思考块：跳过纯签名锚点与空文本块，仅转译真实可读思考（绝不附带外来签名）。
                if is_pure_signature_anchor(b) || b.text.is_empty() {
                    continue;
                }
                parts.push(json!({ "text": b.text, "thought": true }));
                emitted_thought = true;
            }
        }
        if !emitted_thought && m.reasoning_blocks.is_empty() {
            if let Some(text) = m.reasoning.as_deref().filter(|s| !s.is_empty()) {
                parts.push(json!({ "text": text, "thought": true }));
            }
        }
    }

    // 还原同源媒体签名部件（如生成图片携带的 thoughtSignature）。
    parts.extend(media_parts);

    // 还原可见正文，并在原锚点回填 text_signature（绝不张冠李戴贴回 thought:true）。
    if !m.text.is_empty() {
        let mut text_part = Map::new();
        text_part.insert("text".into(), json!(m.text));
        if let Some((false, sig)) = text_sig.as_ref() {
            text_part.insert("thoughtSignature".into(), json!(sig));
        }
        parts.push(Value::Object(text_part));
    }
    if let Some((empty_text, sig)) = text_sig {
        if empty_text || m.text.is_empty() {
            parts.push(json!({
                "text": "",
                "thoughtSignature": sig,
            }));
        }
    }

    // 还原 functionCall：严格按 tool_call_id / tool_index 精确附着，绝不群发广播给并发调用！
    let mut resolved_tool_sigs: Vec<Option<String>> = Vec::with_capacity(m.tool_calls.len());
    for (idx, tc) in m.tool_calls.iter().enumerate() {
        let sig = tool_sigs_by_id
            .remove(&tc.id)
            .or_else(|| tool_sigs_by_index.remove(&(idx as u32)))
            .or_else(|| legacy_tool_sigs.pop_front())
            .or_else(|| {
                if idx == 0 {
                    legacy_first_tool_fallback_sig.take()
                } else {
                    None
                }
            });
        resolved_tool_sigs.push(sig);
    }

    // 仅当本轮工具全部无原生签名且启用了跨协议哨兵模式时，在首个 functionCall 附着哨兵。
    let any_native_tool_sig = resolved_tool_sigs.iter().any(Option::is_some);
    let bypass_sentinel = match bypass_mode {
        ToolSignatureBypassMode::None => None,
        ToolSignatureBypassMode::Base64Sentinel => Some(GEMINI_THOUGHT_SIG_SENTINEL_BASE64),
        ToolSignatureBypassMode::PlainSentinel => Some(GEMINI_THOUGHT_SIG_SENTINEL_PLAIN),
    };

    for (idx, tc) in m.tool_calls.iter().enumerate() {
        let args: Value = serde_json::from_str(tc.arguments.trim())
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let mut part = Map::new();
        let mut fc = Map::new();
        fc.insert("name".into(), json!(tc.name));
        fc.insert("args".into(), args);
        if !omit_call_ids && !tc.id.is_empty() {
            fc.insert("id".into(), json!(tc.id));
        }
        part.insert("functionCall".into(), Value::Object(fc));
        if let Some(sig) = resolved_tool_sigs[idx].as_deref().filter(|s| !s.is_empty()) {
            part.insert("thoughtSignature".into(), json!(sig));
        } else if idx == 0 && !any_native_tool_sig {
            if let Some(sentinel) = bypass_sentinel {
                part.insert("thoughtSignature".into(), json!(sentinel));
            }
        }
        parts.push(Value::Object(part));
    }
    parts
}

fn tool_name_for(messages: &[Message], idx: usize) -> String {
    let id = messages[idx].tool_call_id.as_deref().unwrap_or("");
    for m in messages[..idx].iter().rev() {
        if m.role == Role::Assistant {
            if let Some(tc) = m.tool_calls.iter().find(|tc| tc.id == id) {
                return tc.name.clone();
            }
        }
    }
    "unknown".into()
}

fn function_response_part(m: &Message, name: &str, omit_call_ids: bool) -> Value {
    let model_text = super::normalize_tool_result_text_for_wire(&m.text);
    let response: Value = serde_json::from_str(model_text.trim())
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "result": model_text }));
    let mut fr = Map::new();
    fr.insert("name".into(), json!(name));
    fr.insert("response".into(), response);
    if !omit_call_ids {
        if let Some(id) = m.tool_call_id.as_deref().filter(|s| !s.is_empty()) {
            fr.insert("id".into(), json!(id));
        }
    }
    json!({ "functionResponse": fr })
}

struct GeminiSseDecoder {
    provider_scope: String,
    buf: Vec<u8>,
    truncated: bool,
    done: bool,
    emitted_id: bool,
    emitted_model: bool,
    last_usage: Option<TokenUsage>,
    tool_index: u32,
    /// 记录本次响应流内已分配/见过的 tool_call_id，防供应商重复 ID 碰撞。
    seen_call_ids: HashSet<String>,
    continuation_token: Option<String>,
    seen_continuation_finish: bool,
}

impl Default for GeminiSseDecoder {
    fn default() -> Self {
        Self::with_scope("gemini:default::gemini-3-flash".to_string())
    }
}

impl GeminiSseDecoder {
    fn with_scope(provider_scope: String) -> Self {
        Self {
            provider_scope,
            buf: Vec::new(),
            truncated: false,
            done: false,
            emitted_id: false,
            emitted_model: false,
            last_usage: None,
            tool_index: 0,
            seen_call_ids: HashSet::new(),
            continuation_token: None,
            seen_continuation_finish: false,
        }
    }

    fn take_continuation_token(&mut self) -> Option<String> {
        if self.seen_continuation_finish || self.continuation_token.is_some() {
            self.seen_continuation_finish = false;
            self.continuation_token.take()
        } else {
            None
        }
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<StreamEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            let Some(pos) = self.buf.iter().position(|&b| b == b'\n') else {
                break;
            };
            let mut line = self.buf.drain(..=pos).collect::<Vec<_>>();
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.is_empty() {
                continue;
            }
            let Ok(s) = std::str::from_utf8(&line) else {
                out.push(StreamEvent::Malformed);
                continue;
            };
            let s = s.trim();
            if s.is_empty() || s.starts_with(':') {
                continue;
            }
            let payload = s.strip_prefix("data:").map(str::trim).unwrap_or(s);
            if payload == "[DONE]" || super::is_sse_keepalive_or_null(payload) {
                continue;
            }
            match serde_json::from_str::<Value>(payload) {
                Ok(Value::Array(items)) => {
                    for item in items {
                        out.extend(self.ingest_chunk(&item));
                    }
                }
                Ok(v) => out.extend(self.ingest_chunk(&v)),
                Err(_) => out.push(StreamEvent::Malformed),
            }
        }
        out
    }

    fn ingest_chunk(&mut self, v: &Value) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.emitted_id {
            if let Some(id) = v.get("responseId").and_then(Value::as_str) {
                self.emitted_id = true;
                out.push(StreamEvent::ResponseId(id.to_string()));
            }
        }
        if !self.emitted_model {
            if let Some(model) = v.get("modelVersion").and_then(Value::as_str) {
                self.emitted_model = true;
                out.push(StreamEvent::ResponseModel(model.to_string()));
            }
        }
        if let Some(err) = v.get("error") {
            let envelope = json!({"error": err});
            let detail = super::extract_http_error_detail(&envelope.to_string());
            let code = super::extract_provider_error_code_from_value(&envelope);
            let message = if detail.is_empty() {
                "gemini stream error".to_string()
            } else {
                detail
            };
            out.push(StreamEvent::Error(super::build_stream_json_error(
                &envelope, message, code,
            )));
            self.done = true;
            return out;
        }
        if let Some(token) = v
            .get("continuationToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.continuation_token = Some(token.to_string());
        }
        if let Some(usage) = v.get("usageMetadata") {
            self.last_usage = Some(parse_usage(usage));
        }
        if let Some(cands) = v.get("candidates").and_then(Value::as_array) {
            if let Some(c) = cands.first() {
                if let Some(token) = c
                    .get("continuationToken")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.continuation_token = Some(token.to_string());
                }
                if let Some(parts) = c
                    .get("content")
                    .and_then(|content| content.get("parts"))
                    .and_then(Value::as_array)
                {
                    for part in parts {
                        out.extend(self.ingest_part(part));
                    }
                }
                if let Some(reason) = c.get("finishReason").and_then(Value::as_str) {
                    let finish_msg = c
                        .get("finishMessage")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    match reason {
                        "STOP" | "FINISH_REASON_UNSPECIFIED" | "" => {}
                        "MAX_TOKENS" => self.truncated = true,
                        "CONTINUATION" => {
                            self.seen_continuation_finish = true;
                        }
                        // 对齐 OpenCode：格式畸形工具/响应归为可重试流错，由内核无缝重发。
                        "MALFORMED_FUNCTION_CALL"
                        | "UNEXPECTED_TOOL_CALL"
                        | "MALFORMED_RESPONSE" => {
                            let detail = finish_msg
                                .map(|m| format!("gemini stream aborted ({reason}): {m}"))
                                .unwrap_or_else(|| format!("gemini stream aborted ({reason})"));
                            out.push(StreamEvent::Error(ProviderError {
                                retryable: true,
                                message: detail,
                                code: Some(reason.to_string()),
                                ..Default::default()
                            }));
                            self.done = true;
                        }
                        // 策略拦截或硬性协议终止：绝不静默当正常 Done 吞掉。
                        "MISSING_THOUGHT_SIGNATURE"
                        | "TOO_MANY_TOOL_CALLS"
                        | "NO_IMAGE"
                        | "RECITATION"
                        | "SAFETY"
                        | "BLOCKLIST"
                        | "PROHIBITED_CONTENT"
                        | "SPII"
                        | "MODEL_ARMOR"
                        | "IMAGE_SAFETY"
                        | "IMAGE_PROHIBITED_CONTENT"
                        | "IMAGE_RECITATION"
                        | "LANGUAGE" => {
                            let detail = finish_msg
                                .map(|m| {
                                    format!("gemini blocked or failed response ({reason}): {m}")
                                })
                                .unwrap_or_else(|| {
                                    format!("gemini blocked or failed response ({reason})")
                                });
                            out.push(StreamEvent::Error(ProviderError {
                                retryable: false,
                                message: detail,
                                code: Some(reason.to_string()),
                                ..Default::default()
                            }));
                            self.done = true;
                        }
                        _ => {}
                    }
                    if reason != "FINISH_REASON_UNSPECIFIED"
                        && reason != "CONTINUATION"
                        && !reason.is_empty()
                    {
                        self.done = true;
                    }
                }
            }
        }
        if let Some(fb) = v.get("promptFeedback") {
            if let Some(reason) = fb.get("blockReason").and_then(Value::as_str) {
                if reason != "BLOCK_REASON_UNSPECIFIED" && !reason.is_empty() {
                    let extra = fb
                        .get("blockReasonMessage")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let message = match extra {
                        Some(m) => format!("gemini blocked the prompt ({reason}): {m}"),
                        None => format!("gemini blocked the prompt ({reason})"),
                    };
                    out.push(StreamEvent::Error(ProviderError {
                        retryable: false,
                        message,
                        code: Some(reason.to_string()),
                        ..Default::default()
                    }));
                    self.done = true;
                }
            }
        }
        out
    }

    fn ingest_part(&mut self, part: &Value) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        let thought = part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let sig = part
            .get("thoughtSignature")
            .or_else(|| part.get("thought_signature"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());

        if let Some(fc) = part.get("functionCall") {
            let index = self.tool_index;
            self.tool_index += 1;
            let name = fc.get("name").and_then(Value::as_str).unwrap_or("unknown");
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            let upstream_id = fc
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            // 缺省 `fc.id` 或流内重复 ID 时生成跨请求全局唯一随机 ID，彻底根除多轮 `gemini_call_0` 撞车。
            let id = match upstream_id {
                Some(raw) if !self.seen_call_ids.contains(raw) => raw.to_string(),
                _ => super::generate_random_call_id("gemini_call"),
            };
            self.seen_call_ids.insert(id.clone());
            let arguments = if args.is_object() {
                args.to_string()
            } else {
                "{}".into()
            };
            out.push(StreamEvent::ToolCallDelta {
                index,
                id: Some(id.clone()),
                name: Some(name.to_string()),
                arguments: arguments.clone(),
            });
            out.push(StreamEvent::ToolCall(ToolCall {
                id: id.clone(),
                name: name.to_string(),
                arguments,
            }));
            if let Some(opaque) = sig {
                out.push(StreamEvent::ReasoningItem {
                    text: None,
                    opaque: Some(opaque.to_string()),
                    provider: self.provider_scope.clone(),
                    id: None,
                    raw_item: Some(json!({
                        "protocol": "gemini",
                        "kind": "tool_signature",
                        "tool_call_id": id,
                        "tool_index": index,
                        "signature": opaque,
                    })),
                });
            }
            return out;
        }

        if part.get("inlineData").is_some() {
            if let Some(opaque) = sig {
                out.push(StreamEvent::ReasoningItem {
                    text: None,
                    opaque: Some(opaque.to_string()),
                    provider: self.provider_scope.clone(),
                    id: None,
                    raw_item: Some(json!({
                        "protocol": "gemini",
                        "kind": "media_signature",
                        "signature": opaque,
                        "raw_part": part,
                    })),
                });
            }
            return out;
        }

        if let Some(text) = part.get("text").and_then(Value::as_str) {
            if thought {
                if !text.is_empty() {
                    out.push(StreamEvent::Reasoning(text.to_string()));
                }
                if let Some(opaque) = sig {
                    out.push(StreamEvent::ReasoningItem {
                        text: (!text.is_empty()).then(|| text.to_string()),
                        opaque: Some(opaque.to_string()),
                        provider: self.provider_scope.clone(),
                        id: None,
                        raw_item: Some(json!({
                            "protocol": "gemini",
                            "kind": "thought",
                            "signature": opaque,
                        })),
                    });
                }
            } else {
                if !text.is_empty() {
                    out.push(StreamEvent::TextDelta(text.to_string()));
                }
                if let Some(opaque) = sig {
                    out.push(StreamEvent::ReasoningItem {
                        text: None,
                        opaque: Some(opaque.to_string()),
                        provider: self.provider_scope.clone(),
                        id: None,
                        raw_item: Some(json!({
                            "protocol": "gemini",
                            "kind": "text_signature",
                            "empty_text": text.is_empty(),
                            "signature": opaque,
                        })),
                    });
                }
            }
            return out;
        }

        // 兜底：若某个 part 仅携带 thoughtSignature 而无 text/functionCall/inlineData，记作空正文锚点。
        if let Some(opaque) = sig {
            out.push(StreamEvent::ReasoningItem {
                text: None,
                opaque: Some(opaque.to_string()),
                provider: self.provider_scope.clone(),
                id: None,
                raw_item: Some(json!({
                    "protocol": "gemini",
                    "kind": "text_signature",
                    "empty_text": true,
                    "signature": opaque,
                })),
            });
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if let Some(u) = self.last_usage.take() {
            out.push(StreamEvent::Usage(u));
        }
        out.push(StreamEvent::Done {
            truncated: self.truncated,
        });
        out
    }
}

fn parse_usage(u: &Value) -> TokenUsage {
    let prompt = u
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let candidates = u
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let thoughts = u
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let cached = u
        .get("cachedContentTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    TokenUsage {
        prompt,
        completion: candidates.saturating_add(thoughts),
        cached,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::ReasoningBlock;

    fn cfg(model: &str) -> GeminiConfig {
        GeminiConfig::new("k", DEFAULT_BASE, model)
    }

    #[test]
    fn official_stream_url_appends_model_and_sse() {
        assert_eq!(
            stream_endpoint_url(DEFAULT_BASE, "gemini-2.5-flash"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            stream_endpoint_url("https://generativelanguage.googleapis.com", "gemini-3-flash"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-3-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            stream_endpoint_url("http://127.0.0.1:3425/v3", "gemini-3-flash"),
            "http://127.0.0.1:3425/v3/models/gemini-3-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            stream_endpoint_url(
                "https://generativelanguage.googleapis.com/v1alpha",
                "gemini-3-flash"
            ),
            "https://generativelanguage.googleapis.com/v1alpha/models/gemini-3-flash:streamGenerateContent?alt=sse"
        );
        assert_eq!(
            stream_endpoint_url("https://v2.example.com", "gemini-3-flash"),
            "https://v2.example.com/v1beta/models/gemini-3-flash:streamGenerateContent?alt=sse"
        );
    }

    #[test]
    fn thinking_off_sends_budget_zero_on_2_5() {
        let mut c = cfg("gemini-2.5-flash");
        c.thinking_enabled = Some(false);
        let v = thinking_config_value(&c, &ChatOptions::default());
        assert_eq!(v["includeThoughts"], json!(false));
        assert_eq!(v["thinkingBudget"], json!(0));
        assert!(v.get("thinkingLevel").is_none());
    }

    #[test]
    fn thinking_off_sends_low_on_gemini_3_plus() {
        let mut c = cfg("gemini-3.1-pro");
        c.thinking_enabled = Some(false);
        let v = thinking_config_value(&c, &ChatOptions::default());
        assert_eq!(v["thinkingLevel"], json!("LOW"));
        assert_eq!(v["includeThoughts"], json!(false));
        assert!(v.get("thinkingBudget").is_none());
    }

    #[test]
    fn effort_maps_to_thinking_level_on_gemini_3() {
        let c = cfg("gemini-3-flash");
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Minimal);
        let v_min = thinking_config_value(&c, &opts);
        assert_eq!(v_min["thinkingLevel"], json!("MINIMAL"));
        assert_eq!(v_min["includeThoughts"], json!(true));
        assert!(v_min.get("thinkingBudget").is_none());

        opts.reasoning_effort = Some(ReasoningEffort::Low);
        let v = thinking_config_value(&c, &opts);
        assert_eq!(v["thinkingLevel"], json!("LOW"));
        assert_eq!(v["includeThoughts"], json!(true));
        assert!(v.get("thinkingBudget").is_none());
    }

    #[test]
    fn non_gemini_model_defaults_to_thinking_level_and_honors_explicit_budget() {
        let mut c = cfg("openkodo/deepseek-v4.1-flash-1017");
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Max);
        let v = thinking_config_value(&c, &opts);
        assert_eq!(v["thinkingLevel"], json!("MAX"));
        assert_eq!(v["includeThoughts"], json!(true));
        assert!(v.get("thinkingBudget").is_none());

        opts.reasoning_effort = Some(ReasoningEffort::XHigh);
        let v_xhigh = thinking_config_value(&c, &opts);
        assert_eq!(v_xhigh["thinkingLevel"], json!("XHIGH"));

        c.thinking_budget = Some(65536);
        opts.max_tokens = Some(131072);
        let v_budget = thinking_config_value(&c, &opts);
        assert_eq!(v_budget["thinkingBudget"], json!(65536));
        assert_eq!(v_budget["includeThoughts"], json!(true));
        assert!(v_budget.get("thinkingLevel").is_none());
    }

    #[test]
    fn effort_maps_to_budget_on_gemini_2_5() {
        let c = cfg("gemini-2.5-pro");
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::High);
        let v = thinking_config_value(&c, &opts);
        assert_eq!(v["thinkingBudget"], json!(16384));
        assert_eq!(v["includeThoughts"], json!(true));

        // Gemini 2.5 is budget-only: thinkingLevel must never ride alongside.
        assert!(v.get("thinkingLevel").is_none());

        // Test maxOutputTokens default 65536 (no thinking-driven expansion).
        let body_default = build_request_body(
            &c,
            &[Message::user("hi")],
            &[],
            &opts,
            ReasoningPolicy::Include,
        );
        assert_eq!(
            body_default["generationConfig"]["maxOutputTokens"],
            json!(65536)
        );

        // Explicit max_tokens 8192 stays 8192; the thinking budget shrinks to
        // leave MIN_ANSWER_TOKENS (1024): 8192 - 1024.
        opts.max_tokens = Some(8192);
        let body_expanded = build_request_body(
            &c,
            &[Message::user("hi")],
            &[],
            &opts,
            ReasoningPolicy::Include,
        );
        assert_eq!(
            body_expanded["generationConfig"]["maxOutputTokens"],
            json!(8192)
        );
        assert_eq!(
            body_expanded["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            json!(7168)
        );
    }

    #[test]
    fn body_includes_system_tools_and_thought_roundtrip() {
        let c = cfg("gemini-3-flash");
        let mut assistant = Message::assistant(
            "ok",
            vec![ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: r#"{"path":"a.rs"}"#.into(),
            }],
        );
        assistant.reasoning_blocks = vec![ReasoningBlock {
            text: "plan".into(),
            opaque: Some("sig-1".into()),
            provider: Some(LEGACY_GEMINI_PROVIDER.into()),
            id: None,
            raw_item: None,
            rejected_for: vec![],
        }];
        let msgs = vec![
            Message::system("be concise"),
            Message::user("hi"),
            assistant,
            Message::tool_result("c1", r#"{"ok":true}"#, false),
        ];
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "read".into(),
            parameters: json!({"type":"object"}),
        }];
        let body = build_request_body(
            &c,
            &msgs,
            &tools,
            &ChatOptions::default(),
            ReasoningPolicy::Include,
        );
        assert_eq!(
            body["systemInstruction"]["parts"][0]["text"],
            json!("be concise")
        );
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents[1]["role"], json!("model"));
        assert_eq!(contents[1]["parts"][0]["thought"], json!(true));
        assert_eq!(contents[1]["parts"][0]["thoughtSignature"], json!("sig-1"));
        assert_eq!(contents[1]["parts"][1]["text"], json!("ok"));
        assert_eq!(
            contents[1]["parts"][2]["functionCall"]["name"],
            json!("read")
        );
        assert_eq!(contents[1]["parts"][2]["thoughtSignature"], json!("sig-1"));
        assert_eq!(contents[2]["role"], json!("user"));
        assert_eq!(
            contents[2]["parts"][0]["functionResponse"]["name"],
            json!("read")
        );
        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["name"],
            json!("read")
        );
    }

    #[test]
    fn gemini_tools_use_parameters_json_schema_and_normalize_dialect() {
        let c = cfg("gemini-3-flash");
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "d".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pair": {
                        "type": "array",
                        "items": [{ "type": "string" }, { "type": "number" }]
                    }
                }
            }),
        }];
        let body = build_request_body(
            &c,
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        let declaration = &body["tools"][0]["functionDeclarations"][0];
        assert!(
            declaration.get("parameters").is_none(),
            "Gemini must use parametersJsonSchema, not the OpenAPI-subset parameters field"
        );
        assert_eq!(declaration["parametersJsonSchema"]["type"], "object");
        assert_eq!(
            declaration["parametersJsonSchema"]["properties"]["pair"]["prefixItems"],
            json!([{ "type": "string" }, { "type": "number" }])
        );
        assert!(
            declaration["parametersJsonSchema"]["properties"]["pair"]
                .get("items")
                .is_none(),
            "Draft-07 tuple items must be rewritten to prefixItems"
        );
    }

    #[test]
    fn system_messages_stay_as_separate_parts_and_project_instructions_stay_in_contents() {
        let c = cfg("gemini-3-flash");
        let msgs = vec![
            Message::system("<environment>env</environment>"),
            Message::system(
                "<workflow_and_execution_discipline>wf</workflow_and_execution_discipline>",
            ),
            Message::user("=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nagents"),
            Message::user("hello"),
        ];
        let body = build_request_body(
            &c,
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        let parts = body["systemInstruction"]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"], json!("<environment>env</environment>"));
        assert_eq!(
            parts[1]["text"],
            json!("<workflow_and_execution_discipline>wf</workflow_and_execution_discipline>")
        );

        let contents = body["contents"].as_array().unwrap();
        assert_eq!(
            contents.len(),
            1,
            "consecutive user messages must merge into a single user turn"
        );
        assert_eq!(contents[0]["role"], json!("user"));
        let user_parts = contents[0]["parts"].as_array().unwrap();
        assert_eq!(user_parts.len(), 2, "must preserve discrete parts");
        assert!(user_parts[0]["text"]
            .as_str()
            .unwrap()
            .contains("AUTHORITATIVE PROJECT INSTRUCTIONS"));
        assert_eq!(user_parts[1]["text"], json!("hello"));
    }

    #[test]
    fn test_instructions_memory_and_user_input_merge_as_discrete_parts() {
        let c = cfg("gemini-3-flash");
        let msgs = vec![
            Message::system("<environment>env</environment>"),
            Message::synthetic_user("<available_skills>skills</available_skills>"),
            Message::synthetic_user(
                "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nagents",
            ),
            Message::synthetic_user("=== MEMORY ===\n- prefers concise answers"),
            Message::user("how does auth work?"),
        ];
        let body = build_request_body(
            &c,
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(
            contents.len(),
            1,
            "all consecutive user blocks merge into one user entry"
        );
        assert_eq!(contents[0]["role"], json!("user"));
        let parts = contents[0]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 4, "preserves 4 discrete parts");
        assert_eq!(
            parts[0]["text"],
            json!("<available_skills>skills</available_skills>")
        );
        assert!(parts[1]["text"]
            .as_str()
            .unwrap()
            .contains("AUTHORITATIVE PROJECT INSTRUCTIONS"));
        assert_eq!(
            parts[2]["text"],
            json!("=== MEMORY ===\n- prefers concise answers")
        );
        assert_eq!(parts[3]["text"], json!("how does auth work?"));
    }

    #[test]
    fn lost_model_round_merges_users_while_a_real_reply_keeps_turns_alternating() {
        let c = cfg("gemini-3-flash");
        // Failed round (disconnect / provider error): nothing replayable was persisted for
        // the model, so the two user messages stay adjacent and fold into ONE user turn.
        let lost = vec![
            Message::user("first question"),
            Message::assistant("", vec![]),
            Message::user("retry"),
        ];
        let body = build_request_body(
            &c,
            &lost,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(
            contents.len(),
            1,
            "an empty model round must not break the user merge"
        );
        assert_eq!(contents[0]["role"], json!("user"));
        let parts = contents[0]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"], json!("first question"));
        assert_eq!(parts[1]["text"], json!("retry"));

        // Normal round: a real reply keeps user / model turns separate and alternating.
        let ok = vec![
            Message::user("first question"),
            Message::assistant("answer", vec![]),
            Message::user("follow up"),
        ];
        let body = build_request_body(
            &c,
            &ok,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 3);
        assert_eq!(contents[0]["role"], json!("user"));
        assert_eq!(contents[1]["role"], json!("model"));
        assert_eq!(contents[1]["parts"][0]["text"], json!("answer"));
        assert_eq!(contents[2]["role"], json!("user"));
    }

    #[test]
    fn reasoning_only_model_round_is_dropped_with_echo_thinking() {
        let c = cfg("gemini-3-flash");
        let mut lost = Message::assistant("", vec![]);
        lost.reasoning = Some("partial thinking".into());
        let msgs = vec![Message::user("first"), lost, Message::user("retry")];
        let body = build_request_body(
            &c,
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
        );
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(
            contents.len(),
            1,
            "thinking-only model turn must be dropped"
        );
        assert_eq!(contents[0]["role"], json!("user"));
    }

    #[test]
    fn decoder_emits_thought_text_signature_usage_and_done() {
        let mut d = GeminiSseDecoder::default();
        let chunk = concat!(
            "data: {\"responseId\":\"r1\",\"modelVersion\":\"gemini-2.5-flash\",",
            "\"candidates\":[{\"content\":{\"parts\":[",
            "{\"text\":\"hmm\",\"thought\":true,\"thoughtSignature\":\"abc\"},",
            "{\"text\":\"hi\"},",
            "{\"functionCall\":{\"name\":\"echo\",\"args\":{\"x\":1}}}",
            "]}}],",
            "\"usageMetadata\":{\"promptTokenCount\":10,\"candidatesTokenCount\":3,",
            "\"thoughtsTokenCount\":7,\"cachedContentTokenCount\":2}}\n"
        );
        let ev = d.feed(chunk.as_bytes());
        assert!(ev
            .iter()
            .any(|e| matches!(e, StreamEvent::ResponseId(id) if id == "r1")));
        assert!(ev
            .iter()
            .any(|e| matches!(e, StreamEvent::Reasoning(t) if t == "hmm")));
        assert!(ev.iter().any(|e| matches!(
            e,
            StreamEvent::ReasoningItem { opaque, provider, raw_item, .. }
                if opaque.as_deref() == Some("abc")
                    && provider.starts_with("gemini:")
                    && raw_item.as_ref().and_then(|v| v.get("kind")).and_then(Value::as_str) == Some("thought")
        )));
        assert!(ev
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "hi")));
        assert!(ev.iter().any(|e| matches!(
            e,
            StreamEvent::ToolCall(tc) if tc.name == "echo" && tc.arguments.contains("\"x\":1")
        )));
        let rest = d.finish();
        assert!(rest.iter().any(|e| matches!(
            e,
            StreamEvent::Usage(u) if u.prompt == 10 && u.completion == 10 && u.cached == 2
        )));
        assert!(rest
            .iter()
            .any(|e| matches!(e, StreamEvent::Done { truncated: false })));
    }

    #[test]
    fn gemini_3_plus_defaults_thinking_level_on() {
        for model in ["gemini-3-flash", "gemini-3.8-flash", "gemini-4-pro"] {
            let c = cfg(model);
            let v = thinking_config_value(&c, &ChatOptions::default());
            assert_eq!(v["includeThoughts"], json!(true), "{model}");
            assert_eq!(v["thinkingLevel"], json!("HIGH"), "{model}");
            assert!(v.get("thinkingBudget").is_none(), "{model}");
        }
    }

    #[test]
    fn non_thinking_models_omit_thinking_config() {
        let c = cfg("gemini-2.0-flash");
        let body = build_request_body(
            &c,
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Exclude,
        );
        assert!(body["generationConfig"].get("thinkingConfig").is_none());
    }

    #[test]
    fn reasoning_model_false_turns_thinking_off() {
        let mut c = cfg("gemini-2.5-flash");
        c.reasoning_model = Some(false);
        let v = thinking_config_value(&c, &ChatOptions::default());
        assert_eq!(v["includeThoughts"], json!(false));
        assert_eq!(v["thinkingBudget"], json!(0));
    }

    #[test]
    fn empty_thought_signatures_attach_fifo_to_function_calls() {
        let mut assistant = Message::assistant(
            "ok",
            vec![
                ToolCall {
                    id: "a".into(),
                    name: "t1".into(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "b".into(),
                    name: "t2".into(),
                    arguments: "{}".into(),
                },
            ],
        );
        assistant.reasoning_blocks = vec![
            ReasoningBlock {
                text: String::new(),
                opaque: Some("sig-a".into()),
                provider: Some(LEGACY_GEMINI_PROVIDER.into()),
                id: None,
                raw_item: None,
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: String::new(),
                opaque: Some("sig-b".into()),
                provider: Some(LEGACY_GEMINI_PROVIDER.into()),
                id: None,
                raw_item: None,
                rejected_for: vec![],
            },
        ];
        let (_sys, contents) = format_contents(&[assistant], true, false);
        let parts = contents[0]["parts"].as_array().unwrap();
        assert_eq!(parts[1]["thoughtSignature"], json!("sig-a"));
        assert_eq!(parts[2]["thoughtSignature"], json!("sig-b"));
    }

    #[test]
    fn decoder_marks_max_tokens_truncated() {
        let mut d = GeminiSseDecoder::default();
        let chunk = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hi\"}]},",
            "\"finishReason\":\"MAX_TOKENS\"}]}\n"
        );
        let _ = d.feed(chunk.as_bytes());
        let rest = d.finish();
        assert!(rest
            .iter()
            .any(|e| matches!(e, StreamEvent::Done { truncated: true })));
    }

    #[test]
    fn gemini_provider_defaults_to_include_reasoning_history() {
        let p = GeminiProvider::new(cfg("gemini-3-pro")).unwrap();
        assert!(!p.excludes_reasoning_history());
        assert!(p.supports_tool_signature_bypass_retry());
        assert!(p.provider_scope().starts_with("gemini:"));
    }

    #[test]
    fn text_anchor_and_parallel_tool_signatures_restore_at_exact_positions() {
        let c = cfg("gemini-3-pro");
        let scope = gemini_provider_scope(&c);

        // 场景 A：thought 在前、正文在后、正文带 thoughtSignature -> 必须回填在正文 part 上，而不是 thought part 上。
        let mut dec = GeminiSseDecoder::with_scope(scope.clone());
        let evs = dec.feed(
            b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"think\",\"thought\":true},{\"text\":\"answer\",\"thoughtSignature\":\"sig_text\"}]}}]}\n",
        );
        let text_sig_block = evs
            .iter()
            .find_map(|e| match e {
                StreamEvent::ReasoningItem {
                    opaque,
                    provider,
                    raw_item,
                    ..
                } => Some(ReasoningBlock {
                    text: String::new(),
                    opaque: opaque.clone(),
                    provider: Some(provider.clone()),
                    id: None,
                    raw_item: raw_item.clone(),
                    rejected_for: vec![],
                }),
                _ => None,
            })
            .expect("must capture text_signature anchor");

        let mut msg = Message::assistant("answer", vec![]);
        msg.reasoning_blocks = vec![
            ReasoningBlock {
                text: "think".into(),
                opaque: None,
                provider: Some(scope.clone()),
                id: None,
                raw_item: Some(json!({"protocol":"gemini","kind":"thought"})),
                rejected_for: vec![],
            },
            text_sig_block,
        ];
        let body = build_request_body(
            &c,
            &[Message::user("q"), msg],
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
        );
        let parts = body["contents"][1]["parts"].as_array().unwrap();
        assert_eq!(parts[0]["thought"], json!(true));
        assert!(
            parts[0].get("thoughtSignature").is_none(),
            "must not misattach text sig onto thought part"
        );
        assert_eq!(parts[1]["text"], json!("answer"));
        assert_eq!(parts[1]["thoughtSignature"], json!("sig_text"));

        // 场景 B：并行 functionCall 仅第一个携带原生签名 -> 绝不能群发复制给第二个 functionCall！
        let mut parallel = Message::assistant(
            "",
            vec![
                ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: "{}".into(),
                },
                ToolCall {
                    id: "c2".into(),
                    name: "grep".into(),
                    arguments: "{}".into(),
                },
            ],
        );
        parallel.reasoning_blocks = vec![ReasoningBlock {
            text: String::new(),
            opaque: Some("sig_first_only".into()),
            provider: Some(scope),
            id: None,
            raw_item: Some(json!({
                "protocol": "gemini",
                "kind": "tool_signature",
                "tool_call_id": "c1",
                "tool_index": 0,
                "signature": "sig_first_only",
            })),
            rejected_for: vec![],
        }];
        let p_body = build_request_body(
            &c,
            &[Message::user("q"), parallel],
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
        );
        let p_parts = p_body["contents"][1]["parts"].as_array().unwrap();
        assert_eq!(p_parts[0]["thoughtSignature"], json!("sig_first_only"));
        assert!(
            p_parts[1].get("thoughtSignature").is_none(),
            "parallel second tool call must not receive duplicated fallback signature"
        );
    }

    #[test]
    fn function_response_user_turn_never_merges_with_following_user_or_system_update() {
        let c = cfg("gemini-3-flash");
        let msgs = vec![
            Message::system("lead"),
            Message::user("q1"),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                }],
            ),
            Message::tool_result("c1", "", false),
            Message::system("mid system update"),
            Message::user("next question"),
        ];
        let body = build_request_body(
            &c,
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
        );
        let contents = body["contents"].as_array().unwrap();
        // contents[0]=user(q1), contents[1]=model(fc), contents[2]=user(functionResponse), contents[3]=user(<system-update>+next question)
        assert_eq!(
            contents.len(),
            4,
            "functionResponse turn must stay isolated from user turns: {contents:?}"
        );
        assert!(contents[2]["parts"][0].get("functionResponse").is_some());
        assert_eq!(
            contents[2]["parts"][0]["functionResponse"]["response"]["result"],
            json!("(no tool output)")
        );
        assert!(contents[2]["parts"][0].get("thoughtSignature").is_none());
        let trailing_parts = contents[3]["parts"].as_array().unwrap();
        assert!(trailing_parts[0]["text"]
            .as_str()
            .unwrap()
            .contains("<system-update>"));
        assert_eq!(trailing_parts[1]["text"], json!("next question"));
    }

    #[test]
    fn bypass_sentinel_attaches_to_first_unsigned_tool_and_gemini_2_0_omits_ids() {
        let c20 = cfg("gemini-2.0-flash");
        assert!(omits_function_call_ids("gemini-2.0-flash"));
        assert!(omits_function_call_ids("gemini-2.5-flash"));
        assert!(omits_function_call_ids("gemini-live-2.5-flash"));
        assert!(!omits_function_call_ids("gemini-3-pro"));
        assert!(!omits_function_call_ids("custom-model"));

        let msgs = vec![
            Message::user("q"),
            Message::assistant(
                "",
                vec![
                    ToolCall {
                        id: "foreign_1".into(),
                        name: "a".into(),
                        arguments: "{}".into(),
                    },
                    ToolCall {
                        id: "foreign_2".into(),
                        name: "b".into(),
                        arguments: "{}".into(),
                    },
                ],
            ),
            Message::tool_result("foreign_1", "ok", false),
        ];
        let body_b64 = build_request_body_full(
            &c20,
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
            "gemini:default::gemini-2.0-flash",
            true,
            ToolSignatureBypassMode::Base64Sentinel,
            false,
            None,
        );
        let model_parts = body_b64["contents"][1]["parts"].as_array().unwrap();
        assert!(
            model_parts[0]["functionCall"].get("id").is_none(),
            "gemini-2.0 omits functionCall.id"
        );
        assert_eq!(
            model_parts[0]["thoughtSignature"],
            json!(GEMINI_THOUGHT_SIG_SENTINEL_BASE64)
        );
        assert!(model_parts[1].get("thoughtSignature").is_none());
        assert!(
            body_b64["contents"][2]["parts"][0]["functionResponse"]
                .get("id")
                .is_none(),
            "gemini-2.0 omits functionResponse.id"
        );

        let body_plain = build_request_body_full(
            &cfg("gemini-3-pro"),
            &msgs,
            &[],
            &ChatOptions::default(),
            ReasoningPolicy::Include,
            "gemini:default::gemini-3-pro",
            false,
            ToolSignatureBypassMode::PlainSentinel,
            false,
            None,
        );
        assert_eq!(
            body_plain["contents"][1]["parts"][0]["thoughtSignature"],
            json!(GEMINI_THOUGHT_SIG_SENTINEL_PLAIN)
        );
    }

    #[test]
    fn default_tool_signature_bypass_mode_targets_gemini_25_and_3_plus_only() {
        assert_eq!(
            default_tool_signature_bypass_mode("gemini-3-flash"),
            ToolSignatureBypassMode::PlainSentinel
        );
        assert_eq!(
            default_tool_signature_bypass_mode("gemini-3.5-pro-preview"),
            ToolSignatureBypassMode::PlainSentinel
        );
        assert_eq!(
            default_tool_signature_bypass_mode("gemini-2.5-pro"),
            ToolSignatureBypassMode::PlainSentinel
        );
        assert_eq!(
            default_tool_signature_bypass_mode("gemini-2.0-flash"),
            ToolSignatureBypassMode::None
        );
        assert_eq!(
            default_tool_signature_bypass_mode("gemini-1.5-pro"),
            ToolSignatureBypassMode::None
        );
        assert_eq!(
            default_tool_signature_bypass_mode("openkodo/deepseek-v4.1-flash-1017"),
            ToolSignatureBypassMode::None
        );
    }

    #[test]
    fn gemini_session_compat_restores_bypass_mode_across_model_swaps() {
        let cfg = GeminiConfig::new("k", "https://gem.example/v1beta", "gemini-3-flash");
        let g1 = GeminiProvider::new(cfg.clone()).unwrap();
        g1.bind_session_id("sess-swap-gem");
        assert_eq!(
            g1.tool_signature_bypass_mode(),
            ToolSignatureBypassMode::PlainSentinel
        );
        g1.set_tool_signature_bypass_mode(ToolSignatureBypassMode::Base64Sentinel);

        let g2 = GeminiProvider::new(cfg.clone()).unwrap();
        g2.bind_session_id("sess-swap-gem");
        assert_eq!(
            g2.tool_signature_bypass_mode(),
            ToolSignatureBypassMode::Base64Sentinel
        );

        let g3 = GeminiProvider::new(cfg).unwrap();
        g3.bind_session_id("sess-other-gem");
        assert_eq!(
            g3.tool_signature_bypass_mode(),
            ToolSignatureBypassMode::PlainSentinel
        );
    }

    #[test]
    fn decoder_generates_unique_call_ids_and_surfaces_malformed_and_prompt_block_reasons() {
        let mut d1 = GeminiSseDecoder::default();
        let mut d2 = GeminiSseDecoder::default();
        let fc_chunk = b"data: null\ndata: : keepalive\ndata: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"echo\",\"args\":{}}}]}}]}\n";
        let ev1 = d1.feed(fc_chunk);
        let ev2 = d2.feed(fc_chunk);
        assert!(!ev1.iter().any(|e| matches!(e, StreamEvent::Malformed)));
        let id1 = ev1
            .iter()
            .find_map(|e| match e {
                StreamEvent::ToolCall(tc) => Some(tc.id.clone()),
                _ => None,
            })
            .unwrap();
        let id2 = ev2
            .iter()
            .find_map(|e| match e {
                StreamEvent::ToolCall(tc) => Some(tc.id.clone()),
                _ => None,
            })
            .unwrap();
        assert_ne!(
            id1, id2,
            "missing fc.id must generate unique IDs across turns"
        );

        let mut d3 = GeminiSseDecoder::default();
        let ev3 =
            d3.feed(b"data: {\"candidates\":[{\"finishReason\":\"MALFORMED_FUNCTION_CALL\"}]}\n");
        assert!(ev3.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if err.retryable && err.code.as_deref() == Some("MALFORMED_FUNCTION_CALL")
        )));

        let mut d4 = GeminiSseDecoder::default();
        let ev4 = d4.feed(b"data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\",\"blockReasonMessage\":\"unsafe prompt detail\"}}\n");
        assert!(ev4.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if !err.retryable && err.message.contains("unsafe prompt detail")
        )));
    }

    #[test]
    fn workspace_migrated_reminder_survives_model_history_and_merges_into_gemini_user_parts() {
        let mut convo = jeikcode_kernel::message::Conversation::new();
        convo.push(Message::system("<environment>new env</environment>"));
        convo.push(Message::user("first"));
        convo.push(Message::assistant("reply", Vec::new()));
        let mut migrated = Message::synthetic_user(
            "<system-reminder>\nThe user has switched this session to a new working directory.\n</system-reminder>",
        );
        migrated.internal_origin =
            Some(jeikcode_kernel::message::WORKSPACE_MIGRATED_ORIGIN.to_string());
        convo.push(migrated);
        convo.push(Message::user("现在呢"));

        let wire = convo.model_history();
        let (_sys, contents) = format_contents(&wire, false, false);
        let tail = contents.last().expect("merged user content");
        assert_eq!(tail["role"], json!("user"));
        let parts = tail["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0]["text"]
            .as_str()
            .unwrap()
            .contains("switched this session to a new working directory"));
        assert_eq!(parts[1]["text"], json!("现在呢"));
    }
}
