//! OpenAI Responses API (`POST /v1/responses`) `LlmProvider` adapter.
//!
//! Sibling of [`openai_compat`](super::openai_compat). The kernel still speaks
//! `Message` / `ToolCall`; this adapter maps them onto Responses `input[]` items
//! (`message`, `function_call`, `function_call_output`, `reasoning`) so Grok Build
//! / OpenAI-style prefix cache sees an append-only item list instead of Chat
//! Completions `messages[]`.
//!
//! Cache levers (match Grok Build's high-hit wire):
//!   - `include: ["reasoning.encrypted_content"]` + replay of signed reasoning items
//!     with stable `id`s;
//!   - `prompt_cache_key` + `x-session-id` for gateway affinity;
//!   - consecutive user items merge into one user entry with discrete content parts (input_text/input_image);
//!   - `store: false` (full input is resent; cache is prefix-based, not stored-response).

use super::openai_compat::{resolve_wire_effort, SwappableClient};
use super::reasoning::ReasoningPolicy;
use super::retry::{self, RetryPolicy};
use super::sign::RequestSigner;
use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use jeikcode_kernel::message::{Message, Role};
use jeikcode_kernel::provider::{ChatOptions, LlmProvider, ToolChoice};
use jeikcode_kernel::stream::{ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::{ToolCall, ToolDef};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 历史快照兼容标记：旧版 Responses 密文块在 `provider_scope` 升级前使用该固定串。
const LEGACY_RESPONSES_PROVIDER: &str = "openai-responses";

#[derive(Clone)]
pub struct ResponsesConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub context_window: u32,
    pub max_tokens: Option<u32>,
    pub idle_timeout: Duration,
    pub connect_timeout: Duration,
    pub open_timeout: Duration,
    pub retry: RetryPolicy,
    pub request_signer: Option<std::sync::Arc<dyn RequestSigner>>,
    pub user_agent: Option<String>,
    pub skip_tls_verify: bool,
    pub supports_vision: bool,
    /// Explicit "this is a thinking model" flag. `Some(true)` ⇒ echo encrypted
    /// reasoning + send `reasoning.effort`; `Some(false)` ⇒ neither.
    pub reasoning_model: Option<bool>,
    /// Override for [`ReasoningPolicy`] from `reasoning_history = include|exclude`.
    /// `None` ⇒ 默认 Include（仅在 `reasoning_model == Some(false)` 时 Exclude）。
    pub reasoning_policy: Option<ReasoningPolicy>,
    /// Thinking budget in tokens. The Responses API has no official numeric
    /// budget field (`reasoning` only carries `effort`/`summary`), so this is
    /// retained for config compatibility and ignored by this adapter.
    pub thinking_budget: Option<u32>,
    /// Thinking type override (e.g. "enabled", "disabled", "adaptive").
    pub thinking_type: Option<String>,
    /// Explicit thinking enabled switch.
    pub thinking_enabled: Option<bool>,
    /// 稳定的配置/端点身份标识（由 `CodingAgentConfig.provider_name` 注入，
    /// 未提供时回退到规范化的 `base_url`），用于构造本端点的 `provider_scope`。
    pub provider_identity: Option<String>,
    /// 是否在工具定义上显式发送 `"strict": false`（默认 true，遇严检网关 400 可自适应关闭）。
    pub supports_strict_mode: bool,
    /// 工具参数 Schema 投影方言覆盖（`"default"` | `"gemini"` | `"moonshot"` | `"none"`）。
    pub tool_schema_sanitizer: Option<String>,
    /// 通用自定义 HTTP Header。
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 通用自定义请求体顶层合并字段。
    pub extra_body: Option<Value>,
    /// 出站 HTTP 策略（探活场景用于强制 DNS pinning 与禁用自动重定向）。
    pub http_policy: crate::http_pool::ProviderHttpPolicy,
    /// 为 true 时原样使用 `base_url` 作为完整请求 URL，不再自动补全 `/responses`。
    pub full_url: bool,
    /// 可选请求级提示词缓存 TTL（`"24h"` 写入 `prompt_cache_retention`，其余值写入 `prompt_cache_options.ttl`）。
    pub prompt_cache_ttl: Option<String>,
}

impl ResponsesConfig {
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: base_url.into(),
            model: model.into(),
            context_window: 128_000,
            max_tokens: None,
            idle_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().idle_watchdog(),
            connect_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().connect,
            open_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().open,
            retry: RetryPolicy::default(),
            request_signer: None,
            user_agent: None,
            skip_tls_verify: false,
            supports_vision: false,
            reasoning_model: None,
            reasoning_policy: None,
            thinking_budget: None,
            thinking_type: None,
            thinking_enabled: None,
            provider_identity: None,
            supports_strict_mode: true,
            tool_schema_sanitizer: None,
            extra_headers: None,
            extra_body: None,
            http_policy: Default::default(),
            full_url: false,
            prompt_cache_ttl: None,
        }
    }
}

pub struct ResponsesProvider {
    cfg: ResponsesConfig,
    policy: ReasoningPolicy,
    client: std::sync::Arc<SwappableClient>,
    url: String,
    session_id: std::sync::OnceLock<String>,
    /// 会话级自适应位：当上游网关因不支持工具上的 `strict` 字段报 400 时自动置 true。
    strict_unsupported: AtomicBool,
    /// 会话级自适应位：当去签名跨协议思维链被 400/422 拒收且补充外来 `encrypted_content` 成功时置 true。
    foreign_sig_passthrough: AtomicBool,
    /// 同协议同 Host 跨模型：若优先转译盲捕报文被 400/422 拒收，降级为通用字段转译。
    same_host_raw_downgraded: AtomicBool,
    /// 会话级历史推理排除（用于模糊 400 报错，不污染全局 `provider-capabilities.json`）。
    session_history_exclude: AtomicBool,
    /// 会话级自适应位：当网关拒收 `prompt_cache_retention` / `prompt_cache_options` 时自动省略。
    prompt_cache_ttl_unsupported: AtomicBool,
}

impl ResponsesProvider {
    pub fn new(cfg: ResponsesConfig) -> Result<Self, ProviderError> {
        // Responses 协议原生支持推理项；不再回退到 Chat 的 `ReasoningPolicy::derive`，
        // 避免 `gpt-5.4` 或代理别名被误判为 Exclude。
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
            super::append_endpoint_path_idempotent(&cfg.base_url, "/responses")
        };
        let initial_tls12 = jeikcode_config::tls::should_cap_url(&url);
        let client = std::sync::Arc::new(SwappableClient::new_shared_with_policy(
            connect_timeout,
            skip_tls_verify,
            user_agent,
            initial_tls12,
            cfg.http_policy.clone(),
        )?);
        Ok(Self {
            cfg,
            policy,
            client,
            url,
            session_id: std::sync::OnceLock::new(),
            strict_unsupported: AtomicBool::new(false),
            foreign_sig_passthrough: AtomicBool::new(false),
            same_host_raw_downgraded: AtomicBool::new(false),
            session_history_exclude: AtomicBool::new(false),
            prompt_cache_ttl_unsupported: AtomicBool::new(false),
        })
    }

    fn scope(&self) -> String {
        responses_provider_scope(&self.cfg)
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

fn responses_provider_scope(cfg: &ResponsesConfig) -> String {
    super::build_provider_scope(
        "responses",
        cfg.provider_identity.as_deref(),
        &cfg.base_url,
        &cfg.model,
    )
}

fn is_strict_field_rejected(err: &ProviderError) -> bool {
    if err.http_status != Some(400) && err.http_status != Some(422) {
        return false;
    }
    let m = err.message.to_ascii_lowercase();
    m.contains("strict")
        && (m.contains("unknown")
            || m.contains("unrecognized")
            || m.contains("unsupported")
            || m.contains("not allowed")
            || m.contains("extra_forbidden")
            || m.contains("unexpected"))
}

#[async_trait]
impl LlmProvider for ResponsesProvider {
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
                if profile.responses_strict_unsupported {
                    self.strict_unsupported.store(true, Ordering::Relaxed);
                }
                if profile.responses_foreign_sig_passthrough {
                    self.foreign_sig_passthrough.store(true, Ordering::Relaxed);
                }
                if profile.same_host_raw_downgraded {
                    self.same_host_raw_downgraded.store(true, Ordering::Relaxed);
                }
                if profile.history_exclude {
                    self.session_history_exclude.store(true, Ordering::Relaxed);
                }
                if profile.prompt_cache_ttl_unsupported {
                    self.prompt_cache_ttl_unsupported
                        .store(true, Ordering::Relaxed);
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
        let session_id = self.session_id.get().cloned().unwrap_or_default();
        let scope = self.scope();
        let url = self.url.clone();
        let client = self.client.clone();
        let signer = self.cfg.request_signer.clone();
        let api_key = self.cfg.api_key.clone();
        let retry = self.cfg.retry.clone();
        let open_timeout = self.cfg.open_timeout;
        let idle_timeout = self.cfg.idle_timeout;
        let rate_limit_retry_owner = options.rate_limit_retry_owner;
        let extra_headers = self.cfg.extra_headers.clone();

        let mut send_strict = self.cfg.supports_strict_mode
            && !self.strict_unsupported.load(Ordering::Relaxed)
            && !super::load_strict_unsupported_override(&scope);
        let mut send_prompt_cache_ttl = self
            .cfg
            .prompt_cache_ttl
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .is_some()
            && !self.prompt_cache_ttl_unsupported.load(Ordering::Relaxed);
        let mut history_policy = self.effective_history_policy(&scope);
        let mut allow_same_host_raw = !self.same_host_raw_downgraded.load(Ordering::Relaxed)
            && !super::load_replay_policy_override(&scope)
                .as_deref()
                .is_some_and(super::reasoning_compat::policy_requires_foreign_strip);
        let mut foreign_sig = self.foreign_sig_passthrough.load(Ordering::Relaxed)
            || super::load_replay_policy_override(&scope).as_deref()
                == Some("foreign_optimistic_then_strip");
        let has_same_host_raw = history_policy == ReasoningPolicy::Include
            && super::has_same_host_raw_reasoning(messages, &scope, Some(&self.cfg.base_url));
        let has_foreign_opaque = has_foreign_opaque_reasoning(
            messages,
            &scope,
            &self.cfg.base_url,
            history_policy == ReasoningPolicy::Include,
        );
        let has_foreign_or_cross_model = super::has_foreign_or_cross_model_reasoning(
            messages,
            &scope,
            Some(LEGACY_RESPONSES_PROVIDER),
        );
        let mut retried_foreign_sig = false;
        let mut effort_wire_retried = false;
        let mut history_reasoning_retried = false;
        let mut pending_history_reject_action: Option<
            super::reasoning_compat::HistoryRejectAction,
        > = None;
        let mut off_wire_override = super::load_off_wire_override(&scope);

        // 先在建流前完成 HTTP OPEN：支持 `strict` 降级、同协议同 Host 跨模型
        // “盲捕报文 -> 通用字段”降级，以及异协议“去签名 -> encrypted_content -> 剥离”自愈。
        let resp = loop {
            let body = build_request_body_full(
                &self.cfg.model,
                messages,
                tools,
                options,
                &self.cfg,
                history_policy,
                &session_id,
                send_strict,
                foreign_sig,
                allow_same_host_raw,
                off_wire_override.as_deref(),
                send_prompt_cache_ttl,
            );
            super::wire_dump_request(&self.cfg.model, &body);
            let body_bytes = serde_json::to_vec(&body).map_err(|e| ProviderError {
                retryable: false,
                message: format!("request body serialization failed: {e}"),
                ..Default::default()
            })?;
            super::record_wire_prefix_probe(&scope, &session_id, &body_bytes);

            match open_responses_stream(
                &client,
                &url,
                &body_bytes,
                &signer,
                &api_key,
                &session_id,
                extra_headers.as_ref(),
                &retry,
                rate_limit_retry_owner,
                open_timeout,
            )
            .await
            {
                Ok(resp) => {
                    if retried_foreign_sig {
                        self.foreign_sig_passthrough.store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.responses_foreign_sig_passthrough = true;
                        });
                    }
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
                Err(err) if send_strict && !tools.is_empty() && is_strict_field_rejected(&err) => {
                    self.strict_unsupported.store(true, Ordering::Relaxed);
                    super::update_session_compat(&session_id, &scope, |p| {
                        p.responses_strict_unsupported = true;
                    });
                    super::store_strict_unsupported_override(&scope);
                    send_strict = false;
                }
                Err(err)
                    if send_prompt_cache_ttl
                        && super::reasoning_compat::is_prompt_cache_ttl_rejected(&err) =>
                {
                    self.prompt_cache_ttl_unsupported
                        .store(true, Ordering::Relaxed);
                    super::update_session_compat(&session_id, &scope, |p| {
                        p.prompt_cache_ttl_unsupported = true;
                    });
                    send_prompt_cache_ttl = false;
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
                    if !foreign_sig
                        && has_foreign_opaque
                        && super::should_downgrade_same_host_raw(&err) =>
                {
                    foreign_sig = true;
                    retried_foreign_sig = true;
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
                        "reasoning compat: Responses rejected historical reasoning; retrying with history excluded"
                    );
                    continue;
                }
                Err(err)
                    if !effort_wire_retried
                        && err.http_status == Some(400)
                        && super::thinking::is_effort_off(options.reasoning_effort.as_ref()) =>
                {
                    if let Some(recovery) = super::reasoning_compat::recover_off_wire_error(
                        &err,
                        options,
                        "openai_responses",
                        off_wire_override.as_deref(),
                    ) {
                        off_wire_override = Some(recovery.wire.clone());
                        super::store_off_recovery(
                            &scope,
                            &recovery.wire,
                            recovery.allowed,
                            recovery.reasoning_mandatory,
                        );
                        effort_wire_retried = true;
                        tracing::info!(
                            scope = %scope,
                            wire_value = recovery.wire,
                            "reasoning compat: learned Responses wire value from 400; retrying"
                        );
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        };

        let s = async_stream::stream! {
            let mut dec = ResponsesSseDecoder::with_scope(scope);
            let mut emitted_replay_sensitive = false;
            let mut bytes = resp.bytes_stream();
            loop {
                match tokio::time::timeout(idle_timeout, bytes.next()).await {
                    Err(_) => {
                        yield StreamEvent::Error(ProviderError {
                            retryable: false,
                            resumable: true,
                            message: format!("stream idle timeout ({}s)", idle_timeout.as_secs()),
                            ..Default::default()
                        });
                        return;
                    }
                    Ok(None) => {
                        for ev in dec.finish() {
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
                            emitted_replay_sensitive |= retry::is_replay_sensitive_event(&ev);
                            if matches!(ev, StreamEvent::Done { .. }) {
                                saw_done = true;
                            }
                            yield ev;
                        }
                        if saw_done {
                            return;
                        }
                    }
                }
            }
        };
        Ok(s.boxed())
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_responses_stream(
    client: &SwappableClient,
    url: &str,
    body_bytes: &[u8],
    signer: &Option<std::sync::Arc<dyn RequestSigner>>,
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
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body_bytes.to_vec());
        match signer {
            Some(signer) => {
                let auth = signer.sign(body_bytes).map_err(|error| ProviderError {
                    retryable: false,
                    message: error.to_string(),
                    code: Some(error.code().to_string()),
                    ..Default::default()
                })?;
                let bearer = auth.bearer.as_deref().unwrap_or(api_key).trim();
                if !bearer.is_empty() {
                    req = req.bearer_auth(bearer);
                }
                for (name, value) in &auth.headers {
                    req = req.header(name.as_str(), value.as_str());
                }
            }
            None => {
                let trimmed_key = api_key.trim();
                if !trimmed_key.is_empty() {
                    req = req.bearer_auth(trimmed_key);
                }
            }
        }
        req = super::apply_session_affinity(req, session_id);
        req = super::apply_extra_headers(req, extra_headers);
        let was_capped = tls12_probe || jeikcode_config::tls::should_cap_url(url);
        let sent = match retry::send_with_ttfb(req, open_timeout).await {
            retry::OpenSend::Timeout => {
                if attempt < policy.max_attempts {
                    tokio::time::sleep(retry::compute_backoff(attempt, policy)).await;
                    attempt += 1;
                    continue;
                }
                return Err(retry::ttfb_timeout_error(open_timeout));
            }
            retry::OpenSend::Transport(e) => Err(e),
            retry::OpenSend::Response(resp) => Ok(resp),
        };
        match sent {
            Ok(resp) => {
                if tls12_probe {
                    jeikcode_config::tls::latch_managed_tls12();
                    tls12_probe = false;
                }
                if resp.status().is_success() {
                    return Ok(resp);
                }
                let status = resp.status().as_u16();
                if retry::should_retry_open_status(status, rate_limit_retry_owner)
                    && attempt < policy.max_attempts
                {
                    let wait = retry::parse_retry_after(resp.headers())
                        .unwrap_or_else(|| retry::compute_backoff(attempt, policy));
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    continue;
                }
                let retry_after_secs =
                    retry::parse_retry_after(resp.headers()).map(|d| d.as_secs());
                let raw_text = resp.text().await.unwrap_or_default();
                let detail = super::extract_http_error_detail(&raw_text);
                let provider_code = super::extract_provider_error_code(&raw_text);
                return Err(ProviderError {
                    retryable: retry::is_retryable_status(status),
                    resumable: false,
                    message: super::friendly_http_error(status, &detail),
                    http_status: Some(status),
                    code: provider_code,
                    retry_after_secs,
                });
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
                return Err(ProviderError {
                    retryable: retry::is_retryable_reqwest_error(&e),
                    message: format!("open failed: {}", retry::err_chain(&e)),
                    ..Default::default()
                });
            }
        }
    }
}

#[cfg(test)]
fn build_request_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &ResponsesConfig,
    policy: ReasoningPolicy,
    session_id: &str,
) -> Value {
    build_request_body_with_strict(
        model,
        messages,
        tools,
        options,
        cfg,
        policy,
        session_id,
        cfg.supports_strict_mode,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
fn build_request_body_with_strict(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &ResponsesConfig,
    policy: ReasoningPolicy,
    session_id: &str,
    send_strict: bool,
) -> Value {
    build_request_body_full(
        model,
        messages,
        tools,
        options,
        cfg,
        policy,
        session_id,
        send_strict,
        false,
        true,
        None,
        cfg.prompt_cache_ttl.is_some(),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_request_body_full(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &ResponsesConfig,
    policy: ReasoningPolicy,
    session_id: &str,
    send_strict: bool,
    include_foreign_opaque: bool,
    allow_same_host_raw: bool,
    off_wire_override: Option<&str>,
    send_prompt_cache_ttl: bool,
) -> Value {
    let mut body = Map::new();
    let target_scope = responses_provider_scope(cfg);
    body.insert("model".into(), json!(model));
    body.insert(
        "input".into(),
        json!(format_input_for_responses_full(
            messages,
            cfg.supports_vision,
            policy == ReasoningPolicy::Include,
            &target_scope,
            Some(&cfg.base_url),
            include_foreign_opaque,
            allow_same_host_raw,
        )),
    );
    body.insert("stream".into(), json!(true));
    body.insert("store".into(), json!(false));
    if policy == ReasoningPolicy::Include {
        // Ask the server for ciphertext we can echo next turn (Grok Build / OpenAI).
        body.insert("include".into(), json!(["reasoning.encrypted_content"]));
    }
    if !session_id.is_empty() {
        // OpenAI / 兼容 Responses 网关限制 prompt_cache_key 最多 64 Unicode 字符。
        body.insert(
            "prompt_cache_key".into(),
            json!(super::truncate_unicode_chars(session_id, 64)),
        );
    }
    if send_prompt_cache_ttl {
        super::apply_openai_request_ttl(cfg.prompt_cache_ttl.as_deref(), &mut body);
    }
    let is_effort_off = super::thinking::is_effort_off(options.reasoning_effort.as_ref())
        || cfg.thinking_enabled == Some(false)
        || cfg.thinking_type.as_deref() == Some("disabled");

    let max_output_tokens = options
        .max_tokens
        .or(cfg.max_tokens)
        .unwrap_or(65536)
        .max(16);
    body.insert("max_output_tokens".into(), json!(max_output_tokens));

    let wire_effort = if is_effort_off {
        Some(off_wire_override.unwrap_or("none").to_string())
    } else {
        resolve_wire_effort(model, options)
    };

    let mut reasoning_obj = Map::new();
    if let Some(effort) = &wire_effort {
        reasoning_obj.insert("effort".into(), json!(effort));
    }
    if !reasoning_obj.is_empty() {
        body.insert("reasoning".into(), Value::Object(reasoning_obj));
    }

    let omit_temperature =
        wire_effort.as_deref().is_some_and(|e| e != "none") || cfg.reasoning_model == Some(true);
    if let Some(t) = options.temperature {
        if !omit_temperature {
            body.insert("temperature".into(), json!(t));
        }
    }
    if !tools.is_empty() {
        match &options.tool_choice {
            ToolChoice::Auto => {}
            ToolChoice::Required => {
                body.insert("tool_choice".into(), json!("required"));
            }
            ToolChoice::None => {
                body.insert("tool_choice".into(), json!("none"));
            }
            ToolChoice::Specific(name) => {
                body.insert(
                    "tool_choice".into(),
                    json!({ "type": "function", "name": name }),
                );
            }
        }
    }
    if !tools.is_empty() {
        let explicit_family =
            super::tool_schema::SchemaFamily::from_config(cfg.tool_schema_sanitizer.as_deref());
        let schema_family = super::tool_schema::family_for(&cfg.model, explicit_family);
        let t: Vec<Value> = tools
            .iter()
            .map(|td| {
                let mut tool = Map::new();
                tool.insert("type".into(), json!("function"));
                tool.insert("name".into(), json!(td.name));
                tool.insert("description".into(), json!(td.description));
                tool.insert(
                    "parameters".into(),
                    super::tool_schema::project(
                        super::sanitize_schema_for_wire(&td.parameters),
                        schema_family,
                    ),
                );
                if send_strict {
                    // Responses 在省略 `strict` 时可能把可选字段提升为 required，默认显式退出 strict。
                    tool.insert("strict".into(), json!(false));
                }
                Value::Object(tool)
            })
            .collect();
        body.insert("tools".into(), json!(t));
    }
    let mut val = Value::Object(body);
    super::merge_extra_body(&mut val, cfg.extra_body.as_ref());
    val
}

/// Map kernel history onto Responses `input[]`. Consecutive user items merge into ONE
/// user message with discrete content parts, aligning with Claude & Gemini.
#[cfg(test)]
fn format_input(messages: &[Message], supports_vision: bool, echo_reasoning: bool) -> Vec<Value> {
    format_input_for_responses(
        messages,
        supports_vision,
        echo_reasoning,
        "responses:default::test",
    )
}

/// 判断是否为仅承载协议元数据或签名锚点的块（不含真实可读推理文本，跨协议时必须跳过）。
fn is_pure_signature_anchor(block: &jeikcode_kernel::message::ReasoningBlock) -> bool {
    block
        .raw_item
        .as_ref()
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|k| {
            matches!(
                k,
                "text_signature" | "tool_signature" | "media_signature" | "message_meta"
            )
        })
}

/// 消息级元数据禁止透传/覆盖核心结构与正文字段。
fn is_non_passthrough_message_meta_key(key: &str) -> bool {
    matches!(key, "type" | "role" | "content" | "status")
}

/// 提取 `message` 项可安全保留与回放的非正文元数据（如 `id`、`phase` 及厂商扩展字段）。
fn sanitize_message_meta_map(
    src: &Map<String, Value>,
    include_encrypted: bool,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in src {
        if is_non_passthrough_message_meta_key(k) || v.is_null() {
            continue;
        }
        if k == "id" && v.as_str().is_some_and(str::is_empty) {
            continue;
        }
        if k == "encrypted_content" && (!include_encrypted || v.as_str().is_some_and(str::is_empty))
        {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

/// 识别消息元数据载体与历史污染的 `message`/`function_call` 原始块，避免当成独立推理块回放。
fn is_message_or_call_raw_block(block: &jeikcode_kernel::message::ReasoningBlock) -> bool {
    let Some(obj) = block.raw_item.as_ref().and_then(Value::as_object) else {
        return false;
    };
    if obj.get("kind").and_then(Value::as_str) == Some("message_meta") {
        return true;
    }
    matches!(
        obj.get("type").and_then(Value::as_str),
        Some("message" | "function_call")
    )
}

/// 从 `message_meta` 块或历史已污染 `type == "message"` 块中提取需合并到唯一正文消息的元数据。
fn extract_replay_message_meta(
    block: &jeikcode_kernel::message::ReasoningBlock,
    include_encrypted: bool,
) -> Option<Map<String, Value>> {
    let obj = block.raw_item.as_ref()?.as_object()?;
    let fields_obj = if obj.get("kind").and_then(Value::as_str) == Some("message_meta") {
        obj.get("fields")?.as_object()?
    } else if obj.get("type").and_then(Value::as_str) == Some("message") {
        let role_ok = obj
            .get("role")
            .and_then(Value::as_str)
            .is_none_or(|r| r == "assistant");
        if !role_ok {
            return None;
        }
        obj
    } else {
        return None;
    };
    let clean = sanitize_message_meta_map(fields_obj, include_encrypted);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn is_exact_or_same_host_block(
    block: &jeikcode_kernel::message::ReasoningBlock,
    target_scope: &str,
    target_base_url: Option<&str>,
    allow_same_host_raw: bool,
) -> bool {
    block.provider.as_deref() == Some(target_scope)
        || (allow_same_host_raw
            && super::is_same_host_same_protocol(
                block.provider.as_deref(),
                target_scope,
                target_base_url,
            ))
}

fn has_foreign_opaque_reasoning(
    messages: &[Message],
    target_scope: &str,
    base_url: &str,
    echo_reasoning: bool,
) -> bool {
    if !echo_reasoning {
        return false;
    }
    messages.iter().any(|m| {
        m.role == Role::Assistant
            && m.reasoning_blocks.iter().any(|block| {
                let same_scope = block.provider.as_deref() == Some(target_scope)
                    || block.provider.as_deref() == Some(LEGACY_RESPONSES_PROVIDER);
                let same_host_proto = super::is_same_host_same_protocol(
                    block.provider.as_deref(),
                    target_scope,
                    Some(base_url),
                );
                !same_scope
                    && !same_host_proto
                    && !is_pure_signature_anchor(block)
                    && !block.text.is_empty()
                    && block.opaque.as_deref().is_some_and(|s| !s.is_empty())
            })
    })
}

fn format_input_for_responses(
    messages: &[Message],
    supports_vision: bool,
    echo_reasoning: bool,
    target_scope: &str,
) -> Vec<Value> {
    format_input_for_responses_full(
        messages,
        supports_vision,
        echo_reasoning,
        target_scope,
        None,
        false,
        true,
    )
}

fn format_input_for_responses_full(
    messages: &[Message],
    supports_vision: bool,
    echo_reasoning: bool,
    target_scope: &str,
    target_base_url: Option<&str>,
    include_foreign_opaque: bool,
    allow_same_host_raw: bool,
) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    let mut seen_non_system = false;
    for m in messages {
        match m.role {
            Role::System => {
                if !m.text.is_empty() {
                    // 首部连续 System 保留为 system；对话中途插入的 System 下沉为 developer 保序。
                    let role = if seen_non_system {
                        "developer"
                    } else {
                        "system"
                    };
                    out.push(json!({
                        "type": "message",
                        "role": role,
                        "content": m.text,
                    }));
                }
            }
            Role::User => {
                seen_non_system = true;
                let user_text = crate::reminder::unwrap_strong_reminders(&m.text);
                if m.images.is_empty() || !supports_vision {
                    out.push(json!({
                        "type": "message",
                        "role": "user",
                        "content": user_text,
                    }));
                } else {
                    let mut parts: Vec<Value> = Vec::new();
                    if !user_text.is_empty() {
                        parts.push(json!({ "type": "input_text", "text": user_text }));
                    }
                    for img in &m.images {
                        if img.data.is_empty() {
                            continue;
                        }
                        let media_type = if img.media_type.is_empty() {
                            "application/octet-stream"
                        } else {
                            img.media_type.as_str()
                        };
                        parts.push(json!({
                            "type": "input_image",
                            "detail": "auto",
                            "image_url": format!("data:{media_type};base64,{}", img.data),
                        }));
                    }
                    if parts.is_empty() {
                        out.push(json!({
                            "type": "message",
                            "role": "user",
                            "content": m.text,
                        }));
                    } else {
                        out.push(json!({
                            "type": "message",
                            "role": "user",
                            "content": parts,
                        }));
                    }
                }
            }
            Role::Assistant => {
                if m.text.is_empty() && m.tool_calls.is_empty() {
                    continue;
                }
                seen_non_system = true;
                let mut message_extras = Map::new();
                for block in &m.reasoning_blocks {
                    if is_exact_or_same_host_block(
                        block,
                        target_scope,
                        target_base_url,
                        allow_same_host_raw,
                    ) {
                        if let Some(meta) = extract_replay_message_meta(block, echo_reasoning) {
                            message_extras.extend(meta);
                        }
                    }
                }
                if echo_reasoning {
                    let mut echoed_block = false;
                    let mut has_real_reasoning_blocks = false;
                    for block in &m.reasoning_blocks {
                        if is_message_or_call_raw_block(block) {
                            continue;
                        }
                        has_real_reasoning_blocks = true;
                        // 1. 同源或（未降级时）同协议同 Host 跨模型：克隆盲捕 `raw_item`，仅剥离 `"status"`。
                        if is_exact_or_same_host_block(
                            block,
                            target_scope,
                            target_base_url,
                            allow_same_host_raw,
                        ) {
                            if let Some(Value::Object(raw_map)) = &block.raw_item {
                                let mut clean = raw_map.clone();
                                clean.remove("status");
                                if clean.get("encrypted_content").is_some_and(|value| {
                                    value.is_null() || value.as_str() == Some("")
                                }) {
                                    clean.remove("encrypted_content");
                                }
                                out.push(Value::Object(clean));
                                echoed_block = true;
                                continue;
                            }
                        }
                        // 2. 向后兼容旧版快照（provider == "openai-responses" 且带密文）。
                        if block.provider.as_deref() == Some(LEGACY_RESPONSES_PROVIDER) {
                            if let Some(enc) = block.opaque.as_deref().filter(|s| !s.is_empty()) {
                                let mut item = Map::new();
                                item.insert("type".into(), json!("reasoning"));
                                if let Some(id) = block.id.as_deref().filter(|s| !s.is_empty()) {
                                    item.insert("id".into(), json!(id));
                                }
                                item.insert("encrypted_content".into(), json!(enc));
                                if !block.text.is_empty() {
                                    item.insert(
                                        "summary".into(),
                                        json!([{ "type": "summary_text", "text": block.text }]),
                                    );
                                }
                                out.push(Value::Object(item));
                                echoed_block = true;
                                continue;
                            }
                        }
                        // 3. 跨来源/无 raw_item：跳过纯签名锚点；默认仅将真实非空明文转为去签名通用推理项
                        // （阶段 1）；若上游 400/422 拒收，则在阶段 2 附带通用 `encrypted_content: opaque`
                        // 重试；若仍失败则由内核阶段 3 彻底剥离。
                        if is_pure_signature_anchor(block) || block.text.is_empty() {
                            continue;
                        }
                        let mut item = Map::new();
                        item.insert("type".into(), json!("reasoning"));
                        item.insert(
                            "summary".into(),
                            json!([{ "type": "summary_text", "text": block.text }]),
                        );
                        item.insert(
                            "content".into(),
                            json!([{ "type": "reasoning_text", "text": block.text }]),
                        );
                        if include_foreign_opaque {
                            if let Some(enc) = block.opaque.as_deref().filter(|s| !s.is_empty()) {
                                item.insert("encrypted_content".into(), json!(enc));
                            }
                        }
                        out.push(Value::Object(item));
                        echoed_block = true;
                    }
                    if !echoed_block && !has_real_reasoning_blocks {
                        if let Some(reasoning) = m.reasoning.as_deref().filter(|s| !s.is_empty()) {
                            out.push(json!({
                                "type": "reasoning",
                                "summary": [{ "type": "summary_text", "text": reasoning }],
                                "content": [{ "type": "reasoning_text", "text": reasoning }],
                            }));
                        }
                    }
                }
                if !m.text.is_empty() {
                    // 对齐 Responses 规范：assistant 历史消息采用标准 `output_text` 内容数组 + completed 状态，
                    // 并将同源捕获的消息级非正文元数据（如 `id`、`phase` 等）合并到唯一消息对象上。
                    let mut msg = Map::new();
                    msg.insert("type".into(), json!("message"));
                    msg.insert("role".into(), json!("assistant"));
                    msg.insert("status".into(), json!("completed"));
                    msg.insert(
                        "content".into(),
                        json!([{ "type": "output_text", "text": m.text }]),
                    );
                    for (k, v) in message_extras {
                        if !is_non_passthrough_message_meta_key(&k) {
                            msg.insert(k, v);
                        }
                    }
                    out.push(Value::Object(msg));
                }
                for tc in &m.tool_calls {
                    let args = super::repair_tool_arguments_for_wire(&tc.name, &tc.arguments);
                    out.push(json!({
                        "type": "function_call",
                        "call_id": tc.id,
                        "name": tc.name,
                        "arguments": args,
                    }));
                }
            }
            Role::Tool => {
                seen_non_system = true;
                let Some(id) = m.tool_call_id.as_deref().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let model_content = super::normalize_tool_result_text_for_wire(&m.text);
                out.push(json!({
                    "type": "function_call_output",
                    "call_id": id,
                    "output": model_content,
                }));
            }
        }
    }
    merge_consecutive_user(out)
}

/// Merge consecutive `role:"user"` wire entries into ONE with concatenated discrete parts.
/// Preserves discrete input_text / input_image block boundaries so that frozen synthetic user
/// prefixes (project instructions, memory, skills) and user prompts stay as distinct parts
/// within a single initial user turn.
fn merge_consecutive_user(input: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(input.len());
    for item in input {
        let is_user = item.get("type").and_then(Value::as_str) == Some("message")
            && item.get("role").and_then(Value::as_str) == Some("user");
        let prev_user = out.last().is_some_and(|p| {
            p.get("type").and_then(Value::as_str) == Some("message")
                && p.get("role").and_then(Value::as_str) == Some("user")
        });
        if is_user && prev_user {
            let last = out.last_mut().unwrap();
            let mut last_parts =
                content_to_parts(last.get("content").cloned().unwrap_or(Value::Null));
            let item_parts = content_to_parts(item.get("content").cloned().unwrap_or(Value::Null));
            last_parts.extend(item_parts);
            last["content"] = Value::Array(last_parts);
        } else {
            out.push(item);
        }
    }
    out
}

fn content_to_parts(content: Value) -> Vec<Value> {
    match content {
        Value::Array(arr) => arr,
        Value::String(s) if !s.is_empty() => vec![json!({ "type": "input_text", "text": s })],
        _ => vec![],
    }
}

#[derive(Default)]
struct PendingReasoningState {
    id: Option<String>,
    encrypted_content: Option<String>,
    streamed_text: String,
    saw_delta: bool,
    saw_plain_delta: bool,
}

struct PendingCallState {
    tool_index: u32,
    call_id: String,
    name: String,
    arguments: String,
    /// 是否已在 `StreamEvent::ToolCallDelta` 上首次附带过 `call_id`/`name`。
    announced_meta: bool,
}

struct ResponsesSseDecoder {
    buf: Vec<u8>,
    /// 本端点的 `provider_scope`，用于标记产出 `StreamEvent::ReasoningItem.provider`。
    provider_scope: String,
    /// `output_index -> item_key` 双向路由映射，修复缺省 `output_index` 仅传 `item_id` 时并发工具互踩。
    output_index_to_key: HashMap<u32, String>,
    /// `item_key -> tool_index`，用于流式 `ToolCallDelta.index`。
    key_to_tool_index: HashMap<String, u32>,
    next_tool_index: u32,
    pending_calls: BTreeMap<String, PendingCallState>,
    completed_call_keys: HashSet<String>,
    completed_call_ids: HashSet<String>,
    pending_reasoning: BTreeMap<String, PendingReasoningState>,
    completed_reasoning_keys: HashSet<String>,
    completed_reasoning_ids: HashSet<String>,
    completed_message_keys: HashSet<String>,
    completed_extra_keys: HashSet<String>,
    emitted_done: bool,
    /// True once a visible `TextDelta` has been emitted. Short tool-less calls
    /// (session title) often skip `response.output_text.delta` and only land the
    /// full assistant message on `output_item.done` / `response.completed`.
    emitted_output_text: bool,
    /// 记录是否已流式输出过 refusal 增量，避免 `response.refusal.done` 重复输出。
    emitted_refusal_text: bool,
}

impl Default for ResponsesSseDecoder {
    fn default() -> Self {
        Self::with_scope("responses:default::test".to_string())
    }
}

impl ResponsesSseDecoder {
    fn with_scope(provider_scope: String) -> Self {
        Self {
            buf: Vec::new(),
            provider_scope,
            output_index_to_key: HashMap::new(),
            key_to_tool_index: HashMap::new(),
            next_tool_index: 0,
            pending_calls: BTreeMap::new(),
            completed_call_keys: HashSet::new(),
            completed_call_ids: HashSet::new(),
            pending_reasoning: BTreeMap::new(),
            completed_reasoning_keys: HashSet::new(),
            completed_reasoning_ids: HashSet::new(),
            completed_message_keys: HashSet::new(),
            completed_extra_keys: HashSet::new(),
            emitted_done: false,
            emitted_output_text: false,
            emitted_refusal_text: false,
        }
    }

    /// 结合 `item_id` / `item.id` / `item.call_id` 与 `output_index` 解析稳定 item 路由键。
    fn resolve_item_key(
        &mut self,
        v: &Value,
        item: Option<&Value>,
        fallback_prefix: &str,
    ) -> String {
        let explicit_id = v
            .get("item_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.and_then(|i| {
                    i.get("id")
                        .or_else(|| i.get("call_id"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                })
            })
            .map(str::to_string);
        let output_index = v
            .get("output_index")
            .and_then(Value::as_u64)
            .map(|n| n as u32);

        match (explicit_id, output_index) {
            (Some(id), Some(idx)) => {
                // 如果此前曾用占位键 `idx:{idx}` 登记过 pending，则迁移到真实 `id`。
                if let Some(prev) = self.output_index_to_key.insert(idx, id.clone()) {
                    if prev != id {
                        self.migrate_key(&prev, &id);
                    }
                }
                id
            }
            (Some(id), None) => id,
            (None, Some(idx)) => self
                .output_index_to_key
                .entry(idx)
                .or_insert_with(|| format!("idx:{idx}"))
                .clone(),
            (None, None) => {
                // 两者都缺失时：若仅有一个活跃同类型 pending，复用它；否则生成唯一占位键。
                if fallback_prefix == "fc" && self.pending_calls.len() == 1 {
                    return self.pending_calls.keys().next().unwrap().clone();
                }
                if fallback_prefix == "rs" && self.pending_reasoning.len() == 1 {
                    return self.pending_reasoning.keys().next().unwrap().clone();
                }
                super::generate_random_call_id(fallback_prefix)
            }
        }
    }

    fn migrate_key(&mut self, old_key: &str, new_key: &str) {
        if let Some(call) = self.pending_calls.remove(old_key) {
            let entry = self
                .pending_calls
                .entry(new_key.to_string())
                .or_insert(call);
            let _ = entry;
        }
        if let Some(ti) = self.key_to_tool_index.remove(old_key) {
            self.key_to_tool_index
                .entry(new_key.to_string())
                .or_insert(ti);
        }
        if let Some(rs) = self.pending_reasoning.remove(old_key) {
            let entry = self
                .pending_reasoning
                .entry(new_key.to_string())
                .or_default();
            if entry.id.is_none() {
                entry.id = rs.id;
            }
            if entry.encrypted_content.is_none() {
                entry.encrypted_content = rs.encrypted_content;
            }
            if entry.streamed_text.is_empty() {
                entry.streamed_text = rs.streamed_text;
            }
            entry.saw_delta |= rs.saw_delta;
            entry.saw_plain_delta |= rs.saw_plain_delta;
        }
        if self.completed_message_keys.remove(old_key) {
            self.completed_message_keys.insert(new_key.to_string());
        }
        if self.completed_extra_keys.remove(old_key) {
            self.completed_extra_keys.insert(new_key.to_string());
        }
    }

    fn tool_index_for(&mut self, key: &str, hint: Option<u32>) -> u32 {
        if let Some(&idx) = self.key_to_tool_index.get(key) {
            return idx;
        }
        let idx = hint.unwrap_or(self.next_tool_index);
        self.next_tool_index = self.next_tool_index.max(idx.saturating_add(1));
        self.key_to_tool_index.insert(key.to_string(), idx);
        idx
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<StreamEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some((pos, delim)) = find_event_end(&self.buf) {
            let raw: Vec<u8> = self.buf.drain(..pos).collect();
            let n = delim.min(self.buf.len());
            self.buf.drain(..n);
            if let Some(evs) = self.parse_event(&raw) {
                out.extend(evs);
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.emitted_done {
            return Vec::new();
        }
        self.emitted_done = true;
        let mut evs = Vec::new();
        evs.extend(self.flush_pending_reasoning());
        evs.extend(self.flush_calls());
        evs.push(StreamEvent::Done { truncated: false });
        evs
    }

    fn parse_event(&mut self, raw: &[u8]) -> Option<Vec<StreamEvent>> {
        let text = std::str::from_utf8(raw).ok()?;
        let mut data = String::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.trim_start());
            }
        }
        if data.trim() == "[DONE]" {
            if self.emitted_done {
                return Some(Vec::new());
            }
            self.emitted_done = true;
            let mut evs = Vec::new();
            evs.extend(self.flush_pending_reasoning());
            evs.extend(self.flush_calls());
            evs.push(StreamEvent::Done { truncated: false });
            return Some(evs);
        }
        if super::is_sse_keepalive_or_null(&data) {
            return None;
        }
        let v: Value = serde_json::from_str(&data).ok()?;
        self.dispatch(&v)
    }

    fn emit_reasoning_done_item(&mut self, key: &str, item: &Value, evs: &mut Vec<StreamEvent>) {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if self.completed_reasoning_keys.contains(key)
            || id
                .as_deref()
                .is_some_and(|i| self.completed_reasoning_ids.contains(i))
        {
            return;
        }
        let state = self.pending_reasoning.remove(key).unwrap_or_default();
        let final_id = id.or(state.id);
        let enc = item
            .get("encrypted_content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(state.encrypted_content);
        let extracted = extract_reasoning_item_text(item);
        let full_text = if !extracted.is_empty() {
            extracted
        } else {
            state.streamed_text.clone()
        };

        // 若上游未发流式 reasoning delta，只在 done/completed 给全文，先补发 Reasoning 供展示。
        if !state.saw_delta && !full_text.is_empty() {
            evs.push(StreamEvent::Reasoning(full_text.clone()));
        }

        // 完整克隆上游原始 `type == "reasoning"` JSON 对象，仅移除输出态 `"status"`。
        let raw_item = if let Some(obj) = item.as_object() {
            let mut clean = obj.clone();
            clean.remove("status");
            Some(Value::Object(clean))
        } else {
            None
        };

        if enc.is_some() || !full_text.is_empty() || raw_item.is_some() {
            self.completed_reasoning_keys.insert(key.to_string());
            if let Some(ref fid) = final_id {
                self.completed_reasoning_ids.insert(fid.clone());
            }
            evs.push(StreamEvent::ReasoningItem {
                text: (!full_text.is_empty()).then_some(full_text),
                opaque: enc,
                provider: self.provider_scope.clone(),
                id: final_id,
                raw_item,
            });
        }
    }

    fn flush_pending_reasoning(&mut self) -> Vec<StreamEvent> {
        let keys: Vec<String> = self.pending_reasoning.keys().cloned().collect();
        let mut evs = Vec::new();
        for key in keys {
            if self.completed_reasoning_keys.contains(&key) {
                self.pending_reasoning.remove(&key);
                continue;
            }
            if let Some(state) = self.pending_reasoning.remove(&key) {
                if state.encrypted_content.is_none() && state.streamed_text.is_empty() {
                    continue;
                }
                let mut raw = Map::new();
                raw.insert("type".into(), json!("reasoning"));
                if let Some(ref id) = state.id {
                    raw.insert("id".into(), json!(id));
                }
                if let Some(ref enc) = state.encrypted_content {
                    raw.insert("encrypted_content".into(), json!(enc));
                }
                if !state.streamed_text.is_empty() {
                    if state.saw_plain_delta {
                        raw.insert(
                            "content".into(),
                            json!([{ "type": "reasoning_text", "text": state.streamed_text }]),
                        );
                    } else {
                        raw.insert(
                            "summary".into(),
                            json!([{ "type": "summary_text", "text": state.streamed_text }]),
                        );
                    }
                }
                self.completed_reasoning_keys.insert(key);
                if let Some(ref id) = state.id {
                    self.completed_reasoning_ids.insert(id.clone());
                }
                evs.push(StreamEvent::ReasoningItem {
                    text: (!state.streamed_text.is_empty()).then_some(state.streamed_text),
                    opaque: state.encrypted_content,
                    provider: self.provider_scope.clone(),
                    id: state.id,
                    raw_item: Some(Value::Object(raw)),
                });
            }
        }
        evs
    }

    fn emit_message_meta_item(&mut self, key: &str, item: &Value, evs: &mut Vec<StreamEvent>) {
        let Some(obj) = item.as_object() else {
            return;
        };
        if obj.get("type").and_then(Value::as_str) != Some("message") {
            return;
        }
        if let Some(role) = obj.get("role").and_then(Value::as_str) {
            if role != "assistant" {
                return;
            }
        }
        if !self.completed_message_keys.insert(key.to_string()) {
            return;
        }
        // 仅保留非正文元数据（如 `id`、`phase` 等），禁止将 `content` 原文重复存入 `reasoning_blocks`。
        let fields = sanitize_message_meta_map(obj, true);
        if fields.is_empty() {
            return;
        }
        let id = fields
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        evs.push(StreamEvent::ReasoningItem {
            text: None,
            opaque: None,
            provider: self.provider_scope.clone(),
            id,
            raw_item: Some(json!({
                "protocol": "responses",
                "kind": "message_meta",
                "fields": Value::Object(fields),
            })),
        });
    }

    fn emit_unknown_output_item(&mut self, key: &str, item: &Value, evs: &mut Vec<StreamEvent>) {
        let Some(obj) = item.as_object() else {
            return;
        };
        let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        // 已知核心输出项必须走专用分支，禁止作为未知项原文落入 `reasoning_blocks` 引发下一轮重复回放。
        if item_type.is_empty()
            || matches!(item_type, "message" | "reasoning" | "function_call")
            || !self.completed_extra_keys.insert(key.to_string())
        {
            return;
        }
        let mut raw_map = obj.clone();
        raw_map.remove("status");
        let id = raw_map
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        evs.push(StreamEvent::ReasoningItem {
            text: None,
            opaque: None,
            provider: self.provider_scope.clone(),
            id,
            raw_item: Some(Value::Object(raw_map)),
        });
    }

    fn ingest_completed_output(&mut self, v: &Value, evs: &mut Vec<StreamEvent>) {
        let Some(output) = v
            .pointer("/response/output")
            .or_else(|| v.get("output"))
            .and_then(Value::as_array)
        else {
            return;
        };
        for (i, item) in output.iter().enumerate() {
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            let indexed_key = self.output_index_to_key.get(&(i as u32)).cloned();
            let key = item
                .get("id")
                .or_else(|| item.get("call_id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| indexed_key.clone())
                .unwrap_or_else(|| format!("idx:{i}"));
            match item_type {
                "message" => {
                    if indexed_key
                        .as_deref()
                        .is_some_and(|k| self.completed_message_keys.contains(k))
                    {
                        continue;
                    }
                    self.emit_message_meta_item(&key, item, evs);
                }
                "reasoning" => {
                    self.emit_reasoning_done_item(&key, item, evs);
                }
                "function_call" => {
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if self.completed_call_keys.contains(&key)
                        || (!call_id.is_empty() && self.completed_call_ids.contains(&call_id))
                    {
                        continue;
                    }
                    let pending = self.pending_calls.remove(&key);
                    let final_id = if !call_id.is_empty() {
                        call_id
                    } else if let Some(ref p) = pending {
                        p.call_id.clone()
                    } else {
                        super::generate_random_call_id("fc")
                    };
                    let final_name = if !name.is_empty() {
                        name
                    } else {
                        pending.as_ref().map(|p| p.name.clone()).unwrap_or_default()
                    };
                    let raw_args = item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| pending.map(|p| p.arguments))
                        .unwrap_or_default();
                    if !final_id.is_empty() || !final_name.is_empty() {
                        self.completed_call_keys.insert(key);
                        self.completed_call_ids.insert(final_id.clone());
                        let arguments = if raw_args.trim().is_empty() {
                            "{}".to_string()
                        } else {
                            raw_args
                        };
                        evs.push(StreamEvent::ToolCall(ToolCall {
                            id: final_id,
                            name: final_name,
                            arguments,
                        }));
                    }
                }
                _ => {
                    if indexed_key
                        .as_deref()
                        .is_some_and(|k| self.completed_extra_keys.contains(k))
                    {
                        continue;
                    }
                    self.emit_unknown_output_item(&key, item, evs);
                }
            }
        }
    }

    fn dispatch(&mut self, v: &Value) -> Option<Vec<StreamEvent>> {
        let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
        // 兼容未带 `"type"` 但包含顶层 `"error"` 对象的代理错误帧，绝不静默丢弃。
        if ty.is_empty() && v.get("error").is_some() {
            let detail = super::extract_http_error_detail(&v.to_string());
            let code = super::extract_provider_error_code_from_value(v);
            let message = if detail.is_empty() {
                "responses stream error".to_string()
            } else {
                detail
            };
            self.emitted_done = true;
            return Some(vec![StreamEvent::Error(super::build_stream_json_error(
                v, message, code,
            ))]);
        }
        match ty {
            "response.created" => {
                let id = v
                    .pointer("/response/id")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let model = v
                    .pointer("/response/model")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let mut evs = Vec::new();
                if let Some(id) = id {
                    evs.push(StreamEvent::ResponseId(id));
                }
                if let Some(model) = model {
                    evs.push(StreamEvent::ResponseModel(model));
                }
                Some(evs)
            }
            "response.output_text.delta" => v
                .get("delta")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    self.emitted_output_text = true;
                    vec![StreamEvent::TextDelta(s.to_string())]
                }),
            "response.output_text.done" => {
                if self.emitted_output_text {
                    return Some(vec![]);
                }
                v.get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        self.emitted_output_text = true;
                        vec![StreamEvent::TextDelta(s.to_string())]
                    })
            }
            "response.refusal.delta" => v
                .get("delta")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    self.emitted_output_text = true;
                    self.emitted_refusal_text = true;
                    vec![StreamEvent::TextDelta(s.to_string())]
                }),
            "response.refusal.done" => {
                if self.emitted_refusal_text {
                    return Some(vec![]);
                }
                v.get("refusal")
                    .or_else(|| v.get("text"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        self.emitted_output_text = true;
                        self.emitted_refusal_text = true;
                        vec![StreamEvent::TextDelta(s.to_string())]
                    })
            }
            "response.reasoning_summary_text.delta"
            | "response.reasoning_text.delta"
            | "response.reasoning.delta" => {
                let delta = v.get("delta").and_then(Value::as_str).unwrap_or("");
                if delta.is_empty() {
                    return Some(vec![]);
                }
                let key = self.resolve_item_key(v, None, "rs");
                let entry = self.pending_reasoning.entry(key).or_default();
                entry.saw_delta = true;
                if ty == "response.reasoning_text.delta" || ty == "response.reasoning.delta" {
                    entry.saw_plain_delta = true;
                }
                entry.streamed_text.push_str(delta);
                Some(vec![StreamEvent::Reasoning(delta.to_string())])
            }
            "response.reasoning_summary_text.done"
            | "response.reasoning_text.done"
            | "response.reasoning.done" => {
                let text = v.get("text").and_then(Value::as_str).unwrap_or("");
                if text.is_empty() {
                    return Some(vec![]);
                }
                let key = self.resolve_item_key(v, None, "rs");
                let entry = self.pending_reasoning.entry(key).or_default();
                if ty == "response.reasoning_text.done" || ty == "response.reasoning.done" {
                    entry.saw_plain_delta = true;
                }
                if !entry.saw_delta {
                    entry.saw_delta = true;
                    entry.streamed_text.push_str(text);
                    return Some(vec![StreamEvent::Reasoning(text.to_string())]);
                }
                Some(vec![])
            }
            "response.function_call_arguments.delta" => {
                let key = self.resolve_item_key(v, None, "fc");
                let hint = v
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .map(|n| n as u32);
                let tool_index = self.tool_index_for(&key, hint);
                let delta = v.get("delta").and_then(Value::as_str).unwrap_or("");
                let entry = self
                    .pending_calls
                    .entry(key)
                    .or_insert_with(|| PendingCallState {
                        tool_index,
                        call_id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                        announced_meta: false,
                    });
                entry.arguments.push_str(delta);
                let (delta_id, delta_name) = if !entry.announced_meta
                    && (!entry.call_id.is_empty() || !entry.name.is_empty())
                {
                    entry.announced_meta = true;
                    (
                        (!entry.call_id.is_empty()).then(|| entry.call_id.clone()),
                        (!entry.name.is_empty()).then(|| entry.name.clone()),
                    )
                } else {
                    (None, None)
                };
                Some(vec![StreamEvent::ToolCallDelta {
                    index: entry.tool_index,
                    id: delta_id,
                    name: delta_name,
                    arguments: delta.to_string(),
                }])
            }
            "response.function_call_arguments.done" => {
                let key = self.resolve_item_key(v, None, "fc");
                let hint = v
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .map(|n| n as u32);
                let tool_index = self.tool_index_for(&key, hint);
                if let Some(args) = v.get("arguments").and_then(Value::as_str) {
                    let entry = self
                        .pending_calls
                        .entry(key)
                        .or_insert_with(|| PendingCallState {
                            tool_index,
                            call_id: String::new(),
                            name: String::new(),
                            arguments: String::new(),
                            announced_meta: false,
                        });
                    if !args.is_empty() {
                        entry.arguments = args.to_string();
                    }
                }
                Some(vec![])
            }
            "response.output_item.added" | "response.output_item.done" => {
                let item = v.get("item")?;
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                match item_type {
                    "function_call" => {
                        let key = self.resolve_item_key(v, Some(item), "fc");
                        let hint = v
                            .get("output_index")
                            .and_then(Value::as_u64)
                            .map(|n| n as u32);
                        let tool_index = self.tool_index_for(&key, hint);
                        let id = item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let args = item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let entry = self.pending_calls.entry(key.clone()).or_insert_with(|| {
                            PendingCallState {
                                tool_index,
                                call_id: String::new(),
                                name: String::new(),
                                arguments: String::new(),
                                announced_meta: false,
                            }
                        });
                        if !id.is_empty() {
                            entry.call_id = id;
                        }
                        if !name.is_empty() {
                            entry.name = name;
                        }
                        if !args.is_empty() {
                            entry.arguments = args;
                        }
                        if ty == "response.output_item.done" {
                            if let Some(call) = self.pending_calls.remove(&key) {
                                let final_id = if call.call_id.is_empty() {
                                    super::generate_random_call_id("fc")
                                } else {
                                    call.call_id
                                };
                                self.completed_call_keys.insert(key);
                                self.completed_call_ids.insert(final_id.clone());
                                let arguments = if call.arguments.trim().is_empty() {
                                    "{}".to_string()
                                } else {
                                    call.arguments
                                };
                                return Some(vec![StreamEvent::ToolCall(ToolCall {
                                    id: final_id,
                                    name: call.name,
                                    arguments,
                                })]);
                            }
                        }
                        Some(vec![])
                    }
                    "message" => {
                        let key = self.resolve_item_key(v, Some(item), "msg");
                        let mut evs = Vec::new();
                        if !self.emitted_output_text {
                            if let Some(text) = message_item_text(item) {
                                self.emitted_output_text = true;
                                evs.push(StreamEvent::TextDelta(text));
                            }
                        }
                        if ty == "response.output_item.done" {
                            self.emit_message_meta_item(&key, item, &mut evs);
                        }
                        Some(evs)
                    }
                    "reasoning" => {
                        let key = self.resolve_item_key(v, Some(item), "rs");
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let enc = item
                            .get("encrypted_content")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let entry = self.pending_reasoning.entry(key.clone()).or_default();
                        if id.is_some() {
                            entry.id = id;
                        }
                        if enc.is_some() {
                            entry.encrypted_content = enc;
                        }
                        if ty != "response.output_item.done" {
                            return Some(vec![]);
                        }
                        let mut evs = Vec::new();
                        self.emit_reasoning_done_item(&key, item, &mut evs);
                        Some(evs)
                    }
                    _ => {
                        if ty == "response.output_item.done" {
                            let key = self.resolve_item_key(v, Some(item), "extra");
                            let mut evs = Vec::new();
                            self.emit_unknown_output_item(&key, item, &mut evs);
                            Some(evs)
                        } else {
                            Some(vec![])
                        }
                    }
                }
            }
            "response.completed" | "response.done" | "response.incomplete" => {
                let mut evs = Vec::new();
                let incomplete_reason = v
                    .pointer("/response/incomplete_details/reason")
                    .or_else(|| v.pointer("/incomplete_details/reason"))
                    .and_then(Value::as_str);
                if incomplete_reason == Some("content_filter") {
                    self.emitted_done = true;
                    return Some(vec![StreamEvent::Error(ProviderError {
                        retryable: false,
                        message: "responses blocked by content_filter".to_string(),
                        code: Some("content_filter".to_string()),
                        ..Default::default()
                    })]);
                }
                self.ingest_completed_output(v, &mut evs);
                evs.extend(self.flush_pending_reasoning());
                evs.extend(self.flush_calls());
                if !self.emitted_output_text {
                    if let Some(text) = completed_output_text(v) {
                        self.emitted_output_text = true;
                        evs.push(StreamEvent::TextDelta(text));
                    }
                }
                if let Some(usage) = v.pointer("/response/usage").or_else(|| v.get("usage")) {
                    evs.push(StreamEvent::Usage(parse_usage(usage)));
                }
                let truncated =
                    ty == "response.incomplete" || incomplete_reason == Some("max_output_tokens");
                self.emitted_done = true;
                evs.push(StreamEvent::Done { truncated });
                Some(evs)
            }
            "response.failed" | "error" => {
                let msg = v
                    .pointer("/response/error/message")
                    .or_else(|| v.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or("responses error")
                    .to_string();
                let code = v
                    .pointer("/response/error/code")
                    .or_else(|| v.pointer("/error/code"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| super::extract_provider_error_code_from_value(v));
                self.emitted_done = true;
                Some(vec![StreamEvent::Error(super::build_stream_json_error(
                    v, msg, code,
                ))])
            }
            _ => None,
        }
    }

    fn flush_calls(&mut self) -> Vec<StreamEvent> {
        let keys: Vec<String> = self.pending_calls.keys().cloned().collect();
        keys.into_iter()
            .filter_map(|k| {
                let call = self.pending_calls.remove(&k)?;
                if call.call_id.is_empty() && call.name.is_empty() {
                    return None;
                }
                let id = if call.call_id.is_empty() {
                    super::generate_random_call_id("fc")
                } else {
                    call.call_id
                };
                self.completed_call_keys.insert(k);
                self.completed_call_ids.insert(id.clone());
                let arguments = if call.arguments.trim().is_empty() {
                    "{}".to_string()
                } else {
                    call.arguments
                };
                Some(StreamEvent::ToolCall(ToolCall {
                    id,
                    name: call.name,
                    arguments,
                }))
            })
            .collect()
    }
}

/// 从 Responses `type == "reasoning"` 项中提取可读思考文本（优先 `content[].reasoning_text`，
/// 其次 `summary[].summary_text`）。
fn extract_reasoning_item_text(item: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for p in content {
            if let Some(t) = p
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                parts.push(t);
            }
        }
    }
    if parts.is_empty() {
        if let Some(summary) = item.get("summary").and_then(Value::as_array) {
            for p in summary {
                if let Some(t) = p
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    parts.push(t);
                }
            }
        }
    }
    parts.join("\n")
}

fn message_item_text(item: &Value) -> Option<String> {
    let content = item.get("content")?;
    if let Some(text) = content.as_str().filter(|s| !s.is_empty()) {
        return Some(text.to_string());
    }
    let mut out = String::new();
    for part in content.as_array()? {
        let ty = part.get("type").and_then(Value::as_str).unwrap_or("");
        if ty == "refusal" {
            if let Some(text) = part
                .get("refusal")
                .or_else(|| part.get("text"))
                .and_then(Value::as_str)
            {
                out.push_str(text);
            }
            continue;
        }
        if !matches!(ty, "output_text" | "text" | "") {
            continue;
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            out.push_str(text);
        } else if let Some(text) = part.as_str() {
            out.push_str(text);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn completed_output_text(v: &Value) -> Option<String> {
    let output = v
        .pointer("/response/output")
        .or_else(|| v.get("output"))
        .and_then(Value::as_array)?;
    let mut out = String::new();
    for item in output {
        let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
        if ty != "message" && ty != "" {
            continue;
        }
        if let Some(text) = message_item_text(item) {
            out.push_str(&text);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn parse_usage(usage: &Value) -> TokenUsage {
    let prompt = usage
        .get("input_tokens")
        .or_else(|| usage.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let completion = usage
        .get("output_tokens")
        .or_else(|| usage.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let cached = usage
        .pointer("/input_tokens_details/cached_tokens")
        .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
        .or_else(|| usage.get("prompt_cache_hit_tokens"))
        .or_else(|| usage.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    TokenUsage {
        prompt,
        completion,
        cached,
    }
}

fn find_event_end(buf: &[u8]) -> Option<(usize, usize)> {
    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((i, 4));
    }
    buf.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_kernel::message::{Message, ReasoningBlock};
    use jeikcode_kernel::provider::ReasoningEffort;

    #[test]
    fn format_input_merges_consecutive_users_as_discrete_parts_and_preserves_native_tool_items() {
        let msgs = vec![
            Message::system("sys"),
            Message::synthetic_user("<system-reminder>\ndate\n</system-reminder>"),
            Message::user("query"),
            Message::assistant(
                "hi",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "bash".into(),
                    arguments: "{\"cmd\":\"ls\"}".into(),
                }],
            ),
            Message::tool_result("c1", "ok", false),
        ];
        let out = format_input(&msgs, false, true);
        assert_eq!(out[0]["type"], "message");
        assert_eq!(out[0]["role"], "system");
        assert_eq!(out[1]["role"], "user");
        let content_parts = out[1]["content"]
            .as_array()
            .expect("must be array of parts");
        assert_eq!(
            content_parts.len(),
            2,
            "consecutive users merge into 2 parts"
        );
        assert_eq!(content_parts[0]["type"], "input_text");
        assert_eq!(
            content_parts[0]["text"],
            "<system-reminder>\ndate\n</system-reminder>"
        );
        assert_eq!(content_parts[1]["type"], "input_text");
        assert_eq!(content_parts[1]["text"], "query");
        assert_eq!(out[2]["type"], "message");
        assert_eq!(out[2]["role"], "assistant");
        assert_eq!(out[3]["type"], "function_call");
        assert_eq!(out[3]["call_id"], "c1");
        assert_eq!(out[4]["type"], "function_call_output");
        assert_eq!(out[4]["call_id"], "c1");
    }

    #[test]
    fn format_input_replays_encrypted_reasoning_before_assistant() {
        let mut a = Message::assistant("done", vec![]);
        a.reasoning_blocks = vec![ReasoningBlock {
            text: "thought".into(),
            opaque: Some("cipher".into()),
            provider: Some(LEGACY_RESPONSES_PROVIDER.into()),
            id: Some("rs_6820f383d7c9a1b2".into()),
            raw_item: None,
            rejected_for: vec![],
        }];
        let out = format_input(&[Message::user("q"), a], false, true);
        assert_eq!(out[1]["type"], "reasoning");
        assert_eq!(out[1]["id"], "rs_6820f383d7c9a1b2");
        assert_eq!(out[1]["encrypted_content"], "cipher");
        assert_eq!(out[2]["role"], "assistant");
        assert_eq!(out[2]["status"], "completed");
        assert_eq!(out[2]["content"][0]["type"], "output_text");
        assert_eq!(out[2]["content"][0]["text"], "done");
    }

    #[test]
    fn format_input_replays_plain_reasoning_text_for_deepseek_responses() {
        let mut a = Message::assistant("done", vec![]);
        a.reasoning = Some("deep thinking steps".into());
        let out = format_input(&[Message::user("q"), a], false, true);
        assert_eq!(out[1]["type"], "reasoning");
        assert_eq!(out[1]["content"][0]["type"], "reasoning_text");
        assert_eq!(out[1]["content"][0]["text"], "deep thinking steps");
        assert_eq!(out[1]["summary"][0]["type"], "summary_text");
        assert_eq!(out[1]["summary"][0]["text"], "deep thinking steps");
        assert_eq!(out[2]["role"], "assistant");
        assert_eq!(out[2]["content"][0]["text"], "done");
    }

    #[test]
    fn reasoning_only_model_round_is_dropped_before_reasoning_echo() {
        let mut lost = Message::assistant("", vec![]);
        lost.reasoning = Some("partial thinking".into());
        let out = format_input(
            &[Message::user("first"), lost, Message::user("retry")],
            false,
            true,
        );
        assert_eq!(
            out.len(),
            1,
            "no reasoning-only item / assistant turn may reach the wire"
        );
        assert_eq!(out[0]["role"], "user");
    }

    #[test]
    fn prefix_is_append_only_across_turns() {
        let h1 = vec![
            Message::system("s"),
            Message::synthetic_user("<system-reminder>\nd\n</system-reminder>"),
            Message::user("u1"),
        ];
        let mut h2 = h1.clone();
        h2.push(Message::assistant("a1", vec![]));
        let f1 = format_input(&h1, false, true);
        let f2 = format_input(&h2, false, true);
        for i in 0..f1.len() {
            assert_eq!(
                serde_json::to_string(&f1[i]).unwrap(),
                serde_json::to_string(&f2[i]).unwrap()
            );
        }
    }

    #[test]
    fn body_omits_temperature_when_reasoning_effort_present() {
        let cfg = ResponsesConfig::new("k", "https://api.x.ai/v1", "grok-4.6");
        let body = build_request_body(
            "grok-4.6",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                temperature: Some(0.2),
                reasoning_effort: Some(ReasoningEffort::Low),
                max_tokens: Some(768),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["reasoning"]["effort"], "low");
        assert_eq!(body["max_output_tokens"].as_u64(), Some(768));
        assert!(
            body.get("temperature").is_none(),
            "Responses reasoners reject temperature; got {body}"
        );
    }

    #[test]
    fn body_includes_cache_key_and_encrypted_reasoning() {
        let cfg = ResponsesConfig::new("k", "https://api.x.ai/v1", "grok-4.6");
        let body = build_request_body(
            "grok-4.6",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["prompt_cache_key"], "sess-1");
        assert_eq!(body["include"][0], "reasoning.encrypted_content");
        assert_eq!(body["store"], false);
        assert_eq!(body["reasoning"]["effort"], "high");
    }

    #[test]
    fn custom_effort_reaches_responses_wire_for_any_model() {
        let cfg = ResponsesConfig::new("k", "https://example.invalid/v1", "my-reasoner");
        let body = build_request_body(
            "my-reasoner",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                reasoning_effort: Some(ReasoningEffort::Custom("xhigh".into())),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["reasoning"]["effort"], "xhigh");
    }

    #[test]
    fn exclude_policy_omits_encrypted_replay_but_keeps_effort() {
        let mut cfg = ResponsesConfig::new("k", "https://api.x.ai/v1", "grok-4.6");
        cfg.reasoning_model = Some(false);
        let mut a = Message::assistant("done", vec![]);
        a.reasoning_blocks = vec![ReasoningBlock {
            text: "thought".into(),
            opaque: Some("cipher".into()),
            provider: Some(LEGACY_RESPONSES_PROVIDER.into()),
            id: Some("rs_1".into()),
            raw_item: None,
            rejected_for: vec![],
        }];
        let body = build_request_body(
            "grok-4.6",
            &[Message::user("q"), a],
            &[],
            &ChatOptions {
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Exclude,
            "sess-1",
        );
        assert!(body.get("include").is_none());
        assert_eq!(
            body["reasoning"]["effort"], "high",
            "custom/configured effort still rides the wire when echo is off"
        );
        let input = body["input"].as_array().unwrap();
        assert!(
            input.iter().all(|i| i["type"] != "reasoning"),
            "must not echo encrypted reasoning when not a thinking model: {input:?}"
        );
    }

    #[test]
    fn base64_images_go_out_as_input_image_when_vision_is_on() {
        use jeikcode_kernel::message::ImageContent;
        let mut user = Message::user("look");
        user.images = vec![ImageContent {
            media_type: "image/png".into(),
            data: "QUJD".into(),
            origin: None,
        }];
        let off = format_input(&[user.clone()], false, false);
        assert_eq!(off[0]["content"], "look", "vision-off drops image bytes");
        let on = format_input(&[user], true, false);
        let parts = on[0]["content"].as_array().expect("multimodal array");
        assert_eq!(parts[0]["type"], "input_text");
        assert_eq!(parts[1]["type"], "input_image");
        assert_eq!(parts[1]["image_url"], "data:image/png;base64,QUJD");
    }

    #[test]
    fn function_tools_opt_out_of_responses_strict_normalization() {
        // Responses 默认会尝试 strict 化：把 schema 的可选字段全部变成必填。
        // 显式 `strict: false` 才能保留 best-effort 调用，字段的"可选"语义才生效。
        let cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5");
        let tools = vec![ToolDef {
            name: "todo_write".into(),
            description: "d".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "actions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": { "content": { "type": "string" } },
                            "required": []
                        }
                    }
                },
                "required": ["actions"]
            }),
        }];
        let body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        let tool = &body["tools"][0];
        assert_eq!(
            tool["strict"],
            json!(false),
            "Responses must not auto-strictify optional tool fields"
        );
        assert_eq!(
            tool["parameters"]["properties"]["actions"]["items"]["required"],
            json!([]),
            "the nested optional-field declaration must survive sanitization"
        );
    }

    #[test]
    fn sse_decoder_emits_text_tool_reasoning_and_usage() {
        let mut dec = ResponsesSseDecoder::default();
        let chunk = concat!(
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"c1\",\"name\":\"bash\",\"arguments\":\"{}\"}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_stream_01\",\"encrypted_content\":\"enc\"}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":3,\"input_tokens_details\":{\"cached_tokens\":8}}}}\n\n"
        );
        let evs = dec.feed(chunk.as_bytes());
        assert!(evs
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "hi")));
        assert!(evs
            .iter()
            .any(|e| matches!(e, StreamEvent::ToolCall(tc) if tc.id == "c1" && tc.name == "bash")));
        assert!(evs.iter().any(|e| matches!(
            e,
            StreamEvent::ReasoningItem { opaque, id, raw_item, .. }
                if opaque.as_deref() == Some("enc")
                    && id.as_deref() == Some("rs_stream_01")
                    && raw_item.as_ref().and_then(|v| v.get("encrypted_content")).and_then(Value::as_str) == Some("enc")
        )));
        assert!(evs
            .iter()
            .any(|e| matches!(e, StreamEvent::Usage(u) if u.prompt == 10 && u.cached == 8)));
        assert!(evs.iter().any(|e| matches!(e, StreamEvent::Done { .. })));
    }

    #[test]
    fn sse_message_item_done_emits_text_when_no_deltas() {
        let mut dec = ResponsesSseDecoder::default();
        let chunk = concat!(
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Fix login error\"}]}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":4,\"output_tokens\":3}}}\n\n",
        );
        let evs = dec.feed(chunk.as_bytes());
        assert!(
            evs.iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "Fix login error")),
            "tool-less Responses message items must become TextDelta; got {evs:?}"
        );
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, StreamEvent::TextDelta(_)))
                .count(),
            1,
            "completed output must not duplicate already-emitted message text"
        );
    }

    #[test]
    fn sse_completed_output_emits_text_when_no_item_events() {
        let mut dec = ResponsesSseDecoder::default();
        let chunk = concat!(
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"Session title\"}]}],\"usage\":{\"input_tokens\":2,\"output_tokens\":2}}}\n\n",
        );
        let evs = dec.feed(chunk.as_bytes());
        assert!(
            evs.iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "Session title")),
            "response.completed output[] must yield TextDelta when deltas were skipped; got {evs:?}"
        );
    }

    #[test]
    fn body_uses_effort_only_and_respects_model_max_output_tokens() {
        let mut cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5");
        cfg.thinking_budget = Some(16384);
        cfg.max_tokens = Some(65536); // Explicit model max tokens

        let body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["reasoning"]["effort"], "high");
        // Responses has no official numeric thinking-budget field; the
        // configured `thinking_budget` is deliberately ignored.
        assert!(body["reasoning"].get("max_tokens").is_none());
        // directly outputs model's configured max tokens, no auto expansion
        assert_eq!(body["max_output_tokens"].as_u64(), Some(65536));
        assert!(body.get("temperature").is_none());

        // When max_tokens is unset, defaults to 65536
        cfg.max_tokens = None;
        let body_default = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body_default["max_output_tokens"].as_u64(), Some(65536));

        // The output budget is never inflated by thinking config.
        cfg.max_tokens = Some(8192);
        let body_expanded = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                reasoning_effort: Some(ReasoningEffort::High),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body_expanded["max_output_tokens"].as_u64(), Some(8192));
    }

    #[test]
    fn body_suppresses_budget_when_effort_off() {
        let mut cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5");
        cfg.thinking_budget = Some(16384);
        cfg.max_tokens = Some(8192);

        let body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                reasoning_effort: Some(ReasoningEffort::Off),
                temperature: Some(0.7),
                ..Default::default()
            },
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["reasoning"]["effort"], "none");
        assert!(body["reasoning"].get("max_tokens").is_none());
        assert_eq!(body["max_output_tokens"].as_u64(), Some(8192));
        assert!((body["temperature"].as_f64().unwrap() - 0.7).abs() < 1e-4);
    }

    #[test]
    fn responses_passthrough_same_scope_raw_item_strips_status_and_translates_foreign_optimistically(
    ) {
        // 同源 raw_item（带输出态 status）必须原样克隆并仅剥离 status；
        // 跨源非空明文思考以 summary+content 乐观转译，不伪造 id/encrypted_content；
        // Gemini 纯签名锚点则跳过不发空推理块。
        let mut relay_cfg =
            ResponsesConfig::new("k", "https://custom-relay.internal/v1", "my-private-model");
        relay_cfg.provider_identity = Some("my-relay-1".into());
        let relay_scope = responses_provider_scope(&relay_cfg);

        let mut dec = ResponsesSseDecoder::with_scope(relay_scope.clone());
        let sse = concat!(
            "event: response.reasoning_text.delta\n",
            "data: {\"type\":\"response.reasoning_text.delta\",\"item_id\":\"rs_1\",\"delta\":\"step 1\"}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"status\":\"completed\",\"encrypted_content\":\"enc_xyz\",\"content\":[{\"type\":\"reasoning_text\",\"text\":\"step 1\"}]}}\n\n",
        );
        let evs = dec.feed(sse.as_bytes());
        let raw_item = evs.iter().find_map(|e| match e {
            StreamEvent::ReasoningItem {
                provider,
                id,
                raw_item,
                ..
            } if provider == &relay_scope && id.as_deref() == Some("rs_1") => raw_item.clone(),
            _ => None,
        });
        let raw_item = raw_item.expect("must capture raw_item");
        assert!(raw_item.get("status").is_none(), "status must be stripped");
        assert_eq!(raw_item["encrypted_content"], "enc_xyz");

        let mut assistant = Message::assistant("done", vec![]);
        assistant.reasoning = Some("step 1".into());
        assistant.reasoning_blocks = vec![
            ReasoningBlock {
                text: "step 1".into(),
                opaque: Some("enc_xyz".into()),
                provider: Some(relay_scope),
                id: Some("rs_1".into()),
                raw_item: Some(raw_item),
                rejected_for: vec![],
            },
            // Gemini 纯签名锚点：不应转译为 Responses 推理块
            ReasoningBlock {
                text: String::new(),
                opaque: Some("gem_sig".into()),
                provider: Some("gemini:default::gemini-3-pro".into()),
                id: None,
                raw_item: Some(
                    json!({"protocol":"gemini","kind":"tool_signature","signature":"gem_sig"}),
                ),
                rejected_for: vec![],
            },
        ];

        // 1. 同端点：100% 原样还包（保留 encrypted_content 与 content，不含 status）
        let same_body = build_request_body(
            "my-private-model",
            &[Message::user("q1"), assistant.clone(), Message::user("q2")],
            &[],
            &ChatOptions::default(),
            &relay_cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        let same_input = same_body["input"].as_array().unwrap();
        assert_eq!(same_input[1]["type"], "reasoning");
        assert_eq!(same_input[1]["id"], "rs_1");
        assert_eq!(same_input[1]["encrypted_content"], "enc_xyz");
        assert!(same_input[1].get("status").is_none());

        // 2. 切到不同目标端（例如另一个 Responses 模型）：不泄漏源端密文与 ID，乐观转译可读明文
        let mut other_cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5.4");
        other_cfg.provider_identity = Some("openai".into());
        let switched_body = build_request_body(
            "gpt-5.4",
            &[Message::user("q1"), assistant, Message::user("q2")],
            &[],
            &ChatOptions::default(),
            &other_cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        let switched_input = switched_body["input"].as_array().unwrap();
        assert_eq!(switched_input[1]["type"], "reasoning");
        assert!(
            switched_input[1].get("id").is_none(),
            "must not forward foreign id"
        );
        assert!(
            switched_input[1].get("encrypted_content").is_none(),
            "must not forward foreign ciphertext"
        );
        assert_eq!(switched_input[1]["content"][0]["type"], "reasoning_text");
        assert_eq!(switched_input[1]["summary"][0]["type"], "summary_text");
    }

    #[test]
    fn responses_passthrough_drops_empty_encrypted_content() {
        let mut cfg = ResponsesConfig::new("k", "https://api.stepfun.com/v1", "step-5");
        cfg.provider_identity = Some("step".into());
        let scope = responses_provider_scope(&cfg);
        let mut assistant = Message::assistant("done", vec![]);
        assistant.reasoning_blocks = vec![ReasoningBlock {
            text: "step".into(),
            opaque: None,
            provider: Some(scope.clone()),
            id: Some("rs_1".into()),
            raw_item: Some(json!({
                "type": "reasoning",
                "id": "rs_1",
                "summary": [],
                "content": [{ "type": "reasoning_text", "text": "step" }],
                "encrypted_content": "",
                "status": "completed",
            })),
            rejected_for: vec![],
        }];

        let body = build_request_body(
            "step-5",
            &[Message::user("q1"), assistant, Message::user("q2")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        let input = body["input"].as_array().unwrap();
        let reasoning = input
            .iter()
            .find(|item| item.get("type") == Some(&json!("reasoning")))
            .unwrap();
        assert!(reasoning.get("encrypted_content").is_none());
        assert_eq!(reasoning["id"], "rs_1");
    }

    #[test]
    fn sse_concurrent_tool_calls_with_only_item_id_do_not_overwrite() {
        let mut dec = ResponsesSseDecoder::default();
        // 省略 output_index，仅提供 item_id：两个并行工具绝不能互相覆盖。
        let chunk = concat!(
            "data: null\n\n",
            "data: : keepalive\n\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"fc_a\",\"call_id\":\"call_a\",\"name\":\"read\"}}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"fc_b\",\"call_id\":\"call_b\",\"name\":\"grep\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_a\",\"delta\":\"{\\\"path\\\":\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_b\",\"delta\":\"{\\\"q\\\":\\\"hi\\\"}\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_a\",\"arguments\":\"{\\\"path\\\":\\\"src/lib.rs\\\"}\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"id\":\"fc_a\",\"call_id\":\"call_a\",\"name\":\"read\"}}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"id\":\"fc_b\",\"call_id\":\"call_b\",\"name\":\"grep\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":5}}}\n\n",
        );
        let evs = dec.feed(chunk.as_bytes());
        let calls: Vec<&ToolCall> = evs
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ToolCall(tc) => Some(tc),
                _ => None,
            })
            .collect();
        assert_eq!(
            calls.len(),
            2,
            "must emit both concurrent tool calls: {calls:?}"
        );
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].arguments, r#"{"path":"src/lib.rs"}"#);
        assert_eq!(calls[1].id, "call_b");
        assert_eq!(calls[1].arguments, r#"{"q":"hi"}"#);
    }

    #[test]
    fn responses_mid_conversation_system_lowers_to_developer_and_truncates_cache_key() {
        let cfg = ResponsesConfig::new("k", "https://proxy.example/v1/responses", "gpt-5");
        let p = ResponsesProvider::new(cfg.clone()).unwrap();
        assert_eq!(p.url, "https://proxy.example/v1/responses");
        assert!(
            !p.excludes_reasoning_history(),
            "Responses defaults to Include without name heuristics"
        );

        let msgs = vec![
            Message::system("lead sys"),
            Message::user("hi"),
            Message::system("mid update"),
            Message::assistant(
                "ok",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: r#"{"file_path":"D:\test\foo.rs"}"#.into(),
                }],
            ),
            Message::tool_result("c1", "", false),
        ];
        let long_session = "s".repeat(100);
        let body = build_request_body(
            "gpt-5",
            &msgs,
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            &long_session,
        );
        assert_eq!(
            body["prompt_cache_key"].as_str().unwrap().chars().count(),
            64
        );
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "system");
        assert_eq!(input[2]["role"], "developer");
        assert_eq!(input[2]["content"], "mid update");
        assert!(
            input[4]["arguments"]
                .as_str()
                .unwrap()
                .contains("\\\\test\\\\foo.rs"),
            "Windows path must be repaired before wire send: {}",
            input[4]["arguments"]
        );
        assert_eq!(input[5]["output"], "(no tool output)");
    }

    #[test]
    fn sse_handles_refusal_content_filter_and_untyped_error_frames() {
        let mut dec1 = ResponsesSseDecoder::default();
        let evs1 = dec1.feed(
            b"data: {\"type\":\"response.refusal.done\",\"refusal\":\"cannot comply\"}\n\n\
              data: {\"type\":\"response.incomplete\",\"response\":{\"incomplete_details\":{\"reason\":\"content_filter\"}}}\n\n",
        );
        assert!(evs1
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "cannot comply")));
        assert!(evs1.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if err.code.as_deref() == Some("content_filter")
        )));

        let mut dec2 = ResponsesSseDecoder::default();
        let evs2 = dec2
            .feed(b"data: {\"error\":{\"message\":\"proxy boom\",\"code\":\"upstream_err\"}}\n\n");
        assert!(evs2.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if err.code.as_deref() == Some("upstream_err") && err.message.contains("proxy boom")
        )));
    }

    #[test]
    fn sse_response_failed_preserves_context_length_exceeded_code() {
        let mut dec = ResponsesSseDecoder::default();
        let chunk = concat!(
            "event: response.failed\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"Your input exceeds the context window of this model.\"}}}\n\n",
        );
        let evs = dec.feed(chunk.as_bytes());
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            StreamEvent::Error(err) => {
                assert_eq!(err.code.as_deref(), Some("context_length_exceeded"));
                assert!(
                    err.is_context_overflow(),
                    "SSE response.failed overflow error must trigger kernel hard-overflow recovery"
                );
            }
            other => panic!("expected StreamEvent::Error, got {other:?}"),
        }
    }

    #[test]
    fn blind_capture_preserves_unknown_output_item_strips_status_and_isolates_cross_scope() {
        let mut dec = ResponsesSseDecoder::with_scope("responses:custom::model-x".to_string());
        let sse = concat!(
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"vendor_state\",\"id\":\"vs_1\",\"status\":\"completed\",\"encrypted_blob\":\"xyz\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"vendor_state\",\"id\":\"vs_1\",\"status\":\"completed\",\"encrypted_blob\":\"xyz\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
        );
        let evs = dec.feed(sse.as_bytes());
        let items: Vec<(String, Value)> = evs
            .into_iter()
            .filter_map(|e| match e {
                StreamEvent::ReasoningItem {
                    provider, raw_item, ..
                } => Some((provider, raw_item?)),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 1, "must dedupe output_item.done and completed");
        assert_eq!(items[0].1["type"], json!("vendor_state"));
        assert_eq!(items[0].1["encrypted_blob"], json!("xyz"));
        assert!(items[0].1.get("status").is_none());

        let mut msg = Message::assistant("ok", vec![]);
        msg.reasoning_blocks = vec![ReasoningBlock {
            text: String::new(),
            opaque: None,
            provider: Some(items[0].0.clone()),
            id: Some("vs_1".into()),
            raw_item: Some(items[0].1.clone()),
            rejected_for: vec![],
        }];

        let same_input = format_input_for_responses(
            std::slice::from_ref(&msg),
            false,
            true,
            "responses:custom::model-x",
        );
        assert_eq!(same_input[0]["type"], json!("vendor_state"));
        assert_eq!(same_input[0]["encrypted_blob"], json!("xyz"));
        assert!(same_input[0].get("status").is_none());

        let cross_input = format_input_for_responses(&[msg], false, true, "responses:other::gpt-5");
        assert!(
            !cross_input
                .iter()
                .any(|v| v.get("type") == Some(&json!("vendor_state"))),
            "unknown custom item must not leak across scopes"
        );
    }

    #[tokio::test]
    async fn foreign_reasoning_escalates_unsigned_then_encrypted_content_then_kernel_strip() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        fn read_req_body(s: &mut std::net::TcpStream) -> Value {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            while let Ok(n) = s.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let clen = headers
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    let mut remaining = clen.saturating_sub(buf.len() - (pos + 4));
                    while remaining > 0 {
                        match s.read(&mut tmp) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                remaining = remaining.saturating_sub(n);
                            }
                        }
                    }
                    return serde_json::from_slice(&buf[(pos + 4)..]).unwrap_or(Value::Null);
                }
            }
            Value::Null
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let bodies_w = bodies.clone();

        let handle = std::thread::spawn(move || {
            // 1) Reject unsigned foreign reasoning (Stage 1)
            let (mut s1, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_body(&mut s1));
            let err1 = r#"{"error":{"message":"Missing encrypted_content on reasoning item"}}"#;
            s1.write_all(
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err1.len(),
                    err1
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s1);

            // 2) Accept Stage 2 (with encrypted_content = foreign opaque)
            let (mut s2, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_body(&mut s2));
            let sse = concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"stage2 ok\"}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
            );
            s2.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}")
                    .as_bytes(),
            )
            .unwrap();
            drop(s2);

            // 3) Reject Stage 2 as well on strict server -> returns Err(400) for kernel Stage 3 strip
            let (mut s3, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_body(&mut s3));
            let err3 = r#"{"error":{"message":"Invalid encrypted_content signature"}}"#;
            s3.write_all(
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err3.len(),
                    err3
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s3);
        });

        let mut foreign = Message::assistant("hi", vec![]);
        foreign.reasoning_blocks = vec![ReasoningBlock {
            text: "chain of thought".into(),
            opaque: Some("sig-foreign".into()),
            provider: Some("anthropic:default::claude-4".into()),
            id: None,
            raw_item: None,
            rejected_for: vec![],
        }];
        let msgs = vec![Message::user("hello"), foreign, Message::user("next")];

        let cfg = ResponsesConfig::new("k", format!("http://127.0.0.1:{port}"), "resp-model");
        let provider = ResponsesProvider::new(cfg).unwrap();
        let stream = provider
            .chat_stream(&msgs, &[], &ChatOptions::default())
            .await
            .expect("Stage 1 -> Stage 2 retry must succeed");
        let evs: Vec<StreamEvent> = stream.collect().await;
        assert!(evs
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "stage2 ok")));

        // Subsequent request uses persisted foreign_sig_passthrough; if server rejects 400, returns Err for Stage 3
        let err = match provider
            .chat_stream(&msgs, &[], &ChatOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("strict rejection on Stage 2 must bubble Err(400) to kernel Stage 3"),
        };
        let _ = handle.join();
        assert_eq!(err.http_status, Some(400));

        let sent = bodies.lock().unwrap();
        assert_eq!(sent.len(), 3);
        // Attempt 1 (Stage 1): reasoning without encrypted_content
        let r1 = sent[0]["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v.get("type") == Some(&json!("reasoning")))
            .unwrap();
        assert!(r1.get("encrypted_content").is_none());
        // Attempt 2 (Stage 2): reasoning with encrypted_content = sig-foreign
        let r2 = sent[1]["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v.get("type") == Some(&json!("reasoning")))
            .unwrap();
        assert_eq!(r2["encrypted_content"], json!("sig-foreign"));
        // Attempt 3: still sends encrypted_content directly, then surfaces 400 for kernel strip
        let r3 = sent[2]["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v.get("type") == Some(&json!("reasoning")))
            .unwrap();
        assert_eq!(r3["encrypted_content"], json!("sig-foreign"));
    }

    #[test]
    fn session_compat_memory_restores_across_reconstructed_providers_within_same_session() {
        let cfg = ResponsesConfig::new("k", "https://ark.example/api/v3", "doubao-seed");
        let scope = responses_provider_scope(&cfg);
        crate::provider::update_session_compat("sess-swap-resp", &scope, |p| {
            p.responses_strict_unsupported = true;
            p.responses_foreign_sig_passthrough = true;
        });

        let restored = ResponsesProvider::new(cfg.clone()).unwrap();
        restored.bind_session_id("sess-swap-resp");
        assert!(restored.strict_unsupported.load(Ordering::Relaxed));
        assert!(restored.foreign_sig_passthrough.load(Ordering::Relaxed));

        let isolated = ResponsesProvider::new(cfg).unwrap();
        isolated.bind_session_id("sess-other-resp");
        assert!(!isolated.strict_unsupported.load(Ordering::Relaxed));
        assert!(!isolated.foreign_sig_passthrough.load(Ordering::Relaxed));
    }

    #[test]
    fn responses_keeps_strict_false_default_and_maps_prompt_cache_ttl() {
        let mut cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5.4");
        let td = ToolDef {
            name: "todo_write".into(),
            description: "update todos".into(),
            parameters: json!({
                "type": "object",
                "properties": { "items": { "type": "array" } }
            }),
        };
        let b_default = build_request_body(
            &cfg.model,
            &[Message::user("hi")],
            std::slice::from_ref(&td),
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-ttl",
        );
        assert_eq!(b_default["tools"][0]["strict"], json!(false));
        assert!(b_default.get("prompt_cache_retention").is_none());
        assert!(b_default.get("prompt_cache_options").is_none());

        cfg.prompt_cache_ttl = Some("24h".into());
        let b_24h = build_request_body(
            &cfg.model,
            &[Message::user("hi")],
            std::slice::from_ref(&td),
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-ttl",
        );
        assert_eq!(b_24h["prompt_cache_retention"], json!("24h"));
        assert!(b_24h.get("prompt_cache_options").is_none());

        cfg.prompt_cache_ttl = Some("12h".into());
        let b_12h = build_request_body(
            &cfg.model,
            &[Message::user("hi")],
            std::slice::from_ref(&td),
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Include,
            "sess-ttl",
        );
        assert!(b_12h.get("prompt_cache_retention").is_none());
        assert_eq!(b_12h["prompt_cache_options"], json!({ "ttl": "12h" }));

        assert!(!is_strict_field_rejected(&ProviderError {
            http_status: Some(400),
            message: "invalid reasoning.summary".into(),
            ..Default::default()
        }));
    }

    #[test]
    fn workspace_migrated_reminder_survives_model_history_and_merges_into_responses_user_parts() {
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
        let out = format_input(&wire, true, false);
        let tail = out.last().expect("merged responses user item");
        assert_eq!(tail["type"], json!("message"));
        assert_eq!(tail["role"], json!("user"));
        let parts = tail["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"], json!("input_text"));
        assert!(parts[0]["text"]
            .as_str()
            .unwrap()
            .contains("switched this session to a new working directory"));
        assert_eq!(parts[1], json!({ "type": "input_text", "text": "next" }));
    }

    #[test]
    fn message_item_captures_only_metadata_and_merges_into_single_message_on_replay() {
        let mut cfg = ResponsesConfig::new(
            "k",
            "https://api.magpie.local/v1",
            "deepseek-v4.1-flash-1017",
        );
        cfg.provider_identity = Some("magpie".into());
        let scope = responses_provider_scope(&cfg);
        let mut dec = ResponsesSseDecoder::with_scope(scope.clone());

        let sse = concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\"}}\n\n",
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"delta\":\"think\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"status\":\"completed\",\"encrypted_content\":\"enc_r1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"think\"}]}}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":1,\"delta\":\"hello world\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"phase\":\"commentary\",\"vendor_tag\":\"v1\",\"encrypted_content\":\"enc_msg\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello world\"}]}}\n\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":2,\"delta\":\"{}\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":2,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"{}\"}}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"output_index\":3,\"item\":{\"type\":\"vendor_state\",\"id\":\"vs_1\",\"status\":\"completed\",\"opaque_blob\":\"blob_1\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"reasoning\",\"id\":\"rs_1\",\"status\":\"completed\",\"encrypted_content\":\"enc_r1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"think\"}]},{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"status\":\"completed\",\"phase\":\"commentary\",\"vendor_tag\":\"v1\",\"encrypted_content\":\"enc_msg\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello world\"}]},{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"read\",\"arguments\":\"{}\"},{\"type\":\"vendor_state\",\"id\":\"vs_1\",\"status\":\"completed\",\"opaque_blob\":\"blob_1\"}],\"usage\":{\"input_tokens\":10,\"output_tokens\":20}}}\n\n",
        );

        let evs = dec.feed(sse.as_bytes());
        let text_deltas: Vec<String> = evs
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text_deltas, vec!["hello world".to_string()]);

        let blocks: Vec<ReasoningBlock> = evs
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ReasoningItem {
                    text,
                    opaque,
                    provider,
                    id,
                    raw_item,
                } => Some(ReasoningBlock {
                    text: text.clone().unwrap_or_default(),
                    opaque: opaque.clone(),
                    provider: Some(provider.clone()),
                    id: id.clone(),
                    raw_item: raw_item.clone(),
                    rejected_for: vec![],
                }),
                _ => None,
            })
            .collect();

        // 应精确捕获 3 项：reasoning + message_meta + vendor_state（去重 output_item.done 与 completed，不抓 function_call）。
        assert_eq!(blocks.len(), 3, "got blocks: {blocks:?}");
        let meta_blocks: Vec<&ReasoningBlock> = blocks
            .iter()
            .filter(|b| {
                b.raw_item
                    .as_ref()
                    .and_then(|v| v.get("kind"))
                    .and_then(Value::as_str)
                    == Some("message_meta")
            })
            .collect();
        assert_eq!(meta_blocks.len(), 1);
        let meta_raw = meta_blocks[0].raw_item.as_ref().unwrap();
        assert_eq!(meta_raw["protocol"], json!("responses"));
        let meta_fields = meta_raw["fields"].as_object().unwrap();
        assert_eq!(meta_fields.get("id"), Some(&json!("msg_1")));
        assert_eq!(meta_fields.get("phase"), Some(&json!("commentary")));
        assert_eq!(meta_fields.get("vendor_tag"), Some(&json!("v1")));
        assert_eq!(
            meta_fields.get("encrypted_content"),
            Some(&json!("enc_msg"))
        );
        assert!(!meta_fields.contains_key("type"));
        assert!(!meta_fields.contains_key("role"));
        assert!(!meta_fields.contains_key("status"));
        assert!(!meta_fields.contains_key("content"));
        assert!(
            !meta_raw.to_string().contains("hello world"),
            "message_meta must never duplicate message body text"
        );

        let mut assistant = Message::assistant(
            "hello world",
            vec![ToolCall {
                id: "call_1".into(),
                name: "read".into(),
                arguments: "{}".into(),
            }],
        );
        assistant.reasoning = Some("think".into());
        assistant.reasoning_blocks = blocks;

        // 同源 + echo_reasoning=true：reasoning 与 vendor_state 独立回放，但 message 只发唯一 1 条并合并元数据。
        let same_input =
            format_input_for_responses(std::slice::from_ref(&assistant), false, true, &scope);
        let msg_items: Vec<&Value> = same_input
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(
            msg_items.len(),
            1,
            "assistant body must only appear once: {same_input:?}"
        );
        assert_eq!(msg_items[0]["role"], json!("assistant"));
        assert_eq!(msg_items[0]["status"], json!("completed"));
        assert_eq!(
            msg_items[0]["content"],
            json!([{ "type": "output_text", "text": "hello world" }])
        );
        assert_eq!(msg_items[0]["id"], json!("msg_1"));
        assert_eq!(msg_items[0]["phase"], json!("commentary"));
        assert_eq!(msg_items[0]["vendor_tag"], json!("v1"));
        assert_eq!(msg_items[0]["encrypted_content"], json!("enc_msg"));
        assert_eq!(
            same_input
                .iter()
                .filter(|v| v.get("type") == Some(&json!("reasoning")))
                .count(),
            1
        );
        assert_eq!(
            same_input
                .iter()
                .filter(|v| v.get("type") == Some(&json!("vendor_state")))
                .count(),
            1
        );
        assert_eq!(
            same_input
                .iter()
                .filter(|v| v.get("type") == Some(&json!("function_call")))
                .count(),
            1
        );

        // echo_reasoning=false：剥离 reasoning/vendor_state 与 message 上的 encrypted_content，但保留 id/phase/vendor_tag。
        let no_echo_input =
            format_input_for_responses(std::slice::from_ref(&assistant), false, false, &scope);
        let no_echo_msgs: Vec<&Value> = no_echo_input
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(no_echo_msgs.len(), 1);
        assert_eq!(no_echo_msgs[0]["id"], json!("msg_1"));
        assert_eq!(no_echo_msgs[0]["phase"], json!("commentary"));
        assert_eq!(no_echo_msgs[0]["vendor_tag"], json!("v1"));
        assert!(no_echo_msgs[0].get("encrypted_content").is_none());
        assert_eq!(
            no_echo_input
                .iter()
                .filter(|v| v.get("type") == Some(&json!("reasoning")))
                .count(),
            0
        );

        // 跨 scope：保留 1 条纯净 message，不泄露原 scope 的 id/phase/vendor_tag/encrypted_content。
        let cross_input =
            format_input_for_responses(&[assistant], false, true, "responses:other::gpt-5");
        let cross_msgs: Vec<&Value> = cross_input
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(cross_msgs.len(), 1);
        assert!(cross_msgs[0].get("id").is_none());
        assert!(cross_msgs[0].get("phase").is_none());
        assert!(cross_msgs[0].get("vendor_tag").is_none());
        assert!(cross_msgs[0].get("encrypted_content").is_none());
    }

    #[test]
    fn legacy_polluted_message_raw_item_replays_single_message_and_preserves_metadata() {
        let mut cfg_a = ResponsesConfig::new(
            "k",
            "https://api.magpie.local/v1",
            "deepseek-v4.1-flash-1017",
        );
        cfg_a.provider_identity = Some("magpie".into());
        let scope_a = responses_provider_scope(&cfg_a);

        let mut cfg_b = ResponsesConfig::new("k", "https://api.magpie.local/v1", "meta-muse");
        cfg_b.provider_identity = Some("magpie".into());
        let scope_b = responses_provider_scope(&cfg_b);

        let mut assistant = Message::assistant("current body", vec![]);
        assistant.reasoning = Some("flat thought".into());
        assistant.reasoning_blocks = vec![
            ReasoningBlock {
                text: String::new(),
                opaque: None,
                provider: Some(scope_a.clone()),
                id: Some("msg_legacy".into()),
                raw_item: Some(json!({
                    "type": "message",
                    "id": "msg_legacy",
                    "role": "assistant",
                    "status": "completed",
                    "phase": "commentary",
                    "vendor_flag": true,
                    "content": [{ "type": "output_text", "text": "stale duplicate text" }],
                })),
                rejected_for: vec![],
            },
            ReasoningBlock {
                text: String::new(),
                opaque: None,
                provider: Some(scope_a.clone()),
                id: Some("fc_legacy".into()),
                raw_item: Some(json!({
                    "type": "function_call",
                    "call_id": "call_legacy",
                    "name": "read",
                    "arguments": "{}",
                })),
                rejected_for: vec![],
            },
        ];

        // 1. 同 scope 回放旧快照：不发出第二条 message，不放出 stale 正文，仍回放 flat reasoning 并合并元数据。
        let same_out =
            format_input_for_responses(std::slice::from_ref(&assistant), false, true, &scope_a);
        let msg_items: Vec<&Value> = same_out
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(
            msg_items.len(),
            1,
            "legacy polluted snapshot must emit only 1 message: {same_out:?}"
        );
        assert_eq!(
            msg_items[0]["content"],
            json!([{ "type": "output_text", "text": "current body" }])
        );
        assert_eq!(msg_items[0]["id"], json!("msg_legacy"));
        assert_eq!(msg_items[0]["phase"], json!("commentary"));
        assert_eq!(msg_items[0]["vendor_flag"], json!(true));
        assert_eq!(
            same_out
                .iter()
                .filter(|v| v.get("type") == Some(&json!("reasoning")))
                .count(),
            1,
            "flat m.reasoning fallback must still work when only message_meta/legacy blocks exist"
        );
        assert_eq!(
            same_out
                .iter()
                .filter(|v| v.get("type") == Some(&json!("function_call")))
                .count(),
            0
        );

        // 2. 同 Host 跨模型（未降级）：可继承 id/phase，仍只有 1 条 message。
        let same_host_out = format_input_for_responses_full(
            std::slice::from_ref(&assistant),
            false,
            true,
            &scope_b,
            Some("https://api.magpie.local/v1"),
            false,
            true,
        );
        let same_host_msgs: Vec<&Value> = same_host_out
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(same_host_msgs.len(), 1);
        assert_eq!(same_host_msgs[0]["id"], json!("msg_legacy"));
        assert_eq!(same_host_msgs[0]["phase"], json!("commentary"));

        // 3. 同 Host 跨模型触发降级（allow_same_host_raw = false）：只发纯净 1 条 message，剥离 phase/id。
        let downgraded_out = format_input_for_responses_full(
            &[assistant],
            false,
            true,
            &scope_b,
            Some("https://api.magpie.local/v1"),
            false,
            false,
        );
        let downgraded_msgs: Vec<&Value> = downgraded_out
            .iter()
            .filter(|v| v.get("type") == Some(&json!("message")))
            .collect();
        assert_eq!(downgraded_msgs.len(), 1);
        assert!(downgraded_msgs[0].get("id").is_none());
        assert!(downgraded_msgs[0].get("phase").is_none());
    }

    #[test]
    fn tool_choice_none_requires_non_empty_tools() {
        let cfg = ResponsesConfig::new("k", "https://api.openai.com/v1", "gpt-5");
        let opts = ChatOptions {
            tool_choice: ToolChoice::None,
            ..Default::default()
        };
        let empty_body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert!(empty_body.get("tool_choice").is_none());

        let tools = vec![ToolDef {
            name: "read".into(),
            description: "r".into(),
            parameters: json!({"type": "object"}),
        }];
        let body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &tools,
            &opts,
            &cfg,
            ReasoningPolicy::Include,
            "sess-1",
        );
        assert_eq!(body["tool_choice"], json!("none"));
    }
}
