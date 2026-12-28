//! OpenAI-compatible `LlmProvider` adapter (GLM / DeepSeek / any OpenAI-shaped
//! chat/completions endpoint).
//!
//! Design notes (grounded in the kernel contract):
//!   - The kernel `StreamEvent` has NO partial-tool-call variant, so this adapter
//!     BUFFERS `tool_calls[]` deltas per `index` and emits one whole
//!     [`StreamEvent::ToolCall`] at `finish_reason == "tool_calls"`.
//!   - Usage is LAST-WINS in the kernel: the adapter buffers the final `usage` chunk
//!     and emits exactly one [`StreamEvent::Usage`] near `Done`.
//!   - There is NO explicit cache field on this path (OpenAI-compatible caching is
//!     automatic), so prefix BYTE-STABILITY is the only cache lever — the request
//!     body is built from ordered `serde_json` literals (BTreeMap-backed `Map`, no
//!     `preserve_order`), with no timestamps/uuids, so the same `(messages, tools)`
//!     always serialize identically.
//!   - `reasoning_content` round-trip is policy-driven ([`ReasoningPolicy`]); the
//!     kernel stores reasoning, this adapter decides Include/Exclude.

use super::reasoning::ReasoningPolicy;
use super::retry::{self, RetryPolicy};
use super::sign::{RequestSigner, RequestSigningError};
use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::StreamExt;
use jeikcode_kernel::message::{Message, Role};
use jeikcode_kernel::provider::{ChatOptions, LlmProvider, ReasoningEffort, ToolChoice};
use jeikcode_kernel::stream::{ProviderError, StreamEvent, TokenUsage};
use jeikcode_kernel::tool::{ToolCall, ToolDef};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Config + provider
// ---------------------------------------------------------------------------

/// Construction-time config for an OpenAI-compatible provider. The kernel never sees
/// any of this — it enters the adapter here, off the `LlmProvider` contract.
#[derive(Clone)]
pub struct OpenAiCompatConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub context_window: u32,
    /// Fallback output cap when `ChatOptions::max_tokens` is `None`.
    pub max_tokens: Option<u32>,
    /// Explicit reasoning model flag; `Some(true)` ⇒ `ReasoningPolicy::Include`, `Some(false)` ⇒ `ReasoningPolicy::Exclude`.
    pub reasoning_model: Option<bool>,
    /// Explicit reasoning round-trip policy; `None` ⇒ derived from the model name.
    pub reasoning_policy: Option<ReasoningPolicy>,
    /// Kimi-family thinking control: `thinking.type` in the request body
    /// (`"enabled"`/`"disabled"`). `None` ⇒ omit the whole `thinking` object (safer for
    /// non-Kimi gateways that 400 on an unknown top-level `thinking`). Mirrors v1.
    pub thinking_type: Option<String>,
    /// Kimi K2.6 preserved thinking: `thinking.keep` in the request body.
    pub thinking_keep: Option<String>,
    /// Thinking budget tokens (e.g. 16384 for Claude/Gemini-backed OpenAI-compatible gateways).
    /// Serialized into `thinking.budget_tokens`.
    pub thinking_budget: Option<u32>,
    /// Per-chunk stream-idle watchdog: no bytes for this long ⇒ terminal error.
    pub idle_timeout: Duration,
    pub connect_timeout: Duration,
    /// Per-ATTEMPT first-byte (TTFB) watchdog for the OPEN call. A gateway that
    /// accepts the connection but never responds would otherwise hang FOREVER —
    /// no overall request timeout is set here (deliberately: a streaming response
    /// must not be capped). Applied to EACH attempt, not to the retry loop as a
    /// whole, so a slow-but-alive gateway still gets the full budget. `send()`
    /// resolves once the response HEAD arrives, so this never truncates a slow body.
    /// A timeout is classified retryable.
    pub open_timeout: Duration,
    /// Retry policy for the OPEN call only (mid-stream errors are never retried).
    pub retry: RetryPolicy,
    /// Optional per-request auth seam. `None` (default) ⇒ plain
    /// `bearer_auth(api_key)`. See [`RequestSigner`].
    pub request_signer: Option<std::sync::Arc<dyn RequestSigner>>,
    /// User-Agent sent on every request. `None` ⇒ the generic [`super::DEFAULT_USER_AGENT`]
    /// fallback; the host adapter sets this to `jeikcode/<version>` so a forwarding
    /// gateway can attribute traffic by product version (analytics + per-version cache-hit
    /// slicing). This crate is versioned independently of the product, so the real version
    /// MUST be injected here rather than read from a local `CARGO_PKG_VERSION`.
    pub user_agent: Option<String>,
    /// Disable TLS certificate verification (self-signed / internal gateways).
    /// Mirrors core's `ProviderConfig::skip_tls_verify`. Default false.
    pub skip_tls_verify: bool,
    /// Whether the target model can accept image (`image_url`) content. When
    /// FALSE, a user message carrying images is DEGRADED to a plain-text string
    /// (caption kept, image bytes dropped) instead of a multimodal `content`
    /// array — re-sending a historical image to a text-only model 400s the whole
    /// request (`glm-5.2 is not a multimodal model`) on every resumed turn.
    /// `new()` DEFAULTS this from the model name (`model_suggests_vision`), so
    /// every construction site — including ACP/review/clix and coding assembly —
    /// is correct without extra wiring.
    pub supports_vision: bool,
    /// Whether to coalesce consecutive system messages into a single system message.
    /// Default `false` (native multi-system messages supported by modern OpenAI API,
    /// enabling prefix prompt caching per block). Set to `true` for older legacy gateways
    /// that only accept a single system message.
    pub coalesce_system: bool,
    /// Whether the Chat Completions endpoint accepts the `strict` tool field.
    /// `None` ⇒ auto-detect (OpenCode parity): known-incompatible dialects omit
    /// it, everything else gets an explicit `strict: false` so a gateway cannot
    /// silently auto-strictify optional tool properties. `Some(false)` omits the
    /// field for gateways that reject unknown keys.
    pub supports_strict_mode: Option<bool>,
    /// 稳定的配置/端点身份标识，用于构造 `chat:<identity>::<model>` 作用域。
    pub provider_identity: Option<String>,
    /// 是否在流式请求中发送 `stream_options.include_usage = true`（默认 true，遇 400 可自适应关闭）。
    pub stream_usage: bool,
    /// 显式指定输出上限字段：`"max_tokens"` | `"max_completion_tokens"`（`None` 时自动检测 + 400 切换）。
    pub max_tokens_field: Option<String>,
    /// 工具参数 Schema 投影方言覆盖。
    pub tool_schema_sanitizer: Option<String>,
    /// 通用自定义 Header。
    pub extra_headers: Option<BTreeMap<String, String>>,
    /// 通用自定义请求体顶层合并字段。
    pub extra_body: Option<Value>,
    /// 出站 HTTP 策略（探活场景用于强制 DNS pinning 与禁用自动重定向）。
    pub http_policy: crate::http_pool::ProviderHttpPolicy,
    /// 为 true 时原样使用 `base_url` 作为完整请求 URL，不再自动补全 `/chat/completions`。
    pub full_url: bool,
    /// 可选请求级提示词缓存 TTL（`"24h"` 写入 `prompt_cache_retention`，其余值写入 `prompt_cache_options.ttl`）。
    pub prompt_cache_ttl: Option<String>,
}

/// Canonical native-stack heuristic for whether a model name looks vision-capable.
/// It gates provider image encoding and the `read_file` vision path; daemon live
/// preprocessing also uses it. A drift would silently drop or wrongly forward images.
pub fn model_suggests_vision(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("vision")
        || n.contains("-vl")
        || n.contains("vl-")
        || n.contains("ocr")
        || n.contains("-4v")
        || n.contains("-4.1v")
        || n.starts_with("gpt-4o")
        || n.starts_with("claude-3")
        || n.starts_with("claude-4")
        || n.starts_with("claude-5")
        || n.starts_with("claude-6")
        || n.starts_with("claude-7")
        || n.starts_with("claude-sonnet")
        || n.starts_with("claude-opus")
        || n.starts_with("claude-haiku")
        || n.starts_with("gemini")
        || n.starts_with("pixtral")
        || n.contains("llava")
        || n.contains("qvq")
}

impl OpenAiCompatConfig {
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let model = model.into();
        // Smart default so EVERY construction site (incl. the core-decoupled acp /
        // review / clix drivers that can't compute it) degrades images for a
        // text-only model instead of 400ing a resumed conversation.
        let supports_vision = model_suggests_vision(&model);
        Self {
            api_key: api_key.into(),
            base_url: base_url.into(),
            model,
            context_window: 128_000,
            max_tokens: None,
            reasoning_model: None,
            reasoning_policy: None,
            thinking_type: None,
            thinking_keep: None,
            thinking_budget: None,
            idle_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().idle_watchdog(),
            open_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().open,
            connect_timeout: jeikcode_kernel::timeouts::TimeoutPolicy::production().connect,
            retry: RetryPolicy::default(),
            request_signer: None,
            user_agent: None,
            skip_tls_verify: false,
            supports_vision,
            coalesce_system: false,
            supports_strict_mode: None,
            provider_identity: None,
            stream_usage: true,
            max_tokens_field: None,
            tool_schema_sanitizer: None,
            extra_headers: None,
            extra_body: None,
            http_policy: Default::default(),
            full_url: false,
            prompt_cache_ttl: None,
        }
    }
}

/// 会话级 `max_tokens` 字段自适应覆盖：0=按配置/模型默认，1=强制 `max_tokens`，2=强制 `max_completion_tokens`。
const MAX_TOKENS_OVERRIDE_AUTO: u8 = 0;
const MAX_TOKENS_OVERRIDE_MAX_TOKENS: u8 = 1;
const MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS: u8 = 2;

pub struct OpenAiCompatProvider {
    cfg: OpenAiCompatConfig,
    policy: ReasoningPolicy,
    client: std::sync::Arc<SwappableClient>,
    url: String,
    session_id: std::sync::OnceLock<String>,
    effort_unsupported: AtomicBool,
    /// 会话级自适应位：当网关拒收 `max_tokens` 或 `max_completion_tokens` 时自动切换。
    max_tokens_field_override: AtomicU8,
    /// 会话级自适应位：当网关拒收 `stream_options` 时自动剥离。
    stream_usage_unsupported: AtomicBool,
    /// 会话级自适应位：当网关拒收工具上的 `strict` 字段时自动剥离。
    strict_unsupported: AtomicBool,
    /// 同协议同 Host 跨模型：若优先转译盲捕报文被 400/422 拒收，降级为仅转译通用字段。
    same_host_raw_downgraded: AtomicBool,
    /// 会话级历史推理排除（用于模糊 400 报错，不污染全局 `provider-capabilities.json`）。
    session_history_exclude: AtomicBool,
    /// 会话级自适应位：当网关拒收 `prompt_cache_retention` / `prompt_cache_options` 时自动省略。
    prompt_cache_ttl_unsupported: AtomicBool,
}

fn chat_provider_scope(cfg: &OpenAiCompatConfig) -> String {
    super::build_provider_scope(
        "chat",
        cfg.provider_identity.as_deref(),
        &cfg.base_url,
        &cfg.model,
    )
}

impl OpenAiCompatProvider {
    pub fn new(cfg: OpenAiCompatConfig) -> Result<Self, ProviderError> {
        let policy = cfg.reasoning_policy.unwrap_or_else(|| {
            if cfg.reasoning_model == Some(false) {
                ReasoningPolicy::Exclude
            } else {
                ReasoningPolicy::derive(&cfg.model, &cfg.base_url)
            }
        });
        let connect_timeout = cfg.connect_timeout;
        let skip_tls_verify = cfg.skip_tls_verify;
        let user_agent = cfg.user_agent.clone();
        let url = if cfg.full_url {
            cfg.base_url.trim().to_string()
        } else {
            super::append_endpoint_path_idempotent(&cfg.base_url, "/chat/completions")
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
            effort_unsupported: AtomicBool::new(false),
            max_tokens_field_override: AtomicU8::new(MAX_TOKENS_OVERRIDE_AUTO),
            stream_usage_unsupported: AtomicBool::new(false),
            strict_unsupported: AtomicBool::new(false),
            same_host_raw_downgraded: AtomicBool::new(false),
            session_history_exclude: AtomicBool::new(false),
            prompt_cache_ttl_unsupported: AtomicBool::new(false),
        })
    }

    fn scope(&self) -> String {
        chat_provider_scope(&self.cfg)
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

/// Build a fresh uncached streaming HTTP client via the shared `#514` builder.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_http_client(
    connect_timeout: std::time::Duration,
    skip_tls_verify: bool,
    user_agent: Option<String>,
    force_tls12: bool,
) -> Result<reqwest::Client, ProviderError> {
    let spec = crate::http_pool::HttpClientSpec::provider(
        connect_timeout,
        skip_tls_verify,
        user_agent,
        force_tls12,
    );
    crate::http_pool::build_http_client_uncached(&spec).map_err(|message| ProviderError {
        retryable: false,
        message,
        ..Default::default()
    })
}

pub(crate) fn shared_provider_http_client(
    connect_timeout: std::time::Duration,
    skip_tls_verify: bool,
    user_agent: Option<String>,
    force_tls12: bool,
    force_rebuild: bool,
) -> Result<reqwest::Client, ProviderError> {
    shared_provider_http_client_with_policy(
        connect_timeout,
        skip_tls_verify,
        user_agent,
        force_tls12,
        force_rebuild,
        &crate::http_pool::ProviderHttpPolicy::default(),
    )
}

pub(crate) fn shared_provider_http_client_with_policy(
    connect_timeout: std::time::Duration,
    skip_tls_verify: bool,
    user_agent: Option<String>,
    force_tls12: bool,
    force_rebuild: bool,
    policy: &crate::http_pool::ProviderHttpPolicy,
) -> Result<reqwest::Client, ProviderError> {
    let spec = crate::http_pool::HttpClientSpec::provider_with_policy(
        connect_timeout,
        skip_tls_verify,
        user_agent,
        force_tls12,
        policy,
    );
    let res = if force_rebuild {
        crate::http_pool::rebuild_shared_http_client(&spec)
    } else {
        crate::http_pool::shared_http_client(&spec)
    };
    res.map_err(|message| ProviderError {
        retryable: false,
        message,
        ..Default::default()
    })
}

/// An HTTP client held behind a rebuild seam. `get()` hands out the current client
/// (cheap: `reqwest::Client` is `Arc` inside); `rebuild()` constructs a fresh client
/// — hence a brand-new, EMPTY connection pool — and atomically swaps it in. This is
/// the automatic form of the manual `/provider` remedy for the "poisoned pool" failure:
/// once a keep-alive connection is silently half-closed, only a fresh pool recovers,
/// because every reuse of the old pool re-hands-out the dead socket.
pub(crate) struct SwappableClient {
    current: std::sync::RwLock<reqwest::Client>,
    #[allow(clippy::type_complexity)]
    build: Box<dyn Fn(bool, bool) -> Result<reqwest::Client, ProviderError> + Send + Sync>,
}

impl SwappableClient {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(
        force_tls12: bool,
        build: impl Fn(bool) -> Result<reqwest::Client, ProviderError> + Send + Sync + 'static,
    ) -> Result<Self, ProviderError> {
        let wrapped = move |tls12: bool, _force_rebuild: bool| build(tls12);
        let initial = wrapped(force_tls12, false)?;
        Ok(Self {
            current: std::sync::RwLock::new(initial),
            build: Box::new(wrapped),
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new_shared(
        connect_timeout: std::time::Duration,
        skip_tls_verify: bool,
        user_agent: Option<String>,
        initial_tls12: bool,
    ) -> Result<Self, ProviderError> {
        Self::new_shared_with_policy(
            connect_timeout,
            skip_tls_verify,
            user_agent,
            initial_tls12,
            crate::http_pool::ProviderHttpPolicy::default(),
        )
    }

    pub(crate) fn new_shared_with_policy(
        connect_timeout: std::time::Duration,
        skip_tls_verify: bool,
        user_agent: Option<String>,
        initial_tls12: bool,
        policy: crate::http_pool::ProviderHttpPolicy,
    ) -> Result<Self, ProviderError> {
        let initial = shared_provider_http_client_with_policy(
            connect_timeout,
            skip_tls_verify,
            user_agent.clone(),
            initial_tls12,
            false,
            &policy,
        )?;
        Ok(Self {
            current: std::sync::RwLock::new(initial),
            build: Box::new(move |tls12: bool, force_rebuild: bool| {
                shared_provider_http_client_with_policy(
                    connect_timeout,
                    skip_tls_verify,
                    user_agent.clone(),
                    tls12,
                    force_rebuild,
                    &policy,
                )
            }),
        })
    }

    /// The current client (clone is an `Arc` bump — the pool is shared). Poison-tolerant:
    /// the guarded `reqwest::Client` is ALWAYS a valid client, so a lock poisoned by an
    /// unrelated panic must not turn every subsequent request into a hard panic — that would
    /// re-create the exact "wedged until restart" failure this seam exists to prevent.
    pub(crate) fn get(&self) -> reqwest::Client {
        self.current
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Rebuild with a fresh (empty) pool and swap it in (shared pool uses cooldown singleflight).
    /// On failure the old client remains valid, and the caller receives the build error explicitly.
    pub(crate) fn rebuild(&self, force_tls12: bool) -> Result<reqwest::Client, ProviderError> {
        let fresh = (self.build)(force_tls12, true)?;
        *self.current.write().unwrap_or_else(|p| p.into_inner()) = fresh.clone();
        Ok(fresh)
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    fn context_window(&self) -> u32 {
        self.cfg.context_window
    }

    fn excludes_reasoning_history(&self) -> bool {
        self.effective_history_policy(&self.scope()) == ReasoningPolicy::Exclude
    }

    fn requires_assistant_reasoning_field(&self) -> bool {
        super::load_require_assistant_field_override(&self.scope())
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
                if profile.chat_effort_unsupported {
                    self.effort_unsupported.store(true, Ordering::Relaxed);
                }
                if profile.chat_max_tokens_field_override != MAX_TOKENS_OVERRIDE_AUTO {
                    self.max_tokens_field_override
                        .store(profile.chat_max_tokens_field_override, Ordering::Relaxed);
                }
                if profile.chat_stream_usage_unsupported {
                    self.stream_usage_unsupported.store(true, Ordering::Relaxed);
                }
                if profile.chat_strict_unsupported {
                    self.strict_unsupported.store(true, Ordering::Relaxed);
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
        let effort_known_unsupported = self.effort_unsupported.load(Ordering::Relaxed);
        let stripped_opts;
        let options = if effort_known_unsupported && options.reasoning_effort.is_some() {
            let mut o = options.clone();
            o.reasoning_effort = None;
            stripped_opts = o;
            &stripped_opts
        } else {
            options
        };

        let policy = self.cfg.retry.clone();
        let client = self.client.clone();
        let url = self.url.clone();
        let signer = self.cfg.request_signer.clone();
        let api_key = self.cfg.api_key.clone();
        let session_id = self.session_id.get().cloned().unwrap_or_default();
        let idle = self.cfg.idle_timeout;
        let open_timeout = self.cfg.open_timeout;
        let rate_limit_retry_owner = options.rate_limit_retry_owner;
        let extra_headers = self.cfg.extra_headers.clone();
        let scope = self.scope();
        let mut history_policy = self.effective_history_policy(&scope);
        let mut require_assistant_field = super::load_require_assistant_field_override(&scope);

        // 会话级可自适应参数降级循环（max_tokens <-> max_completion_tokens / stream_options / strict / 同 Host 盲捕降级），
        // 最多调整 3 次，绝不触碰思考块隔离标记。
        let has_same_host_raw = history_policy == ReasoningPolicy::Include
            && super::has_same_host_raw_reasoning(messages, &scope, Some(&self.cfg.base_url));
        let mut allow_same_host_raw = !self.same_host_raw_downgraded.load(Ordering::Relaxed)
            && !super::load_replay_policy_override(&scope)
                .as_deref()
                .is_some_and(super::reasoning_compat::policy_requires_foreign_strip);
        let has_foreign_or_cross_model =
            super::has_foreign_or_cross_model_reasoning(messages, &scope, None);
        let global_strict_unsupported = super::load_strict_unsupported_override(&scope);
        let mut send_prompt_cache_ttl = self
            .cfg
            .prompt_cache_ttl
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .is_some()
            && !self.prompt_cache_ttl_unsupported.load(Ordering::Relaxed);
        let mut adaptive_tries = 0u8;
        let mut effort_wire_retried = false;
        let mut history_reasoning_retried = false;
        let mut assistant_field_retried = false;
        let mut pending_history_reject_action: Option<
            super::reasoning_compat::HistoryRejectAction,
        > = None;
        let mut learned_require_assistant_field = false;
        let mut off_wire_override = super::load_off_wire_override(&scope);
        let resp = loop {
            let overrides = AdaptiveWireOverrides {
                max_tokens_field_override: self.max_tokens_field_override.load(Ordering::Relaxed),
                stream_usage_unsupported: self.stream_usage_unsupported.load(Ordering::Relaxed),
                strict_unsupported: self.strict_unsupported.load(Ordering::Relaxed)
                    || global_strict_unsupported,
                downgrade_same_host_raw: !allow_same_host_raw,
                reasoning_effort_off: off_wire_override.clone(),
                require_assistant_field,
                send_prompt_cache_ttl,
            };
            let body = build_request_body_with_overrides(
                &self.cfg.model,
                messages,
                tools,
                options,
                &self.cfg,
                history_policy,
                overrides.clone(),
            );
            super::wire_dump_request(&self.cfg.model, &body);
            let body_bytes = match serde_json::to_vec(&body) {
                Ok(b) => b,
                Err(e) => {
                    return Err(ProviderError {
                        retryable: false,
                        message: format!("request body serialization failed: {e}"),
                        ..Default::default()
                    })
                }
            };
            super::record_wire_prefix_probe(&scope, &session_id, &body_bytes);

            match open_stream(
                &client,
                &url,
                &body_bytes,
                &signer,
                &api_key,
                &session_id,
                extra_headers.as_ref(),
                &policy,
                rate_limit_retry_owner,
                open_timeout,
            )
            .await
            {
                Ok(r) => {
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
                    if learned_require_assistant_field {
                        super::store_require_assistant_field_override(&scope);
                    }
                    break r;
                }
                Err(e)
                    if !history_reasoning_retried
                        && history_policy == ReasoningPolicy::Include
                        && super::messages_have_reasoning_payload(messages)
                        && matches!(
                            super::reasoning_compat::classify_history_rejection(
                                &e,
                                has_foreign_or_cross_model,
                            ),
                            Some(
                                super::reasoning_compat::HistoryRejectAction::SessionExcludeOnly
                                    | super::reasoning_compat::HistoryRejectAction::PromoteGlobalExclude
                            )
                        ) =>
                {
                    let action = super::reasoning_compat::classify_history_rejection(
                        &e,
                        has_foreign_or_cross_model,
                    );
                    history_policy = ReasoningPolicy::Exclude;
                    history_reasoning_retried = true;
                    pending_history_reject_action = action;
                    tracing::info!(
                        scope = %scope,
                        action = ?action,
                        "reasoning compat: provider rejected historical reasoning; retrying with history excluded"
                    );
                    continue;
                }
                Err(e)
                    if !assistant_field_retried
                        && history_policy == ReasoningPolicy::Include
                        && !require_assistant_field
                        && super::reasoning_compat::is_reasoning_field_required_error(&e) =>
                {
                    require_assistant_field = true;
                    assistant_field_retried = true;
                    learned_require_assistant_field = true;
                    tracing::info!(
                        scope = %scope,
                        "reasoning compat: provider requires assistant reasoning field; retrying with placeholder"
                    );
                    continue;
                }
                Err(e)
                    if !effort_wire_retried
                        && e.http_status == Some(400)
                        && super::thinking::is_effort_off(options.reasoning_effort.as_ref()) =>
                {
                    if let Some(recovery) = super::reasoning_compat::recover_off_wire_error(
                        &e,
                        options,
                        "openai_chat",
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
                            "reasoning compat: learned wire value from provider 400; retrying"
                        );
                        continue;
                    }
                    if !effort_known_unsupported && is_reasoning_effort_rejection(&e) {
                        self.effort_unsupported.store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.chat_effort_unsupported = true;
                        });
                        return Err(effort_unsupported_error());
                    }
                    return Err(e);
                }
                Err(e) if !effort_known_unsupported && is_reasoning_effort_rejection(&e) => {
                    self.effort_unsupported.store(true, Ordering::Relaxed);
                    super::update_session_compat(&session_id, &scope, |p| {
                        p.chat_effort_unsupported = true;
                    });
                    return Err(effort_unsupported_error());
                }
                Err(e) if adaptive_tries < 3 => {
                    let mut adjusted = false;
                    // 1. max_tokens <-> max_completion_tokens 自适应互切
                    if body.get("max_tokens").is_some()
                        && overrides.max_tokens_field_override
                            != MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS
                        && is_max_tokens_switch_to_completion_rejection(&e)
                    {
                        self.max_tokens_field_override
                            .store(MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.chat_max_tokens_field_override =
                                MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS;
                        });
                        adjusted = true;
                    } else if body.get("max_completion_tokens").is_some()
                        && overrides.max_tokens_field_override != MAX_TOKENS_OVERRIDE_MAX_TOKENS
                        && is_max_completion_tokens_rejection(&e)
                    {
                        self.max_tokens_field_override
                            .store(MAX_TOKENS_OVERRIDE_MAX_TOKENS, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.chat_max_tokens_field_override = MAX_TOKENS_OVERRIDE_MAX_TOKENS;
                        });
                        adjusted = true;
                    }
                    // 2. stream_options 遭 400 拒绝 -> 会话内禁用
                    if !adjusted
                        && body.get("stream_options").is_some()
                        && !overrides.stream_usage_unsupported
                        && is_stream_options_rejection(&e)
                    {
                        self.stream_usage_unsupported.store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.chat_stream_usage_unsupported = true;
                        });
                        adjusted = true;
                    }
                    // 3. tools[].function.strict 遭 400 拒绝 -> 会话内禁用 + 全局 TTL 记忆
                    if !adjusted
                        && !tools.is_empty()
                        && !overrides.strict_unsupported
                        && supports_strict_mode(&self.cfg)
                        && is_strict_field_rejection(&e)
                    {
                        self.strict_unsupported.store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.chat_strict_unsupported = true;
                        });
                        super::store_strict_unsupported_override(&scope);
                        adjusted = true;
                    }
                    // 3.5 prompt_cache_retention / prompt_cache_options 遭 400 拒绝 -> 会话内禁用
                    if !adjusted
                        && send_prompt_cache_ttl
                        && super::reasoning_compat::is_prompt_cache_ttl_rejected(&e)
                    {
                        self.prompt_cache_ttl_unsupported
                            .store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.prompt_cache_ttl_unsupported = true;
                        });
                        send_prompt_cache_ttl = false;
                        adjusted = true;
                    }
                    // 4. 同协议同 Host 跨模型盲捕报文遭 400/422 拒绝 -> 降级为通用字段转译
                    if !adjusted
                        && allow_same_host_raw
                        && has_same_host_raw
                        && super::should_downgrade_same_host_raw(&e)
                    {
                        allow_same_host_raw = false;
                        self.same_host_raw_downgraded.store(true, Ordering::Relaxed);
                        super::update_session_compat(&session_id, &scope, |p| {
                            p.same_host_raw_downgraded = true;
                        });
                        adjusted = true;
                    }
                    if adjusted {
                        adaptive_tries += 1;
                        continue;
                    }
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        };

        let s = async_stream::stream! {
            let resp = resp;
            {
                let mut dec = SseDecoder::with_scope(scope);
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

/// The uniform "your session expired, re-run `/provider`" terminal error surfaced
/// when auth recovery cannot refresh the rejected credential.
fn authentication_expired_error(code: u16) -> ProviderError {
    ProviderError {
        retryable: false,
        message: "Authentication expired — please update api_key via /provider".to_string(),
        http_status: Some(code),
        code: Some("authentication_expired".to_string()),
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_stream(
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
    let mut auth_recovery_attempted = false;
    loop {
        let http = client.get();
        let mut req = http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body_bytes.to_vec());
        let signed_auth = match signer {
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
                Some(auth)
            }
            None => {
                let trimmed = api_key.trim();
                if !trimmed.is_empty() {
                    req = req.bearer_auth(trimmed);
                }
                None
            }
        };
        req = super::apply_session_affinity(req, session_id);
        req = super::apply_extra_headers(req, extra_headers);
        let was_capped = tls12_probe || jeikcode_config::tls::should_cap_url(url);
        // TTFB watchdog for THIS attempt. `send()` resolves as soon as the response
        // HEAD arrives, so wrapping it never truncates a slow streaming body — it only
        // bounds the wait for a gateway that accepted the connection then went silent.
        let sent = match retry::send_with_ttfb(req, open_timeout).await {
            retry::OpenSend::Timeout => {
                if attempt < policy.max_attempts {
                    let wait = retry::compute_backoff(attempt, policy);
                    super::record_provider_open_retry(
                        Some(session_id),
                        "openai_compat",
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
        match sent {
            Ok(resp) => {
                if tls12_probe {
                    jeikcode_config::tls::latch_managed_tls12();
                    tls12_probe = false;
                }
                let code = resp.status().as_u16();
                if !resp.status().is_success() {
                    if code == reqwest::StatusCode::UNAUTHORIZED.as_u16() {
                        if let (Some(signer), Some(rejected)) = (signer, signed_auth.as_ref()) {
                            if !auth_recovery_attempted {
                                auth_recovery_attempted = true;
                                match signer.recover_unauthorized(rejected).await {
                                    Ok(true) => {
                                        let _ = resp.bytes().await;
                                        continue;
                                    }
                                    Ok(false) => {}
                                    Err(RequestSigningError::ReauthenticationRequired(_)) => {
                                        let _ = resp.bytes().await;
                                        return Err(authentication_expired_error(code));
                                    }
                                    Err(RequestSigningError::RecoveryTransient(message)) => {
                                        let _ = resp.bytes().await;
                                        return Err(ProviderError {
                                            retryable: true,
                                            message,
                                            code: Some(
                                                "authentication_refresh_transient".to_string(),
                                            ),
                                            ..Default::default()
                                        });
                                    }
                                    Err(error) => {
                                        let _ = resp.bytes().await;
                                        return Err(ProviderError {
                                            retryable: false,
                                            message: error.to_string(),
                                            code: Some(error.code().to_string()),
                                            ..Default::default()
                                        });
                                    }
                                }
                            } else {
                                let _ = resp.bytes().await;
                                return Err(authentication_expired_error(code));
                            }
                        }
                    }
                    if retry::should_retry_open_status(code, rate_limit_retry_owner)
                        && attempt < policy.max_attempts
                    {
                        let wait = retry::parse_retry_after(resp.headers())
                            .unwrap_or_else(|| retry::compute_backoff(attempt, policy));
                        super::record_provider_open_retry(
                            Some(session_id),
                            "openai_compat",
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
                    // Capture the real `Retry-After` BEFORE `text()` consumes `resp` — the
                    // authoritative rate-limit countdown for the self-heal (vs scraping text).
                    let retry_after_secs =
                        retry::parse_retry_after(resp.headers()).map(|d| d.as_secs());
                    let text = resp.text().await.unwrap_or_default();
                    // Standard multi-shape extraction (detail / error / top-level message)
                    // so a clean human message surfaces for EVERY vendor — not just the
                    // OpenAI `error` object. GLM returns top-level `{"code","message"}`.
                    let detail = extract_error_detail(&text);
                    let envelope = serde_json::from_str::<serde_json::Value>(&text).ok();
                    let provider_code = envelope.as_ref().and_then(provider_error_code);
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

// ---------------------------------------------------------------------------
// Request building (pure, deterministic)
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct AdaptiveWireOverrides {
    max_tokens_field_override: u8,
    stream_usage_unsupported: bool,
    strict_unsupported: bool,
    downgrade_same_host_raw: bool,
    reasoning_effort_off: Option<String>,
    require_assistant_field: bool,
    send_prompt_cache_ttl: bool,
}

fn is_pure_signature_anchor(block: &jeikcode_kernel::message::ReasoningBlock) -> bool {
    block
        .raw_item
        .as_ref()
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|k| matches!(k, "text_signature" | "tool_signature" | "media_signature"))
}

/// 根据目标模型/端点判断是否需要按家族清洗 `tool_call_id`（Mistral 9位 / Claude 正则 / OpenAI ≤40）。
fn chat_tool_id_scrub_mode(
    model: &str,
    base_url: &str,
    messages: &[Message],
) -> Option<super::ToolIdScrubMode> {
    let m = model.to_ascii_lowercase();
    let u = base_url.to_ascii_lowercase();
    if m.contains("mistral")
        || m.contains("devstral")
        || m.contains("codestral")
        || m.contains("pixtral")
        || m.contains("mixtral")
        || u.contains("mistral.ai")
    {
        return Some(super::ToolIdScrubMode::Mistral9);
    }
    if m.contains("claude") || u.contains("anthropic") {
        return Some(super::ToolIdScrubMode::Anthropic);
    }
    if m.contains("gpt-")
        || m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.contains("/o1")
        || m.contains("/o3")
        || m.contains("/o4")
        || u.contains("openai.com")
        || u.contains("openai.azure.com")
    {
        return Some(super::ToolIdScrubMode::OpenAi40);
    }
    let has_long_or_bad_id = messages.iter().any(|msg| {
        msg.tool_calls.iter().any(|tc| {
            tc.id.len() > 40
                || tc
                    .id
                    .bytes()
                    .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        }) || msg.tool_call_id.as_deref().is_some_and(|id| {
            id.len() > 40
                || id
                    .bytes()
                    .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        })
    });
    has_long_or_bad_id.then_some(super::ToolIdScrubMode::OpenAi40)
}

#[cfg(test)]
fn format_messages(
    messages: &[Message],
    policy: ReasoningPolicy,
    supports_vision: bool,
    coalesce_system: bool,
) -> Vec<Value> {
    format_messages_for_scope_with_host(
        messages,
        policy,
        supports_vision,
        coalesce_system,
        "chat:default::test",
        "",
        "",
        true,
        false,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn format_messages_for_scope(
    messages: &[Message],
    policy: ReasoningPolicy,
    supports_vision: bool,
    coalesce_system: bool,
    target_scope: &str,
    model: &str,
    base_url: &str,
) -> Vec<Value> {
    format_messages_for_scope_with_host(
        messages,
        policy,
        supports_vision,
        coalesce_system,
        target_scope,
        model,
        base_url,
        true,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn format_messages_for_scope_with_host(
    messages: &[Message],
    policy: ReasoningPolicy,
    supports_vision: bool,
    coalesce_system: bool,
    target_scope: &str,
    model: &str,
    base_url: &str,
    allow_same_host_raw: bool,
    require_assistant_field: bool,
) -> Vec<Value> {
    let scrub_mode = chat_tool_id_scrub_mode(model, base_url, messages);
    let require_assistant_after_tool = scrub_mode == Some(super::ToolIdScrubMode::Mistral9);
    let id_map = scrub_mode.map(|mode| super::scrub_tool_call_id_map(messages, mode));

    let mut out = Vec::with_capacity(messages.len());
    let mut seen_non_system = false;
    for m in messages {
        match m.role {
            Role::System => {
                if !seen_non_system {
                    if coalesce_system {
                        super::push_system_coalesced(&mut out, &m.text);
                    } else if !m.text.trim().is_empty() {
                        out.push(json!({ "role": "system", "content": m.text }));
                    }
                } else if !m.text.trim().is_empty() {
                    if require_assistant_after_tool
                        && out
                            .last()
                            .and_then(|v| v.get("role"))
                            .and_then(Value::as_str)
                            == Some("tool")
                    {
                        out.push(json!({ "role": "assistant", "content": "Done." }));
                    }
                    // 对话中途出现的非首部 System 原地转 `<system-update>` user，
                    // 防止触发单首部 system 模板 400 且保持时序。
                    out.push(json!({
                        "role": "user",
                        "content": super::wrap_system_update(&m.text),
                    }));
                }
            }
            Role::User => {
                seen_non_system = true;
                if require_assistant_after_tool
                    && out
                        .last()
                        .and_then(|v| v.get("role"))
                        .and_then(Value::as_str)
                        == Some("tool")
                {
                    out.push(json!({ "role": "assistant", "content": "Done." }));
                }
                let user_text = crate::reminder::unwrap_strong_reminders(&m.text);
                if m.images.is_empty() || !supports_vision {
                    out.push(json!({ "role": "user", "content": user_text }));
                } else {
                    let mut parts: Vec<Value> = Vec::with_capacity(m.images.len() + 1);
                    if !user_text.is_empty() {
                        parts.push(json!({ "type": "text", "text": user_text }));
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
                            "type": "image_url",
                            "image_url": { "url": format!("data:{media_type};base64,{}", img.data) },
                        }));
                    }
                    if parts.is_empty() {
                        out.push(json!({ "role": "user", "content": m.text }));
                    } else {
                        out.push(json!({ "role": "user", "content": parts }));
                    }
                }
            }
            Role::Assistant => {
                if m.text.is_empty() && m.tool_calls.is_empty() {
                    continue;
                }
                seen_non_system = true;
                let mut obj = Map::new();
                obj.insert("role".into(), json!("assistant"));
                if m.text.is_empty() {
                    obj.insert("content".into(), Value::Null);
                } else {
                    obj.insert("content".into(), json!(m.text));
                }

                // 同源或同协议同 Host Chat 扩展推理元数据（原字段名 / reasoning_details / tool extra_content / extra_fields）。
                let same_chat_raw = (policy == ReasoningPolicy::Include)
                    .then(|| {
                        m.reasoning_blocks.iter().find(|b| {
                            let same_or_host = b.provider.as_deref() == Some(target_scope)
                                || (allow_same_host_raw
                                    && super::is_same_host_same_protocol(
                                        b.provider.as_deref(),
                                        target_scope,
                                        Some(base_url),
                                    ));
                            same_or_host
                                && b.raw_item
                                    .as_ref()
                                    .and_then(|v| v.get("protocol"))
                                    .and_then(Value::as_str)
                                    == Some("chat")
                        })
                    })
                    .flatten();

                let mut tool_extras_by_id: HashMap<String, Value> = HashMap::new();
                let mut tool_extras_by_idx: HashMap<usize, Value> = HashMap::new();
                if let Some(block) = same_chat_raw {
                    if let Some(arr) = block
                        .raw_item
                        .as_ref()
                        .and_then(|v| v.get("tool_extra_contents"))
                        .and_then(Value::as_array)
                    {
                        for entry in arr {
                            let Some(ec) = entry.get("extra_content") else {
                                continue;
                            };
                            if let Some(cid) = entry
                                .get("tool_call_id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                            {
                                tool_extras_by_id.insert(cid.to_string(), ec.clone());
                            }
                            if let Some(idx) = entry.get("index").and_then(Value::as_u64) {
                                tool_extras_by_idx.insert(idx as usize, ec.clone());
                            }
                        }
                    }
                }

                if !m.tool_calls.is_empty() {
                    let tcs: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .enumerate()
                        .map(|(idx, tc)| {
                            let args = if serde_json::from_str::<Value>(&tc.arguments).is_ok() {
                                if tc.arguments.contains("_truncated") {
                                    crate::argument_repair::repair_tool_args(
                                        &tc.name,
                                        &tc.arguments,
                                    )
                                } else {
                                    tc.arguments.clone()
                                }
                            } else {
                                super::repair_tool_arguments_for_wire(&tc.name, &tc.arguments)
                            };
                            let wire_id = id_map
                                .as_ref()
                                .and_then(|map| map.get(&tc.id))
                                .map(String::as_str)
                                .unwrap_or(&tc.id);
                            let mut tc_obj = Map::new();
                            tc_obj.insert("id".into(), json!(wire_id));
                            tc_obj.insert("type".into(), json!("function"));
                            tc_obj.insert(
                                "function".into(),
                                json!({ "name": tc.name, "arguments": args }),
                            );
                            if let Some(ec) = tool_extras_by_id
                                .get(&tc.id)
                                .or_else(|| tool_extras_by_idx.get(&idx))
                            {
                                tc_obj.insert("extra_content".into(), ec.clone());
                            }
                            Value::Object(tc_obj)
                        })
                        .collect();
                    obj.insert("tool_calls".into(), json!(tcs));
                }

                if policy == ReasoningPolicy::Include {
                    if let Some(block) = same_chat_raw {
                        let raw = block.raw_item.as_ref().unwrap();
                        let field_name = raw
                            .get("field")
                            .and_then(Value::as_str)
                            .filter(|f| {
                                matches!(*f, "reasoning_content" | "reasoning" | "reasoning_text")
                            })
                            .unwrap_or("reasoning_content");
                        let text = (!block.text.is_empty())
                            .then_some(block.text.as_str())
                            .or_else(|| m.reasoning.as_deref().filter(|s| !s.is_empty()));
                        if let Some(details) =
                            raw.get("reasoning_details").and_then(Value::as_array)
                        {
                            if !details.is_empty() {
                                // Kimi / OpenRouter 规范：回传 reasoning_details 时剥离流式 `index`，
                                // 并在存在可读推理文本时伴随写入 `reasoning_content`。
                                let cleaned: Vec<Value> = details
                                    .iter()
                                    .map(|item| {
                                        if let Some(map) = item.as_object() {
                                            let mut c = map.clone();
                                            c.remove("index");
                                            Value::Object(c)
                                        } else {
                                            item.clone()
                                        }
                                    })
                                    .collect();
                                obj.insert("reasoning_details".into(), Value::Array(cleaned));
                                if let Some(t) = text {
                                    obj.insert(field_name.into(), json!(t));
                                }
                            } else if let Some(t) = text {
                                obj.insert(field_name.into(), json!(t));
                            }
                        } else if let Some(t) = text {
                            obj.insert(field_name.into(), json!(t));
                        }
                        if let Some(extra_fields) =
                            raw.get("extra_fields").and_then(Value::as_object)
                        {
                            for (k, v) in extra_fields {
                                if !is_non_passthrough_message_key(k) && !obj.contains_key(k) {
                                    obj.insert(k.clone(), v.clone());
                                }
                            }
                        }
                    } else {
                        // 跨来源或普通文本思考：提取真实非空思考（跳过 Gemini 纯签名锚点），
                        // 绝不盲插 `REASONING_PLACEHOLDER`。
                        let combined_blocks: Vec<&str> = m
                            .reasoning_blocks
                            .iter()
                            .filter(|b| !is_pure_signature_anchor(b) && !b.text.is_empty())
                            .map(|b| b.text.as_str())
                            .collect();
                        if !combined_blocks.is_empty() {
                            obj.insert(
                                "reasoning_content".into(),
                                json!(combined_blocks.join("\n")),
                            );
                        } else if let Some(text) = m.reasoning.as_deref().filter(|s| !s.is_empty())
                        {
                            obj.insert("reasoning_content".into(), json!(text));
                        }
                    }
                }
                if require_assistant_field
                    && policy == ReasoningPolicy::Include
                    && !obj.keys().any(|key| {
                        matches!(
                            key.as_str(),
                            "reasoning_content" | "reasoning" | "reasoning_text"
                        )
                    })
                {
                    obj.insert(
                        "reasoning_content".into(),
                        json!(super::REASONING_PLACEHOLDER),
                    );
                }
                out.push(Value::Object(obj));
            }
            Role::Tool => {
                seen_non_system = true;
                let Some(raw_id) = m.tool_call_id.as_deref().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let wire_id = id_map
                    .as_ref()
                    .and_then(|map| map.get(raw_id))
                    .map(String::as_str)
                    .unwrap_or(raw_id);
                let model_content = super::normalize_tool_result_text_for_wire(&m.text);
                out.push(
                    json!({ "role": "tool", "tool_call_id": wire_id, "content": model_content }),
                );
            }
        }
    }
    out
}

/// 识别默认要求 `max_completion_tokens` 且拒收 `temperature` 的 OpenAI 推理系列模型：
/// 覆盖 `o1*`、`o3*`、`o4*` 与 `gpt-5*`（排除 `gpt-5-chat*` 非推理聊天模型，兼容网关前缀如 `openai/gpt-5`）。
fn is_openai_reasoning_series(model: &str) -> bool {
    let raw = model.trim().to_ascii_lowercase();
    let stem = raw.rsplit(['/', ':']).next().unwrap_or(&raw).trim();
    if stem.starts_with("gpt-5-chat") {
        return false;
    }
    stem.starts_with("o1")
        || stem.starts_with("o3")
        || stem.starts_with("o4")
        || stem.contains("o1-")
        || stem.contains("o3-")
        || stem.contains("o4-")
        || stem.starts_with("gpt-5")
}

#[cfg(test)]
fn build_request_body(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &OpenAiCompatConfig,
    policy: ReasoningPolicy,
) -> Value {
    build_request_body_with_overrides(
        model,
        messages,
        tools,
        options,
        cfg,
        policy,
        AdaptiveWireOverrides::default(),
    )
}

fn build_request_body_with_overrides(
    model: &str,
    messages: &[Message],
    tools: &[ToolDef],
    options: &ChatOptions,
    cfg: &OpenAiCompatConfig,
    policy: ReasoningPolicy,
    overrides: AdaptiveWireOverrides,
) -> Value {
    let mut body = Map::new();
    let target_scope = chat_provider_scope(cfg);
    body.insert("model".into(), json!(model));
    body.insert(
        "messages".into(),
        json!(format_messages_for_scope_with_host(
            messages,
            policy,
            cfg.supports_vision,
            cfg.coalesce_system,
            &target_scope,
            model,
            &cfg.base_url,
            !overrides.downgrade_same_host_raw,
            overrides.require_assistant_field,
        )),
    );
    body.insert("stream".into(), json!(true));
    if cfg.stream_usage && !overrides.stream_usage_unsupported {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if overrides.send_prompt_cache_ttl {
        super::apply_openai_request_ttl(cfg.prompt_cache_ttl.as_deref(), &mut body);
    }

    let is_reasoning_series = is_openai_reasoning_series(model);

    let is_effort_off = super::thinking::is_effort_off(options.reasoning_effort.as_ref())
        || cfg.thinking_type.as_deref() == Some("disabled");

    let max_tokens = options.max_tokens.or(cfg.max_tokens);
    let budget_ceiling = max_tokens.unwrap_or_else(|| {
        cfg.context_window
            .saturating_sub(super::thinking::MIN_ANSWER_TOKENS)
            .max(1)
    });
    let effective_budget = if is_effort_off {
        None
    } else {
        super::thinking::resolve_budget(
            super::thinking::ThinkingFamily::OpenAiChat,
            cfg.thinking_budget,
            options.reasoning_effort.as_ref(),
            budget_ceiling,
        )
        .map(|plan| plan.tokens)
    };

    if let Some(max_tokens) = max_tokens {
        let field = match overrides.max_tokens_field_override {
            MAX_TOKENS_OVERRIDE_MAX_TOKENS => "max_tokens",
            MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS => "max_completion_tokens",
            _ => match cfg
                .max_tokens_field
                .as_deref()
                .map(str::trim)
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("max_tokens") => "max_tokens",
                Some("max_completion_tokens") => "max_completion_tokens",
                _ if is_reasoning_series => "max_completion_tokens",
                _ => "max_tokens",
            },
        };
        body.insert(field.into(), json!(max_tokens));
    }
    if !tools.is_empty() && supports_tool_choice(model) {
        match &options.tool_choice {
            ToolChoice::Auto => {}
            ToolChoice::Required => {
                body.insert("tool_choice".into(), json!("required"));
            }
            ToolChoice::Specific(name) => {
                body.insert(
                    "tool_choice".into(),
                    json!({ "type": "function", "function": { "name": name } }),
                );
            }
            ToolChoice::None => {
                body.insert("tool_choice".into(), json!("none"));
            }
        }
    }
    let wire_effort =
        resolve_wire_effort_with_off(model, options, overrides.reasoning_effort_off.as_deref());
    // When an explicit thinking_budget is active, send only the budget
    // (`thinking.budget_tokens`) and omit `reasoning_effort` so the two
    // mutually-exclusive control surfaces never ride together.
    if effective_budget.is_none() {
        if let Some(effort) = &wire_effort {
            body.insert("reasoning_effort".into(), json!(effort));
        }
    }
    if let Some(t) = options.temperature {
        if !is_reasoning_series && wire_effort.is_none() && effective_budget.is_none() {
            body.insert("temperature".into(), json!(t));
        }
    }
    let has_thinking_config = cfg.thinking_type.is_some() || cfg.thinking_budget.is_some();
    if has_thinking_config {
        let thinking_type_override = if is_effort_off {
            Some("disabled")
        } else {
            cfg.thinking_type.as_deref()
        };
        if let Some(thinking) = thinking_body_value(
            thinking_type_override,
            cfg.thinking_keep.as_deref(),
            effective_budget,
        ) {
            body.insert("thinking".into(), thinking);
        }
    }
    let has_tool_history = messages
        .iter()
        .any(|m| !m.tool_calls.is_empty() || m.role == Role::Tool);
    if !tools.is_empty() {
        let explicit_family =
            super::tool_schema::SchemaFamily::from_config(cfg.tool_schema_sanitizer.as_deref());
        let family = super::tool_schema::family_for(model, explicit_family);
        let supports_strict = supports_strict_mode(cfg) && !overrides.strict_unsupported;
        let t: Vec<Value> = tools
            .iter()
            .map(|td| {
                let mut function = json!({
                    "name": td.name,
                    "description": td.description,
                    "parameters": super::tool_schema::project(
                        super::sanitize_schema_for_wire(&td.parameters),
                        family,
                    ),
                });
                if supports_strict {
                    function["strict"] = json!(false);
                }
                json!({ "type": "function", "function": function })
            })
            .collect();
        body.insert("tools".into(), json!(t));
    } else if has_tool_history {
        // 对齐 OpenCode：历史消息中存在 tool_calls/tool_result 但本轮未传工具时，
        // 显式发 `tools: []`，避免 LiteLLM / Bedrock Chat 代理 400。
        body.insert("tools".into(), json!([]));
    }
    let mut val = Value::Object(body);
    super::merge_extra_body(&mut val, cfg.extra_body.as_ref());
    val
}

/// Whether the Chat Completions endpoint accepts `strict` on a function tool.
///
/// OpenCode parity: Moonshot / Together / Cloudflare AI Gateway / NVIDIA reject
/// the field, so it is omitted there; every other endpoint gets an explicit
/// `strict: false`. The config can override the heuristic either way.
fn supports_strict_mode(cfg: &OpenAiCompatConfig) -> bool {
    cfg.supports_strict_mode.unwrap_or_else(|| {
        let url = cfg.base_url.to_ascii_lowercase();
        let model = cfg.model.to_ascii_lowercase();
        let incompatible = url.contains("api.moonshot.")
            || model.contains("kimi")
            || url.contains("api.together.")
            || url.contains("gateway.ai.cloudflare.com")
            || url.contains("integrate.api.nvidia.com");
        !incompatible
    })
}

/// DeepSeek V4 thinking models (including the current `deepseek-flash` ID)
/// reject the `tool_choice` control parameter while still accepting tools in
/// auto mode. This is a model protocol constraint, not an endpoint property:
/// compatible gateways and fallback routes enforce it too.
fn supports_tool_choice(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    !(model.contains("deepseek-v4") || model.contains("deepseek-flash"))
}

/// Whether a model-name heuristic says this family takes a thinking-effort
/// control. Used as the FALLBACK when the user has not configured
/// `reasoning_effort` / `reasoning_levels` / `reasoning_model` on the model.
/// The wire still sends whatever custom level the user DID configure — see
/// [`resolve_wire_effort`] and [`effort_control_applicable`].
pub fn reason_effort_applicable(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("deepseek")
        || is_openai_reasoning_series(model)
        || jeikcode_config::config::provider::gemini_defaults_thinking(model)
        || m.contains("grok")
        || super::thinking::claude_supports_reasoning(model)
        || m.contains("thinking")
}

/// Effort string that actually rides the wire (Chat Completions
/// `reasoning_effort`, Responses `reasoning.effort`, Anthropic
/// `output_config.effort`).
///
/// Per-model custom levels always win (`ChatOptions.reasoning_effort`, which
/// already carries the user's `config.toml` / Ctrl+T value as a raw string via
/// [`ReasoningEffort::Custom`]). Grok defaults to `"high"` when unset.
pub(crate) fn resolve_wire_effort_with_off(
    model: &str,
    options: &ChatOptions,
    off_wire: Option<&str>,
) -> Option<String> {
    if let Some(effort) = &options.reasoning_effort {
        if matches!(effort, ReasoningEffort::Off) {
            return Some(off_wire.unwrap_or("none").to_string());
        }
        return Some(effort.as_str().to_string());
    }
    if model.to_ascii_lowercase().contains("grok") {
        Some(ReasoningEffort::High.as_str().to_string())
    } else {
        None
    }
}

pub fn resolve_wire_effort(model: &str, options: &ChatOptions) -> Option<String> {
    resolve_wire_effort_with_off(model, options, None)
}

/// Whether the UI should expose thinking-effort controls for this model.
/// True when the user configured a custom level list / current effort /
/// `reasoning_model`, OR the model-name heuristic matches.
pub fn effort_control_applicable(
    model: &str,
    reasoning_model: Option<bool>,
    reasoning_effort: Option<&str>,
    reasoning_levels: Option<&[String]>,
) -> bool {
    if reasoning_model == Some(true) {
        return true;
    }
    if reasoning_effort.is_some_and(|e| {
        let t = e.trim();
        !t.is_empty()
    }) {
        return true;
    }
    if reasoning_levels.is_some_and(|l| !l.is_empty()) {
        return true;
    }
    reason_effort_applicable(model)
}

/// True when an OPEN failure is a 400 specifically complaining about
/// `reasoning_effort`. Gateways hosting DeepSeek-V4 don't agree on the value
/// enum — DeepSeek's own API takes `max`, but SenseNova's returns
/// `field ReasoningEffort invalid, should be one of: low, medium, high, xhigh,
/// none`. Matched narrowly (400 + the field name in either casing) so an
/// unrelated 400 is never misrouted into the effort-strip path.
fn is_reasoning_effort_rejection(e: &ProviderError) -> bool {
    e.http_status == Some(400) && {
        let m = e.message.to_ascii_lowercase();
        m.contains("reasoning_effort") || m.contains("reasoningeffort")
    }
}

fn is_max_tokens_switch_to_completion_rejection(e: &ProviderError) -> bool {
    if e.http_status != Some(400) && e.http_status != Some(422) {
        return false;
    }
    let m = e.message.to_ascii_lowercase();
    m.contains("max_completion_tokens")
        || (m.contains("max_tokens")
            && (m.contains("unsupported")
                || m.contains("not supported")
                || m.contains("use 'max_completion_tokens'")
                || m.contains("unknown")
                || m.contains("invalid parameter")))
}

fn is_max_completion_tokens_rejection(e: &ProviderError) -> bool {
    if e.http_status != Some(400) && e.http_status != Some(422) {
        return false;
    }
    let m = e.message.to_ascii_lowercase();
    m.contains("max_completion_tokens")
        && (m.contains("unsupported")
            || m.contains("not supported")
            || m.contains("unknown")
            || m.contains("unrecognized")
            || m.contains("extra_forbidden")
            || m.contains("unexpected"))
}

fn is_stream_options_rejection(e: &ProviderError) -> bool {
    if e.http_status != Some(400) && e.http_status != Some(422) {
        return false;
    }
    let m = e.message.to_ascii_lowercase();
    (m.contains("stream_options") || m.contains("include_usage"))
        && (m.contains("unsupported")
            || m.contains("not supported")
            || m.contains("unknown")
            || m.contains("unrecognized")
            || m.contains("not allowed")
            || m.contains("extra_forbidden")
            || m.contains("unexpected"))
}

fn is_strict_field_rejection(e: &ProviderError) -> bool {
    if e.http_status != Some(400) && e.http_status != Some(422) {
        return false;
    }
    let m = e.message.to_ascii_lowercase();
    m.contains("strict")
        && (m.contains("unknown")
            || m.contains("unrecognized")
            || m.contains("unsupported")
            || m.contains("not allowed")
            || m.contains("extra_forbidden")
            || m.contains("unexpected"))
}

/// The actionable error shown once when a gateway rejects `reasoning_effort`.
/// The turn fails, but [`OpenAiCompatProvider::effort_unsupported`] is set so the
/// user's next send strips the field and succeeds.
fn effort_unsupported_error() -> ProviderError {
    ProviderError {
        retryable: false,
        message: "当前模型/网关不支持「强度」(reasoning_effort) 设置，已为本会话自动禁用——请重新发送。\
                  (Provider rejected reasoning_effort; auto-disabled for this session — resend to continue.)"
            .to_string(),
        http_status: Some(400),
        ..Default::default()
    }
}

/// Build `thinking` request-body object (for Kimi, or OpenAI-compatible gateways that accept Anthropic-style thinking).
/// `None` when thinking_type, thinking_keep, and thinking_budget are all unset, so the caller omits the whole key.
fn thinking_body_value(
    thinking_type: Option<&str>,
    thinking_keep: Option<&str>,
    thinking_budget: Option<u32>,
) -> Option<Value> {
    if thinking_type.is_none() && thinking_keep.is_none() && thinking_budget.is_none() {
        return None;
    }
    let mut obj = Map::new();
    let type_val = thinking_type.unwrap_or(if thinking_budget.is_some() {
        "enabled"
    } else {
        ""
    });
    if !type_val.is_empty() {
        obj.insert("type".into(), json!(type_val));
    }
    if let Some(k) = thinking_keep {
        obj.insert("keep".into(), json!(k));
    }
    if let Some(b) = thinking_budget {
        if type_val != "disabled" {
            obj.insert("budget_tokens".into(), json!(b));
        }
    }
    if obj.is_empty() {
        None
    } else {
        Some(Value::Object(obj))
    }
}

fn effort_str(e: &ReasoningEffort) -> &str {
    e.as_str()
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

fn open_error(e: reqwest::Error) -> ProviderError {
    ProviderError {
        // Broadened: also retry stale-keep-alive resets (is_connect()==false).
        retryable: retry::is_retryable_reqwest_error(&e),
        // Surface the full source chain so the cause (connection reset / dns /
        // proxy) is visible in the error line instead of the opaque shell.
        message: format!("open failed: {}", retry::err_chain(&e)),
        ..Default::default()
    }
}

fn extract_error_detail(text: &str) -> String {
    super::extract_http_error_detail(text)
}

fn provider_error_code(envelope: &serde_json::Value) -> Option<String> {
    super::extract_provider_error_code_from_value(envelope)
}

// ---------------------------------------------------------------------------
// SSE decoding (unit-testable, no network)
// ---------------------------------------------------------------------------

const MAX_TOOL_CALL_DELTAS: usize = 20000;

/// Stateful Server-Sent-Events decoder. Feed it raw byte chunks; it returns whole
/// kernel `StreamEvent`s.
struct SseDecoder {
    provider_scope: String,
    buf: Vec<u8>,
    /// Per-index `(id, name, accumulated_args)` for in-flight tool calls.
    tool_calls: Vec<(String, String, String)>,
    /// 供无 `index` 的流式 `tool_calls` 路由，防止并发工具全覆盖 `index = 0`。
    id_to_tool_index: HashMap<String, usize>,
    active_tool_index: Option<usize>,
    last_usage: Option<TokenUsage>,
    truncated: bool,
    done: bool,
    response_id_seen: bool,
    response_model_seen: bool,
    seen_finish: bool,
    tool_call_delta_count: usize,
    /// 记录扩展推理字段名 / `reasoning_details` / `tool_calls[].extra_content` / 未知扩展字段。
    reasoning_field: Option<String>,
    reasoning_text_buf: String,
    reasoning_details: Vec<Value>,
    tool_extra_contents: Vec<Value>,
    extra_fields: Map<String, Value>,
    emitted_reasoning_item: bool,
    /// 本轮是否已经产出过正文 / 思考 / 拒答文本。用于区分「流式增量」与「流末全量快照」：
    /// MiniMax 等上游会在 `[DONE]` 前额外补一条 `object=chat.completion` 的完整消息快照，
    /// 其 `message.content` / `message.reasoning_content` 是整段全文（实测逐字符等于
    /// 全部 delta 的拼接）。若在该通道已产出后仍把快照当增量追加，正文/思考会整体翻倍。
    /// 仅当该通道整轮从未产出过内容时，`message.*` 才作为兜底正文/思考被接收。
    emitted_text: bool,
    emitted_reasoning: bool,
    emitted_refusal: bool,
}

fn is_non_passthrough_message_key(key: &str) -> bool {
    matches!(
        key,
        "role"
            | "content"
            | "refusal"
            | "tool_calls"
            | "function_call"
            | "annotations"
            | "audio"
            | "parsed"
            | "logprobs"
            | "index"
            | "status"
            | "reasoning_content"
            | "reasoning"
            | "reasoning_text"
            | "reasoning_details"
            // MiniMax 等上游在每一帧 delta 上都会重复携带的「信封元数据」，
            // 既非正文也非分片，不能进 `extra_fields` 被无脑累加成 `"MiniMax AIMiniMax AI…"`。
            | "name"
            | "audio_content"
    )
}

impl SseDecoder {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_scope("chat:default::test".to_string())
    }

    fn with_scope(provider_scope: String) -> Self {
        Self {
            provider_scope,
            buf: Vec::new(),
            tool_calls: Vec::new(),
            id_to_tool_index: HashMap::new(),
            active_tool_index: None,
            last_usage: None,
            truncated: false,
            done: false,
            response_id_seen: false,
            response_model_seen: false,
            seen_finish: false,
            tool_call_delta_count: 0,
            reasoning_field: None,
            reasoning_text_buf: String::new(),
            reasoning_details: Vec::new(),
            tool_extra_contents: Vec::new(),
            extra_fields: Map::new(),
            emitted_reasoning_item: false,
            emitted_text: false,
            emitted_reasoning: false,
            emitted_refusal: false,
        }
    }

    fn merge_extra_fields(&mut self, incoming: Map<String, Value>, is_snapshot: bool) {
        for (k, v) in incoming {
            if is_non_passthrough_message_key(&k)
                || v.is_null()
                || matches!(&v, Value::String(s) if s.is_empty())
            {
                continue;
            }
            if is_snapshot {
                self.extra_fields.insert(k, v);
                continue;
            }
            match (self.extra_fields.get_mut(&k), v) {
                (Some(Value::String(existing)), Value::String(piece)) => {
                    if k == "encrypted_content" && existing == &piece {
                        continue;
                    }
                    existing.push_str(&piece);
                }
                (Some(Value::Array(existing)), Value::Array(items)) => {
                    existing.extend(items);
                }
                (Some(Value::Object(existing)), Value::Object(map)) => {
                    for (mk, mv) in map {
                        existing.insert(mk, mv);
                    }
                }
                (_, val) => {
                    self.extra_fields.insert(k, val);
                }
            }
        }
    }

    fn flush_extended_reasoning_item(&mut self, out: &mut Vec<StreamEvent>) {
        if self.emitted_reasoning_item {
            return;
        }
        let has_non_default_field = self
            .reasoning_field
            .as_deref()
            .is_some_and(|f| f != "reasoning_content");
        let has_details = !self.reasoning_details.is_empty();
        let has_tool_extras = !self.tool_extra_contents.is_empty();
        let has_extra_fields = !self.extra_fields.is_empty();
        if !has_non_default_field && !has_details && !has_tool_extras && !has_extra_fields {
            return;
        }
        self.emitted_reasoning_item = true;
        let mut raw = Map::new();
        raw.insert("protocol".into(), json!("chat"));
        if let Some(ref field) = self.reasoning_field {
            raw.insert("field".into(), json!(field));
        }
        if has_details {
            raw.insert(
                "reasoning_details".into(),
                Value::Array(std::mem::take(&mut self.reasoning_details)),
            );
        }
        if has_tool_extras {
            raw.insert(
                "tool_extra_contents".into(),
                Value::Array(std::mem::take(&mut self.tool_extra_contents)),
            );
        }
        let opaque = self
            .extra_fields
            .get("encrypted_content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if has_extra_fields {
            raw.insert(
                "extra_fields".into(),
                Value::Object(std::mem::take(&mut self.extra_fields)),
            );
        }
        let text = (!self.reasoning_text_buf.is_empty())
            .then(|| std::mem::take(&mut self.reasoning_text_buf));
        out.push(StreamEvent::ReasoningItem {
            text,
            opaque,
            provider: self.provider_scope.clone(),
            id: None,
            raw_item: Some(Value::Object(raw)),
        });
    }

    fn flush_tool_calls(&mut self, out: &mut Vec<StreamEvent>) {
        for (id, name, args) in std::mem::take(&mut self.tool_calls) {
            if !id.is_empty() || !name.is_empty() || !args.is_empty() {
                let arguments = if args.trim().is_empty() {
                    "{}".to_string()
                } else {
                    args
                };
                out.push(StreamEvent::ToolCall(ToolCall {
                    id,
                    name,
                    arguments,
                }));
            }
        }
        self.id_to_tool_index.clear();
        self.active_tool_index = None;
    }

    fn merge_reasoning_detail(&mut self, detail: Value, out: &mut Vec<StreamEvent>) {
        let ty = detail
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        // 提取可读文本推送流式思考展示（避免与同帧 reasoning_content 重复时由调用方去重）。
        if let Some(text) = detail
            .get("text")
            .or_else(|| detail.get("summary"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.reasoning_text_buf.push_str(text);
            out.push(StreamEvent::Reasoning(text.to_string()));
        }
        // 合并连续同类型的 `reasoning.text` / `reasoning.summary` 分片，完整保留 `encrypted` 等条目。
        let mergeable_key = match ty.as_str() {
            "reasoning.text" => Some("text"),
            "reasoning.summary" | "summary" => Some("summary"),
            _ => None,
        };
        if let Some(key) = mergeable_key {
            let incoming_idx = detail.get("index").and_then(Value::as_u64);
            let incoming_piece = detail.get(key).and_then(Value::as_str).unwrap_or("");
            if let Some(last) = self.reasoning_details.last_mut() {
                let same_type = last.get("type").and_then(Value::as_str) == Some(ty.as_str());
                let same_idx = last.get("index").and_then(Value::as_u64) == incoming_idx;
                if same_type && same_idx {
                    if let Some(obj) = last.as_object_mut() {
                        let prev = obj
                            .get(key)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        obj.insert(key.into(), json!(format!("{prev}{incoming_piece}")));
                        return;
                    }
                }
            }
        }
        self.reasoning_details.push(detail);
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<StreamEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line);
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
        self.flush_extended_reasoning_item(&mut out);
        self.flush_tool_calls(&mut out);
        if let Some(u) = self.last_usage.take() {
            out.push(StreamEvent::Usage(u));
        }
        out.push(StreamEvent::Done {
            truncated: self.truncated,
        });
        self.done = true;
        out
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<StreamEvent>) {
        let Some(data) = line.strip_prefix("data:") else {
            return;
        };
        let data = data.trim();
        if data == "[DONE]" {
            out.extend(self.finish());
            return;
        }
        // `data: null` / `data: : keepalive` / 空负载静默跳过，绝不误报 Malformed。
        if super::is_sse_keepalive_or_null(data) {
            return;
        }
        let chunk: ChunkResponse = match serde_json::from_str(data) {
            Ok(c) => c,
            Err(_) => {
                out.push(StreamEvent::Malformed);
                return;
            }
        };
        if !self.response_id_seen {
            if let Some(id) = chunk.id.as_deref().filter(|s| !s.is_empty()) {
                self.response_id_seen = true;
                out.push(StreamEvent::ResponseId(id.to_string()));
            }
        }
        if !self.response_model_seen {
            if let Some(model) = chunk.model.as_deref().filter(|s| !s.is_empty()) {
                self.response_model_seen = true;
                out.push(StreamEvent::ResponseModel(model.to_string()));
            }
        }
        if let Some(err) = &chunk.error {
            let envelope = json!({ "error": err });
            let detail = super::extract_http_error_detail(&envelope.to_string());
            let code = super::extract_provider_error_code_from_value(&envelope);
            let message = format!(
                "provider error: {}",
                if detail.is_empty() {
                    "unknown error"
                } else {
                    &detail
                }
            );
            out.push(StreamEvent::Error(super::build_stream_json_error(
                &envelope, message, code,
            )));
            self.done = true;
            return;
        }
        if let Some(u) = chunk.usage {
            self.last_usage = Some(map_usage(u));
        }
        let Some(mut choice) = chunk.choices.into_iter().next() else {
            return;
        };
        if let Some(u) = choice.usage {
            self.last_usage = Some(map_usage(u));
        }
        let delta_text = choice.delta.content.as_ref().and_then(json_to_text);
        // 终态快照判别（根因所在）：MiniMax 等上游在流末会补一条带全量 `message.content`
        // 的非 chunk 报文。只有本通道整轮尚未从 delta 产出过正文时，`message.content`
        // 才作为兜底正文；否则它就是前文 delta 的完整快照，再追加会整体翻倍。
        let message_text = if self.emitted_text {
            None
        } else {
            choice
                .message
                .as_ref()
                .and_then(|message| json_to_text(&message.content))
        };
        if let Some(c) = delta_text {
            self.emitted_text = true;
            out.push(StreamEvent::TextDelta(c));
        } else if let Some(c) = message_text {
            self.emitted_text = true;
            out.push(StreamEvent::TextDelta(c));
        }
        // 接收 `delta.refusal` / `message.refusal`，避免策略拒答被静默吞掉。
        // 与正文同属 `TextDelta` 通道，流末快照里的 `message.refusal` 同样不得二次追加。
        let refusal = choice
            .delta
            .refusal
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if self.emitted_refusal {
                    return None;
                }
                choice
                    .message
                    .as_ref()
                    .and_then(|m| m.refusal.as_deref())
                    .filter(|s| !s.is_empty())
            });
        if let Some(r) = refusal {
            self.emitted_refusal = true;
            out.push(StreamEvent::TextDelta(r.to_string()));
        }

        // 多字段推理文本提取：`reasoning_content` / `reasoning` / `reasoning_text`。
        // 思考通道同样区分「增量」与「流末全量快照」：`message.reasoning_content` 仅在
        // 整轮从未流过思考时才作为兜底。MiniMax 的快照实测会带全量 `reasoning_content`，
        // 若不加门禁会与扁平 `reasoning` / 签名块 `reasoning_blocks` 一起重复累加。
        let message_reasoning_allowed = !self.emitted_reasoning;
        let reasoning_pair: Option<(&'static str, String)> = choice
            .delta
            .reasoning_content
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| ("reasoning_content", s.to_string()))
            .or_else(|| {
                choice
                    .delta
                    .reasoning
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| ("reasoning", s.to_string()))
            })
            .or_else(|| {
                choice
                    .delta
                    .reasoning_text
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| ("reasoning_text", s.to_string()))
            })
            .or_else(|| {
                if !message_reasoning_allowed {
                    return None;
                }
                choice.message.as_ref().and_then(|m| {
                    m.reasoning_content
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|s| ("reasoning_content", s.to_string()))
                        .or_else(|| {
                            m.reasoning
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(|s| ("reasoning", s.to_string()))
                        })
                        .or_else(|| {
                            m.reasoning_text
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(|s| ("reasoning_text", s.to_string()))
                        })
                })
            });
        let had_plain_reasoning_this_chunk = reasoning_pair.is_some();
        if let Some((field, r)) = reasoning_pair {
            if self.reasoning_field.is_none() {
                self.reasoning_field = Some(field.to_string());
            }
            self.emitted_reasoning = true;
            self.reasoning_text_buf.push_str(&r);
            out.push(StreamEvent::Reasoning(r));
        }

        // 捕获 OpenRouter / Kimi `reasoning_details` 数组。
        let details = choice.delta.reasoning_details.or_else(|| {
            choice
                .message
                .as_ref()
                .and_then(|m| m.reasoning_details.clone())
        });
        if let Some(details) = details {
            for item in details {
                if had_plain_reasoning_this_chunk {
                    // 已经通过 reasoning_content/reasoning 推送过流式文本，仅保存结构不重复推送。
                    let mut sink = Vec::new();
                    self.merge_reasoning_detail(item, &mut sink);
                } else {
                    self.merge_reasoning_detail(item, out);
                }
            }
        }

        let delta_extra = std::mem::take(&mut choice.delta.extra);
        let msg_extra = choice
            .message
            .as_mut()
            .map(|m| std::mem::take(&mut m.extra))
            .unwrap_or_default();
        self.merge_extra_fields(delta_extra, false);
        self.merge_extra_fields(msg_extra, true);

        let tcs = choice
            .delta
            .tool_calls
            .or_else(|| choice.message.and_then(|m| m.tool_calls));
        if let Some(tcs) = tcs {
            if self.seen_finish || self.tool_call_delta_count >= MAX_TOOL_CALL_DELTAS {
                out.extend(self.finish());
                return;
            }
            for tc in tcs {
                self.tool_call_delta_count += 1;
                let tc_id_non_empty = tc
                    .id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                // 修复无 `tc.index` 时全部落入 `0` 互相覆盖的缺陷：
                // 1) 优先用显式 `tc.index`；2) 按 `tc.id` 复用已有槽位；
                // 3) 出现新 `tc.id` 时顺延分配新槽位；4) 纯参数续片归入当前活跃槽位。
                let idx = if let Some(explicit) = tc.index {
                    explicit
                } else if let Some(ref id) = tc_id_non_empty {
                    if let Some(&existing) = self.id_to_tool_index.get(id) {
                        existing
                    } else {
                        self.tool_calls.len()
                    }
                } else {
                    self.active_tool_index.unwrap_or(0)
                };
                self.active_tool_index = Some(idx);

                while self.tool_calls.len() <= idx {
                    self.tool_calls
                        .push((String::new(), String::new(), String::new()));
                }
                let entry = &mut self.tool_calls[idx];
                let mut delta_id: Option<String> = None;
                let mut delta_name: Option<String> = None;
                let mut delta_args = String::new();
                if let Some(id) = tc_id_non_empty {
                    self.id_to_tool_index.insert(id.clone(), idx);
                    entry.0 = id.clone();
                    delta_id = Some(id);
                }
                if let Some(ec) = tc.extra_content {
                    if !ec.is_null() {
                        self.tool_extra_contents.push(json!({
                            "tool_call_id": entry.0,
                            "index": idx,
                            "extra_content": ec,
                        }));
                    }
                }
                if let Some(f) = tc.function {
                    if let Some(name) = f.name {
                        if !name.is_empty() {
                            entry.1 = name.clone();
                            delta_name = Some(name);
                        }
                    }
                    if let Some(args) = f.arguments {
                        entry.2.push_str(&args);
                        delta_args = args;
                    }
                }
                if delta_id.is_some() || delta_name.is_some() || !delta_args.is_empty() {
                    out.push(StreamEvent::ToolCallDelta {
                        index: idx as u32,
                        id: delta_id,
                        name: delta_name,
                        arguments: delta_args,
                    });
                }
            }
        }
        if let Some(fr) = choice.finish_reason.filter(|s| !s.is_empty()) {
            if fr == "error" || fr == "network_error" {
                self.done = true;
                out.push(StreamEvent::Error(ProviderError {
                    retryable: true,
                    resumable: true,
                    message: format!("upstream stream terminated with finish_reason={fr}"),
                    code: Some(fr),
                    ..Default::default()
                }));
                return;
            }
            self.seen_finish = true;
            self.flush_extended_reasoning_item(out);
            self.flush_tool_calls(out);
            if fr == "length" {
                self.truncated = true;
            }
        }
    }
}

fn map_usage(u: ChunkUsage) -> TokenUsage {
    let cached = u
        .prompt_cache_hit_tokens // DeepSeek
        .or(u.cached_tokens) // GLM / Zhipu
        .or(u.cache_read_input_tokens) // Anthropic-via-Chat / OpenRouter
        .or_else(|| u.prompt_tokens_details.and_then(|d| d.cached_tokens)) // OpenAI Chat
        .or_else(|| u.input_tokens_details.and_then(|d| d.cached_tokens)) // OpenAI Responses / Generic
        .unwrap_or(0);
    let completion = u.completion_tokens.unwrap_or(0);
    TokenUsage {
        prompt: u.prompt_tokens.unwrap_or(0),
        completion,
        cached,
    }
}

// ---------------------------------------------------------------------------
// Wire chunk types (deserialize)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ChunkResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<ChunkUsage>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
    #[serde(default)]
    message: Option<ChoiceMessage>,
    #[serde(default)]
    finish_reason: Option<String>,
    /// Moonshot 等网关把 usage 放在 choice 内部而非顶层。
    #[serde(default)]
    usage: Option<ChunkUsage>,
}

#[derive(Deserialize, Default)]
struct ChoiceMessage {
    #[serde(default)]
    content: Value,
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_text: Option<String>,
    #[serde(default)]
    reasoning_details: Option<Vec<Value>>,
    #[serde(default)]
    tool_calls: Option<Vec<DeltaToolCall>>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn json_to_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => {
            let text = text.as_str();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        Value::Array(parts) => {
            let mut out = String::new();
            for part in parts {
                if let Some(text) = part.as_str() {
                    out.push_str(text);
                } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(out)
            }
        }
        _ => None,
    }
}

#[derive(Deserialize, Default)]
struct Delta {
    #[serde(default)]
    content: Option<Value>,
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_text: Option<String>,
    #[serde(default)]
    reasoning_details: Option<Vec<Value>>,
    #[serde(default)]
    tool_calls: Option<Vec<DeltaToolCall>>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Deserialize)]
struct DeltaToolCall {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FuncDelta>,
    /// Gemini-over-Chat 等网关在 tool_call 上附带的 `extra_content.google.thought_signature`。
    #[serde(default)]
    extra_content: Option<Value>,
}

#[derive(Deserialize)]
struct FuncDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ChunkUsage {
    #[serde(default)]
    prompt_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens: Option<u32>,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u32>,
    #[serde(default)]
    cached_tokens: Option<u32>,
    #[serde(default)]
    cache_read_input_tokens: Option<u32>,
    #[serde(default)]
    #[allow(dead_code)]
    cache_creation_input_tokens: Option<u32>,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
    #[serde(default)]
    input_tokens_details: Option<PromptTokensDetails>,
    #[serde(default)]
    #[allow(dead_code)]
    completion_tokens_details: Option<CompletionTokensDetails>,
}

#[derive(Deserialize, Clone, Copy)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
}

#[derive(Deserialize, Clone, Copy)]
struct CompletionTokensDetails {
    #[serde(default)]
    #[allow(dead_code)]
    reasoning_tokens: Option<u32>,
}

// ---------------------------------------------------------------------------
// Tests (deterministic, no network)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{RequestSigningError, SignedAuth};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct RecoveringSigner {
        generation: AtomicUsize,
        recoveries: AtomicUsize,
    }

    #[derive(Clone, Copy)]
    enum RecoveryFailure {
        Transient,
        ReauthenticationRequired,
        Local,
    }

    struct FailingRecoverySigner(RecoveryFailure);

    #[async_trait]
    impl RequestSigner for FailingRecoverySigner {
        fn sign(&self, _body: &[u8]) -> Result<SignedAuth, RequestSigningError> {
            Ok(SignedAuth {
                bearer: Some("rejected-token".to_string()),
                ..Default::default()
            })
        }

        async fn recover_unauthorized(
            &self,
            _rejected: &SignedAuth,
        ) -> Result<bool, RequestSigningError> {
            Err(match self.0 {
                RecoveryFailure::Transient => {
                    RequestSigningError::RecoveryTransient("broker unavailable".to_string())
                }
                RecoveryFailure::ReauthenticationRequired => {
                    RequestSigningError::ReauthenticationRequired("refresh rejected".to_string())
                }
                RecoveryFailure::Local => {
                    RequestSigningError::SigningFailed("auth store unavailable".to_string())
                }
            })
        }
    }

    #[async_trait]
    impl RequestSigner for RecoveringSigner {
        fn sign(&self, _body: &[u8]) -> Result<SignedAuth, RequestSigningError> {
            Ok(SignedAuth {
                bearer: Some(format!("token-{}", self.generation.load(Ordering::SeqCst))),
                ..Default::default()
            })
        }

        async fn recover_unauthorized(
            &self,
            rejected: &SignedAuth,
        ) -> Result<bool, RequestSigningError> {
            assert_eq!(rejected.bearer.as_deref(), Some("token-0"));
            self.recoveries.fetch_add(1, Ordering::SeqCst);
            self.generation.store(1, Ordering::SeqCst);
            Ok(true)
        }
    }

    // These tests build/rebuild the shared HTTP client, which reads
    // `SSL_CERT_FILE`. Serialize with the cert-env tests below so a concurrent
    // env swap cannot make the rebuild fail with a status-less transport error.
    #[tokio::test]
    #[serial_test::serial(ssl_cert_file_env)]
    async fn refreshable_signer_recovers_one_401_and_resigns_retry() {
        let server = MockServer::start().await;
        let responses = std::sync::Arc::new(AtomicUsize::new(0));
        let sequence = responses.clone();
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(move |_request: &wiremock::Request| {
                if sequence.fetch_add(1, Ordering::SeqCst) == 0 {
                    ResponseTemplate::new(401).set_body_string("expired")
                } else {
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string("data: [DONE]\n\n")
                }
            })
            .expect(2)
            .mount(&server)
            .await;

        let signer = std::sync::Arc::new(RecoveringSigner {
            generation: AtomicUsize::new(0),
            recoveries: AtomicUsize::new(0),
        });
        let mut cfg =
            OpenAiCompatConfig::new("unused", format!("{}/v1", server.uri()), "test-model");
        // Localhost wiremock may close a keep-alive connection between the first
        // 401 and the recovery retry. The provider layer intentionally makes a
        // single OPEN attempt (the kernel owns retry scheduling), so give this
        // harness a transport retry budget; a 401 itself is never retried unless
        // the signer recovers it.
        cfg.retry.max_attempts = 3;
        cfg.retry.base_delay = Duration::from_millis(10);
        cfg.request_signer = Some(signer.clone());
        let provider = OpenAiCompatProvider::new(cfg).unwrap();

        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("401 recovery should reopen the request");
        let events: Vec<_> = stream.collect().await;
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::Done { .. })));
        assert_eq!(signer.recoveries.load(Ordering::SeqCst), 1);

        let requests = server.received_requests().await.unwrap();
        let authorization: Vec<_> = requests
            .iter()
            .map(|request| {
                request.headers["authorization"]
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(authorization, ["Bearer token-0", "Bearer token-1"]);
    }

    #[tokio::test]
    #[serial_test::serial(ssl_cert_file_env)]
    async fn refreshable_signer_stops_after_second_401() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
            .expect(2)
            .mount(&server)
            .await;

        let signer = std::sync::Arc::new(RecoveringSigner {
            generation: AtomicUsize::new(0),
            recoveries: AtomicUsize::new(0),
        });
        let mut cfg =
            OpenAiCompatConfig::new("unused", format!("{}/v1", server.uri()), "test-model");
        // See the recovery test above: tolerate a stale localhost keep-alive
        // connection so the assertion exercises the second-401 branch, not a
        // transport error. A 401 is never retried by the transport layer.
        cfg.retry.max_attempts = 3;
        cfg.retry.base_delay = Duration::from_millis(10);
        cfg.request_signer = Some(signer.clone());
        let provider = OpenAiCompatProvider::new(cfg).unwrap();

        let error = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .err()
            .expect("a second 401 must terminate recovery");
        assert_eq!(
            error.http_status,
            Some(401),
            "second 401 must surface the auth-expired status, got: {error:?}"
        );
        assert_eq!(error.code.as_deref(), Some("authentication_expired"));
        assert!(error.message.contains("/provider"));
        assert_eq!(signer.recoveries.load(Ordering::SeqCst), 1);
    }

    async fn recovery_failure(kind: RecoveryFailure) -> ProviderError {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
            .expect(1)
            .mount(&server)
            .await;
        let mut cfg =
            OpenAiCompatConfig::new("unused", format!("{}/v1", server.uri()), "test-model");
        cfg.request_signer = Some(std::sync::Arc::new(FailingRecoverySigner(kind)));
        OpenAiCompatProvider::new(cfg)
            .unwrap()
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .err()
            .expect("recovery failure must terminate this OPEN")
    }

    #[tokio::test]
    async fn recovery_failure_preserves_transient_permanent_and_local_semantics() {
        let transient = recovery_failure(RecoveryFailure::Transient).await;
        assert!(transient.retryable);
        assert_eq!(
            transient.code.as_deref(),
            Some("authentication_refresh_transient")
        );
        assert!(transient.message.contains("broker unavailable"));

        let permanent = recovery_failure(RecoveryFailure::ReauthenticationRequired).await;
        assert!(!permanent.retryable);
        assert_eq!(permanent.code.as_deref(), Some("authentication_expired"));
        assert!(permanent.message.contains("/provider"));

        let local = recovery_failure(RecoveryFailure::Local).await;
        assert!(!local.retryable);
        assert_eq!(local.code.as_deref(), Some("request_signing_failed"));
        assert!(local.message.contains("auth store unavailable"));
    }

    async fn open_429_request_count(
        owner: jeikcode_kernel::provider::RateLimitRetryOwner,
    ) -> usize {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let mut cfg = OpenAiCompatConfig::new("test", format!("{}/v1", server.uri()), "test-model");
        cfg.retry = RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
        };
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let mut options = ChatOptions::default();
        options.rate_limit_retry_owner = owner;
        let result = provider.chat_stream(&[], &[], &options).await;
        assert!(matches!(result, Err(e) if e.http_status == Some(429)));
        server.received_requests().await.unwrap().len()
    }

    #[tokio::test]
    async fn per_call_owner_controls_real_429_open_retries() {
        use jeikcode_kernel::provider::RateLimitRetryOwner::{Kernel, Provider};

        assert_eq!(open_429_request_count(Provider).await, 2);
        assert_eq!(open_429_request_count(Kernel).await, 1);
    }

    // Classification lock for every supported vision naming rule plus a
    // representative text-only negative.
    #[test]
    fn model_suggests_vision_matches_core_classifications() {
        for m in [
            "gpt-4-vision-preview",
            "glm-4v",
            "qwen2-vl-7b",
            "vl-max",
            "got-ocr2",
            "grok-4v",
            "step-4.1v",
            "gpt-4o-mini",
            "claude-3-5-sonnet",
            "claude-sonnet-4-6",
            "claude-opus-4-8",
            "claude-haiku-4-5",
            "gemini-2.0-flash",
            "pixtral-12b",
            "llava-1.6",
            "qvq-72b",
        ] {
            assert!(model_suggests_vision(m), "should be vision: {m}");
        }
        for m in [
            "glm-5.2",
            "deepseek-v4",
            "gpt-4-turbo",
            "claude-2.1",
            "o3-mini",
        ] {
            assert!(!model_suggests_vision(m), "should be text-only: {m}");
        }
    }

    fn line(v: Value) -> String {
        format!("data: {}\n", v)
    }

    // ---- SwappableClient (auto-rebuild on poisoned pool) ----

    #[tokio::test]
    async fn swappable_client_rebuild_invokes_builder_and_swaps() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let sc = SwappableClient::new(false, move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(reqwest::Client::new())
        })
        .expect("initial build");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "constructed once up front");
        let _ = sc.get();
        assert_eq!(calls.load(Ordering::SeqCst), 1, "get() must NOT rebuild");
        sc.rebuild(false).expect("rebuild");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "rebuild() constructs a fresh client (empty pool)"
        );
    }

    #[tokio::test]
    async fn swappable_client_rebuild_failure_keeps_old_client() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        // First build succeeds; every rebuild after that fails.
        let sc = SwappableClient::new(false, move |_| {
            if c.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(reqwest::Client::new())
            } else {
                Err(ProviderError {
                    retryable: false,
                    message: "boom".into(),
                    ..Default::default()
                })
            }
        })
        .expect("initial build");
        // A failing rebuild must not panic and must leave a usable client in place.
        let error = sc.rebuild(false).expect_err("rebuild must surface failure");
        assert_eq!(error.message, "boom");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "rebuild attempted the builder"
        );
        let _still_usable = sc.get(); // does not panic → old client retained
    }

    // ---- request building ----

    #[test]
    fn format_messages_maps_roles_and_tool_result() {
        let msgs = vec![
            Message::system("sys"),
            Message::user("hi"),
            Message::assistant("ans", vec![]),
            Message::tool_result("call_1", "result text", false),
        ];
        let out = format_messages(&msgs, ReasoningPolicy::Exclude, true, false);
        assert_eq!(out[0], json!({"role":"system","content":"sys"}));
        assert_eq!(out[1], json!({"role":"user","content":"hi"}));
        assert_eq!(out[2]["role"], "assistant");
        assert_eq!(out[2]["content"], "ans");
        assert!(out[2].get("reasoning_content").is_none());
        assert_eq!(
            out[3],
            json!({"role":"tool","tool_call_id":"call_1","content":"result text"})
        );
    }

    #[test]
    fn empty_assistant_turn_is_dropped_instead_of_content_null() {
        // A cancelled/errored round can persist an assistant message carrying only
        // reasoning (no text, no tool calls). Sending it as `content:null` makes
        // strict gateways reject the ENTIRE history with
        // "Invalid assistant message: content or tool_calls must be set".
        let mut empty = Message::assistant("", vec![]);
        empty.reasoning = Some("partial thinking".into());
        let msgs = vec![Message::user("first"), empty, Message::user("retry")];
        let out = format_messages(&msgs, ReasoningPolicy::Include, true, false);
        assert_eq!(
            out.len(),
            2,
            "the empty assistant turn must be dropped: {out:?}"
        );
        assert_eq!(out[0], json!({"role":"user","content":"first"}));
        assert_eq!(out[1], json!({"role":"user","content":"retry"}));
    }

    #[test]
    fn tool_call_only_assistant_still_sends_null_content_and_calls() {
        use jeikcode_kernel::tool::ToolCall;

        let assistant = Message::assistant(
            "",
            vec![ToolCall {
                id: "call_1".into(),
                name: "read".into(),
                arguments: "{\"path\":\"a\"}".into(),
            }],
        );
        let out = format_messages(
            &[Message::user("go"), assistant],
            ReasoningPolicy::Exclude,
            true,
            false,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["content"], Value::Null);
        assert_eq!(out[1]["tool_calls"][0]["id"], "call_1");
    }

    #[test]
    fn coalesces_consecutive_system_messages_into_one() {
        let msgs = vec![
            Message::system("persona"),
            Message::system("MEMORY\n- fact"),
            Message::user("hi"),
        ];
        let out = format_messages(&msgs, ReasoningPolicy::Exclude, true, true);
        let systems = out.iter().filter(|v| v["role"] == "system").count();
        assert_eq!(
            systems, 1,
            "consecutive system messages must coalesce to one: {out:?}"
        );
        assert_eq!(
            out[0],
            json!({"role":"system","content":"persona\n\nMEMORY\n- fact"})
        );
        assert_eq!(out[1], json!({"role":"user","content":"hi"}));
        assert_eq!(out.len(), 2, "exactly one system + one user");
    }

    #[test]
    fn uncoalesced_system_messages_stay_separate_on_wire() {
        let msgs = vec![
            Message::system("persona"),
            Message::system("MEMORY\n- fact"),
            Message::user("hi"),
        ];
        let out = format_messages(&msgs, ReasoningPolicy::Exclude, true, false);
        let systems = out.iter().filter(|v| v["role"] == "system").count();
        assert_eq!(
            systems, 2,
            "uncoalesced system messages must remain separate: {out:?}"
        );
        assert_eq!(out[0], json!({"role":"system","content":"persona"}));
        assert_eq!(out[1], json!({"role":"system","content":"MEMORY\n- fact"}));
        assert_eq!(out[2], json!({"role":"user","content":"hi"}));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn user_without_images_stays_a_content_string() {
        // Byte-identical to the pre-multimodal path → a no-image conversation's prefix
        // cache is unperturbed.
        let out = format_messages(
            &[Message::user("hi")],
            ReasoningPolicy::Exclude,
            true,
            false,
        );
        assert_eq!(out[0], json!({"role":"user","content":"hi"}));
    }

    #[test]
    fn user_with_images_becomes_content_array() {
        use jeikcode_kernel::message::ImageContent;
        let m = Message::user_with_images(
            "look",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        let c = &out[0]["content"];
        assert!(c.is_array(), "multimodal content must be an array: {c}");
        assert_eq!(c[0], json!({"type":"text","text":"look"}));
        assert_eq!(c[1]["type"], "image_url");
        assert_eq!(c[1]["image_url"]["url"], "data:image/png;base64,QUJD");
    }

    /// Ported from v1 `multipart_degrades_to_text_when_target_is_text_only`:
    /// a resumed conversation whose history carries an image, sent to a TEXT-ONLY
    /// model (supports_vision=false), must degrade the image message to a plain
    /// STRING (caption kept, image bytes dropped) — a multimodal `content` array
    /// 400s the whole request (`glm-5.2 is not a multimodal model`) every turn.
    #[test]
    fn user_images_degrade_to_string_when_target_is_text_only() {
        use jeikcode_kernel::message::ImageContent;
        let m = Message::user_with_images(
            "[Image #1] 这是什么图啊",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, false, false);
        let c = &out[0]["content"];
        assert!(
            c.is_string(),
            "text-only target must get a string, got: {c}"
        );
        let s = c.as_str().unwrap();
        assert!(
            s.contains("这是什么图啊"),
            "caption must survive degradation: {s:?}"
        );
        assert!(
            !s.contains("data:image"),
            "no image_url bytes may leak: {s:?}"
        );
    }

    #[test]
    fn new_defaults_supports_vision_from_model_name() {
        // The smart default keeps core-decoupled callers (acp/review/clix) correct
        // without wiring: text-only models degrade images, vision models keep them.
        assert!(!OpenAiCompatConfig::new("k", "u", "glm-5.2").supports_vision);
        assert!(!OpenAiCompatConfig::new("k", "u", "deepseek-v4-flash").supports_vision);
        assert!(OpenAiCompatConfig::new("k", "u", "qwen3-vl-plus").supports_vision);
        assert!(OpenAiCompatConfig::new("k", "u", "gpt-4o-mini").supports_vision);
    }

    #[test]
    fn user_with_image_and_empty_text_omits_text_part() {
        use jeikcode_kernel::message::ImageContent;
        let m = Message::user_with_images(
            "",
            vec![ImageContent {
                media_type: "image/jpeg".into(),
                data: "eHl6".into(),
                origin: None,
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        let c = out[0]["content"].as_array().unwrap();
        assert_eq!(c.len(), 1, "no text part when text is empty");
        assert_eq!(c[0]["type"], "image_url");
    }

    #[test]
    fn empty_image_data_is_skipped_and_degrades_to_string() {
        use jeikcode_kernel::message::ImageContent;
        // An empty-data image carries nothing → skipped; with no text either, the message
        // degrades to a plain STRING content (never an empty content array a server rejects).
        let m = Message::user_with_images(
            "",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "".into(),
                origin: None,
            }],
        );
        assert_eq!(
            format_messages(&[m], ReasoningPolicy::Exclude, true, false)[0],
            json!({"role":"user","content":""})
        );
    }

    #[test]
    fn empty_media_type_falls_back_to_generic() {
        use jeikcode_kernel::message::ImageContent;
        let m = Message::user_with_images(
            "x",
            vec![ImageContent {
                media_type: "".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        assert_eq!(
            out[0]["content"][1]["image_url"]["url"],
            "data:application/octet-stream;base64,QUJD"
        );
    }

    #[test]
    fn assistant_tool_calls_keep_content_field() {
        let m = Message::assistant(
            "",
            vec![ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: "{\"path\":\"a\"}".into(),
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        let a = &out[0];
        assert_eq!(a["role"], "assistant");
        assert!(
            a["content"].is_null(),
            "empty assistant content must be JSON null, not \"\""
        );
        assert_eq!(a["tool_calls"][0]["id"], "c1");
        assert_eq!(a["tool_calls"][0]["type"], "function");
        assert_eq!(a["tool_calls"][0]["function"]["name"], "read");
        assert_eq!(
            a["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
    }

    #[test]
    fn assistant_tool_call_invalid_json_args_repaired_before_send() {
        // A weak model emitted an unescaped Windows path, so the stored arguments
        // string is INVALID JSON (`\U` is not a legal JSON escape). v1 repaired such
        // args before re-sending them in history; v2 must too — otherwise a strict
        // gateway (vLLM `json.loads(arguments)`) 400s the whole request on replay.
        let m = Message::assistant(
            "",
            vec![ToolCall {
                id: "c1".into(),
                name: "write".into(),
                // raw string: contains a single backslash before each segment.
                arguments:
                    r#"{"file_path":"C:\Users\fgv70\Downloads\deepseek.yaml","content":"app"}"#
                        .into(),
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        let args = out[0]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        let parsed: Value = serde_json::from_str(args)
            .unwrap_or_else(|e| panic!("outgoing arguments must be valid JSON ({e}): {args}"));
        // Repair preserves the path the model meant (backslashes survive a round-trip).
        assert_eq!(
            parsed["file_path"],
            "C:\\Users\\fgv70\\Downloads\\deepseek.yaml"
        );
    }

    #[test]
    fn assistant_tool_call_valid_json_args_stay_byte_verbatim() {
        // The cache-stability invariant: VALID arguments must pass through unchanged
        // (no re-encode), so the request prefix stays byte-stable across turns.
        let m = Message::assistant(
            "",
            vec![ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: "{\"path\":\"a\"}".into(),
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        assert_eq!(
            out[0]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
    }

    #[test]
    fn assistant_tool_call_unsalvageable_args_wrapped_as_valid_json() {
        // If repair can't recover valid JSON, wrap the raw text in a valid object so the
        // request still parses downstream — never put non-JSON on the wire.
        let m = Message::assistant(
            "",
            vec![ToolCall {
                id: "c1".into(),
                name: "bash".into(),
                arguments: "not json at all <tool_result>".into(),
            }],
        );
        let out = format_messages(&[m], ReasoningPolicy::Exclude, true, false);
        let args = out[0]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        assert!(
            serde_json::from_str::<Value>(args).is_ok(),
            "even unsalvageable args must serialize as valid JSON, got: {args}"
        );
    }

    #[test]
    fn reasoning_include_echoes_real_reasoning_without_blind_placeholder() {
        let mut with = Message::assistant("ans", vec![]);
        with.reasoning = Some("because".into());
        let no = Message::assistant("ans2", vec![]);
        let out = format_messages(&[with, no], ReasoningPolicy::Include, true, false);
        assert_eq!(out[0]["reasoning_content"], "because");
        assert!(
            out[1].get("reasoning_content").is_none(),
            "non-reasoning assistant turn must not receive a synthetic placeholder"
        );
    }

    #[test]
    fn reasoning_exclude_never_echoes() {
        let mut with = Message::assistant("ans", vec![]);
        with.reasoning = Some("because".into());
        let out = format_messages(&[with], ReasoningPolicy::Exclude, true, false);
        assert!(out[0].get("reasoning_content").is_none());
    }

    #[test]
    fn require_assistant_field_inserts_placeholder_only_when_missing() {
        let no = Message::assistant("ans2", vec![]);
        let out = format_messages_for_scope_with_host(
            &[no],
            ReasoningPolicy::Include,
            true,
            false,
            "chat:default::test",
            "",
            "",
            true,
            true,
        );
        assert_eq!(
            out[0]["reasoning_content"],
            json!(crate::provider::REASONING_PLACEHOLDER)
        );

        let mut with = Message::assistant("ans", vec![]);
        with.reasoning = Some("because".into());
        let out = format_messages_for_scope_with_host(
            &[with],
            ReasoningPolicy::Include,
            true,
            false,
            "chat:default::test",
            "",
            "",
            true,
            true,
        );
        assert_eq!(out[0]["reasoning_content"], "because");
    }

    #[test]
    fn body_basics_and_omissions() {
        let cfg = OpenAiCompatConfig::new("k", "https://x.test", "glm-5.1");
        let opts = ChatOptions::default();
        let body = build_request_body(
            "glm-5.1",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("tools").is_none(), "empty tools omitted");
        assert!(body.get("tool_choice").is_none(), "Auto omits tool_choice");
        assert!(
            body.get("temperature").is_none(),
            "None temperature omitted"
        );
        assert!(
            body.get("max_tokens").is_none(),
            "unset max_tokens is omitted by default"
        );
    }

    #[test]
    fn specific_tool_choice_uses_openai_function_shape() {
        let cfg = OpenAiCompatConfig::new("k", "https://x.test", "glm-5.1");
        let opts = ChatOptions {
            tool_choice: ToolChoice::Specific("todowrite".into()),
            ..Default::default()
        };
        let tools = vec![ToolDef {
            name: "todowrite".into(),
            description: "t".into(),
            parameters: json!({"type": "object"}),
        }];
        let body = build_request_body(
            "glm-5.1",
            &[Message::user("hi")],
            &tools,
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["tool_choice"]["type"], "function");
        assert_eq!(body["tool_choice"]["function"]["name"], "todowrite");
    }

    fn tool_schema_fixture() -> serde_json::Value {
        json!({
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
        })
    }

    #[test]
    fn chat_tools_send_strict_false_and_preserve_optional_fields() {
        let cfg = OpenAiCompatConfig::new("k", "https://api.openai.com/v1", "gpt-5");
        let tools = vec![ToolDef {
            name: "todo_write".into(),
            description: "d".into(),
            parameters: tool_schema_fixture(),
        }];
        let body = build_request_body(
            "gpt-5",
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        let function = &body["tools"][0]["function"];
        assert_eq!(function["strict"], json!(false));
        assert_eq!(function["parameters"]["required"], json!(["actions"]));
        assert_eq!(
            function["parameters"]["properties"]["actions"]["items"]["required"],
            json!([])
        );
    }

    #[test]
    fn chat_tools_omit_strict_for_moonshot() {
        let cfg = OpenAiCompatConfig::new("k", "https://api.moonshot.cn/v1", "kimi-k2");
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "d".into(),
            parameters: json!({ "type": "object" }),
        }];
        let body = build_request_body(
            "kimi-k2",
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert!(
            body["tools"][0]["function"].get("strict").is_none(),
            "Moonshot rejects the strict tool field"
        );
    }

    #[test]
    fn chat_strict_mode_override_is_honored() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://api.moonshot.cn/v1", "kimi-k2");
        let tools = vec![ToolDef {
            name: "read".into(),
            description: "d".into(),
            parameters: json!({ "type": "object" }),
        }];
        cfg.supports_strict_mode = Some(true);
        let body = build_request_body(
            "kimi-k2",
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["tools"][0]["function"]["strict"], json!(false));

        cfg.supports_strict_mode = Some(false);
        let body = build_request_body(
            "kimi-k2",
            &[Message::user("hi")],
            &tools,
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert!(body["tools"][0]["function"].get("strict").is_none());
    }

    #[test]
    fn official_deepseek_v4_omits_unsupported_tool_choice() {
        let cfg = OpenAiCompatConfig::new("k", "https://api.deepseek.com/v1", "deepseek-v4-flash");
        let opts = ChatOptions {
            tool_choice: ToolChoice::Specific("todowrite".into()),
            ..Default::default()
        };
        let body = build_request_body(
            "deepseek-v4-flash",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert!(
            body.get("tool_choice").is_none(),
            "official DeepSeek V4 still receives the eager reminder, but not its rejected control parameter"
        );
    }

    #[test]
    fn current_deepseek_flash_id_uses_the_v4_protocol() {
        // `deepseek-flash` is the current official Flash ID (V4.1) and inherits
        // the V4 family constraints even though its name lacks the `v4` segment.
        assert!(!supports_tool_choice("deepseek-flash"));
        assert!(!supports_tool_choice("DeepSeek_Flash"));
        assert!(reason_effort_applicable("deepseek-flash"));

        let cfg = OpenAiCompatConfig::new("k", "https://api.deepseek.com/v1", "deepseek-flash");
        let opts = ChatOptions {
            tool_choice: ToolChoice::Specific("todowrite".into()),
            ..Default::default()
        };
        let body = build_request_body(
            "deepseek-flash",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        );
        assert!(
            body.get("tool_choice").is_none(),
            "deepseek-flash must not receive the rejected tool_choice control parameter"
        );
    }

    #[test]
    fn proxied_deepseek_v4_omits_unsupported_tool_choice() {
        let cfg = OpenAiCompatConfig::new("k", "", "deepseek-v4-flash");
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            tool_choice: ToolChoice::Specific("todowrite".into()),
            ..Default::default()
        };
        let body = build_request_body(
            "deepseek-v4-flash",
            &[Message::user("重构运行时")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        );
        assert!(
            body.get("tool_choice").is_none(),
            "DeepSeek V4 thinking mode rejects forced tool_choice through proxy gateways too"
        );
    }

    #[test]
    fn body_options_mapped() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "deepseek-v4-flash");
        cfg.max_tokens = Some(100);
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            max_tokens: None,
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
        let body = build_request_body(
            "deepseek-v4-flash",
            &[Message::user("hi")],
            &tools,
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        );
        assert!(
            body.get("tool_choice").is_none(),
            "DeepSeek V4 keeps tools available but must not receive forced tool_choice"
        );
        assert!(
            body.get("temperature").is_none(),
            "temperature must be omitted when reasoning_effort rides the wire"
        );
        assert_eq!(body["max_tokens"].as_u64(), Some(100)); // cfg fallback
        assert_eq!(body["reasoning_effort"], "high"); // v4 applicable
        assert_eq!(body["tools"][0]["function"]["name"], "read");
    }

    #[test]
    fn reasoning_effort_max_reaches_wire() {
        // DeepSeek V4 accepts "max" beyond low/medium/high — the `/effort max` path.
        let cfg = OpenAiCompatConfig::new("k", "https://x", "deepseek-v4-flash");
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::Max),
            ..Default::default()
        };
        let body = build_request_body(
            "deepseek-v4-flash",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        );
        assert_eq!(body["reasoning_effort"], "max");
    }

    #[test]
    fn reasoning_effort_custom_level_reaches_wire_for_any_model() {
        // Per-model custom levels (config.toml / Ctrl+T) ride the wire regardless
        // of the model-name heuristic — a gateway that rejects the field self-heals.
        let cfg = OpenAiCompatConfig::new("k", "https://x", "my-custom-reasoner");
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::Custom("xhigh".into())),
            ..Default::default()
        };
        let body = build_request_body(
            "my-custom-reasoner",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["reasoning_effort"], "xhigh");
    }

    #[test]
    fn effort_control_applicable_honors_per_model_config() {
        assert!(
            effort_control_applicable("glm-5.1", None, Some("high"), None),
            "configured effort enables the control on any model"
        );
        let levels = ["low".into(), "xhigh".into()];
        assert!(effort_control_applicable(
            "glm-5.1",
            None,
            None,
            Some(levels.as_slice())
        ));
        assert!(effort_control_applicable("glm-5.1", Some(true), None, None));
        assert!(
            !effort_control_applicable("glm-5.1", None, None, None),
            "no config + unknown family → hidden"
        );
        assert!(effort_control_applicable("grok-4.6", None, None, None));
        assert!(effort_control_applicable(
            "deepseek-flash",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable("deepseek-chat", None, None, None));
        assert!(effort_control_applicable(
            "claude-sonnet-4-6",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable(
            "claude-opus-4-7",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable(
            "claude-5-sonnet",
            None,
            None,
            None
        ));
        assert!(!effort_control_applicable(
            "claude-3-5-sonnet",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable(
            "gemini-3-flash",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable(
            "gemini-2.5-pro",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable(
            "gemini-3.8-flash",
            None,
            None,
            None
        ));
        assert!(effort_control_applicable("gemini-4-pro", None, None, None));
        assert!(!effort_control_applicable(
            "gemini-2.0-flash",
            None,
            None,
            None
        ));
    }

    #[test]
    fn kimi_thinking_object_emitted_when_configured() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "kimi-k2");
        cfg.thinking_type = Some("enabled".into());
        cfg.thinking_keep = Some("all".into());
        let body = build_request_body(
            "kimi-k2",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["thinking"], json!({"type":"enabled","keep":"all"}));
    }

    #[test]
    fn no_thinking_object_when_unconfigured() {
        let cfg = OpenAiCompatConfig::new("k", "https://x", "kimi-k2");
        let body = build_request_body(
            "kimi-k2",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert!(
            body.get("thinking").is_none(),
            "omit thinking when unset (non-Kimi-safe)"
        );
    }

    #[test]
    fn thinking_budget_emits_budget_tokens_and_enabled_type() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "gemini-3.8-flash");
        cfg.thinking_budget = Some(16384);
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            ..Default::default()
        };
        let body = build_request_body(
            "gemini-3.8-flash",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(
            body["thinking"],
            json!({
                "type": "enabled",
                "budget_tokens": 16384
            })
        );
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn thinking_budget_is_clamped_without_expanding_max_tokens() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "gemini-3.8-flash");
        cfg.thinking_budget = Some(16384);
        cfg.max_tokens = Some(4096);
        let body = build_request_body(
            "gemini-3.8-flash",
            &[Message::user("hi")],
            &[],
            &ChatOptions::default(),
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(
            body["thinking"],
            json!({
                "type": "enabled",
                "budget_tokens": 3072
            })
        );
        // The output budget stays exactly the kernel/cfg value.
        assert_eq!(body["max_tokens"], 4096);
    }

    #[test]
    fn explicit_thinking_budget_omits_reasoning_effort() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "deepseek-chat");
        cfg.thinking_budget = Some(16384);
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            temperature: Some(0.5),
            ..Default::default()
        };
        let body = build_request_body(
            "deepseek-chat",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        );
        assert_eq!(
            body["thinking"],
            json!({
                "type": "enabled",
                "budget_tokens": 16384
            })
        );
        assert!(body.get("reasoning_effort").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn thinking_budget_suppressed_when_effort_off() {
        let mut cfg = OpenAiCompatConfig::new("k", "https://x", "gemini-3.8-flash");
        cfg.thinking_budget = Some(16384);
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::Off),
            ..Default::default()
        };
        let body = build_request_body(
            "gemini-3.8-flash",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(
            body["thinking"],
            json!({
                "type": "disabled"
            })
        );
        assert_eq!(body["reasoning_effort"], "none");
    }

    #[test]
    fn tool_choice_none_maps() {
        let cfg = OpenAiCompatConfig::new("k", "https://x", "glm");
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
            "glm",
            &[Message::user("hi")],
            &tools,
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["tool_choice"], "none");
    }

    #[test]
    fn tool_choice_none_omitted_when_tools_empty() {
        let cfg = OpenAiCompatConfig::new("k", "https://x", "glm");
        let opts = ChatOptions {
            tool_choice: ToolChoice::None,
            ..Default::default()
        };
        let body = build_request_body(
            "glm",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn prefix_is_append_only_across_turns() {
        let h1 = vec![Message::system("s"), Message::user("u1")];
        let mut h2 = h1.clone();
        h2.push(Message::assistant("a1", vec![]));
        let f1 = format_messages(&h1, ReasoningPolicy::Exclude, true, false);
        let f2 = format_messages(&h2, ReasoningPolicy::Exclude, true, false);
        for i in 0..f1.len() {
            assert_eq!(
                serde_json::to_string(&f1[i]).unwrap(),
                serde_json::to_string(&f2[i]).unwrap(),
                "shared prefix message {i} must serialize identically"
            );
        }
    }

    #[test]
    fn consecutive_user_messages_stay_separate_on_the_wire() {
        let out = format_messages(
            &[
                Message::synthetic_user("<system-reminder>\ndate\n</system-reminder>"),
                Message::user("the query"),
            ],
            ReasoningPolicy::Exclude,
            true,
            false,
        );
        assert_eq!(out.len(), 2, "must not coalesce consecutive users");
        assert_eq!(
            out[0]["content"],
            json!("<system-reminder>\ndate\n</system-reminder>")
        );
        assert_eq!(out[1]["content"], json!("the query"));
    }

    #[test]
    fn body_serialization_is_deterministic() {
        let cfg = OpenAiCompatConfig::new("k", "https://x", "deepseek-v4-flash");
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
            "deepseek-v4-flash",
            &msgs,
            &tools,
            &opts,
            &cfg,
            ReasoningPolicy::Include,
        ))
        .unwrap();
        for _ in 0..100 {
            let again = serde_json::to_string(&build_request_body(
                "deepseek-v4-flash",
                &msgs,
                &tools,
                &opts,
                &cfg,
                ReasoningPolicy::Include,
            ))
            .unwrap();
            assert_eq!(
                first, again,
                "request body serialization must be deterministic"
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
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"content":"Hel"}}]})).as_bytes()));
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"content":"lo"}}]})).as_bytes()));
        ev.extend(d.feed(line(json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2}})).as_bytes()));
        ev.extend(d.feed(b"data: [DONE]\n"));
        assert!(matches!(&ev[0], StreamEvent::TextDelta(s) if s == "Hel"));
        assert!(matches!(&ev[1], StreamEvent::TextDelta(s) if s == "lo"));
        let usage = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::Usage(u) = e {
                    Some(*u)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(usage.prompt, 5);
        assert_eq!(usage.completion, 2);
        assert!(matches!(
            ev.last().unwrap(),
            StreamEvent::Done { truncated: false }
        ));
    }

    #[test]
    fn sse_delta_content_parts_array_emits_text() {
        let mut d = SseDecoder::new();
        let ev = d.feed(
            line(json!({
                "choices": [{
                    "delta": {
                        "content": [{"type": "text", "text": "修复登录"}]
                    }
                }]
            }))
            .as_bytes(),
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "修复登录")),
            "array-shaped delta.content must become TextDelta; got {:?}",
            kinds(&ev)
        );
    }

    #[test]
    fn temperature_omitted_when_reasoning_effort_on_wire() {
        let cfg = OpenAiCompatConfig::new("k", "https://x", "gpt-4o");
        let opts = ChatOptions {
            temperature: Some(0.2),
            reasoning_effort: Some(ReasoningEffort::Low),
            ..Default::default()
        };
        let body = build_request_body(
            "gpt-4o",
            &[Message::user("hi")],
            &[],
            &opts,
            &cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(body["reasoning_effort"], "low");
        assert!(
            body.get("temperature").is_none(),
            "sampling must stay off when reasoning_effort is set: {body}"
        );
    }

    #[test]
    fn sse_message_content_without_delta_emits_text() {
        let mut d = SseDecoder::new();
        let ev = d.feed(
            line(json!({
                "choices": [{
                    "message": {"role": "assistant", "content": "修复登录错误"},
                    "finish_reason": "stop"
                }]
            }))
            .as_bytes(),
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "修复登录错误")),
            "tool-less Chat Completions chunks that only set message.content must become TextDelta; got {:?}",
            kinds(&ev)
        );
    }

    /// 回归：MiniMax 等上游在 `[DONE]` 前补发一条 `object=chat.completion` 的完整快照，
    /// 其 `message.content` 是全部 delta 拼接后的全文。已从 delta 流出过正文时，快照必须丢弃，
    /// 不得再追加一遍（否则正文整体翻倍）。
    #[test]
    fn minimax_final_snapshot_does_not_duplicate_text() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {
                        "content": "Hi! How can I help you today", "role": "assistant",
                        "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "finish_reason": "stop", "delta": {
                        "content": "?", "role": "assistant",
                        "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        // 终态快照：全量 message（正文 + 思考都是全文）
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {
                        "content": "Hi! How can I help you today?", "role": "assistant",
                        "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(d.feed(b"data: [DONE]\n"));

        let text: String = ev
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            text,
            "Hi! How can I help you today?",
            "final snapshot must not be appended after delta text; got {:?}",
            kinds(&ev)
        );
    }

    /// 回归：快照里的全量 `reasoning_content` 也不得在思考通道重复追加；
    /// 且每帧的 `name` / `audio_content` 信封字段不得累加进 `extra_fields`。
    #[test]
    fn minimax_final_snapshot_does_not_duplicate_reasoning_or_pollute_extra() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {
                        "reasoning_content": "We need answer", "role": "assistant",
                        "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {
                        "reasoning_content": " in Chinese.", "role": "assistant",
                        "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(
                line(json!({
                    "object": "chat.completion",
                    "choices": [{"index": 0, "finish_reason": "stop", "message": {
                        "content": "我正在检查端口。",
                        "reasoning_content": "We need answer in Chinese.",
                        "role": "assistant", "name": "MiniMax AI", "audio_content": ""
                    }}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(d.feed(b"data: [DONE]\n"));

        let reasoning: String = ev
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Reasoning(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            reasoning,
            "We need answer in Chinese.",
            "final snapshot reasoning must not be appended after delta reasoning; got {:?}",
            kinds(&ev)
        );

        // 正文只来自快照（delta 无正文）→ 作为兜底被接收一次。
        let text: String = ev
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "我正在检查端口。");

        // 信封字段不得进 extra_fields。
        let extra = ev.iter().find_map(|e| match e {
            StreamEvent::ReasoningItem { raw_item, .. } => raw_item.as_ref(),
            _ => None,
        });
        if let Some(raw) = extra {
            let fields = raw.get("extra_fields");
            assert!(
                fields.is_none()
                    || !fields
                        .unwrap()
                        .as_object()
                        .map(|m| m.contains_key("name") || m.contains_key("audio_content"))
                        .unwrap_or(false),
                "envelope fields (name/audio_content) must not leak into extra_fields: {raw}"
            );
        }
    }

    #[test]
    fn sse_message_content_parts_array_emits_text() {
        let mut d = SseDecoder::new();
        let ev = d.feed(
            line(json!({
                "choices": [{
                    "message": {
                        "content": [{"type": "text", "text": "Fix login"}]
                    },
                    "finish_reason": "stop"
                }]
            }))
            .as_bytes(),
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(s) if s == "Fix login")),
            "array-shaped message.content must be flattened; got {:?}",
            kinds(&ev)
        );
    }

    #[test]
    fn sse_malformed_data_line_surfaces_malformed_not_silent_drop() {
        // A non-empty, non-[DONE] `data:` payload that is not valid JSON is garbage
        // from the gateway. It must surface StreamEvent::Malformed (so the kernel can
        // retry it with a "格式异常" notice) rather than being silently dropped.
        let mut d = SseDecoder::new();
        let ev = d.feed(b"data: this is not json at all\n");
        assert!(
            ev.iter().any(|e| matches!(e, StreamEvent::Malformed)),
            "an unparseable data: line must surface StreamEvent::Malformed; got {:?}",
            kinds(&ev)
        );

        // Keepalive comments, blank lines, and empty `data:` payloads are normal SSE
        // noise — they must NOT be flagged malformed.
        let mut d2 = SseDecoder::new();
        let noise = d2.feed(b": keepalive ping\n\ndata: \n");
        assert!(
            !noise.iter().any(|e| matches!(e, StreamEvent::Malformed)),
            "comments / blank / empty-data lines must NOT be malformed; got {:?}",
            kinds(&noise)
        );
    }

    #[test]
    fn sse_tool_call_assembled_from_fragments() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read","arguments":"{\"pa"}}]}}]})).as_bytes()));
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a\"}"}}]}}]})).as_bytes()));
        ev.extend(
            d.feed(line(json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})).as_bytes()),
        );
        assert_eq!(
            ev.iter()
                .filter(|e| matches!(e, StreamEvent::ToolCall(_)))
                .count(),
            1,
            "exactly one whole tool call, no partials"
        );
        let tc = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::ToolCall(t) = e {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(tc.id, "c1");
        assert_eq!(tc.name, "read");
        assert_eq!(tc.arguments, "{\"path\":\"a\"}");
    }

    #[test]
    fn sse_empty_string_finish_reason_does_not_drop_tool_calls() {
        // SenseNova's free `deepseek-v4-flash` sends `"finish_reason":""` (EMPTY
        // STRING, not null) on EVERY streaming chunk — reasoning AND tool_call
        // fragments — and only the real `"tool_calls"` on the final chunk
        // (captured from the live wire 2026-07-20). Setting `seen_finish` on the
        // empty string made the decoder discard every later tool_call delta
        // (the `if self.seen_finish { return }` guard), so a real web_search
        // call vanished and the model showed "0 工具".
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        // reasoning chunk carrying finish_reason:"" — must NOT arm seen_finish
        ev.extend(d.feed(line(json!({"choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"searching"},"finish_reason":""}]})).as_bytes()));
        // tool_call fragments, each ALSO carrying finish_reason:""
        ev.extend(d.feed(line(json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_915","function":{"name":"web_search","arguments":""}}]},"finish_reason":""}]})).as_bytes()));
        ev.extend(d.feed(line(json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\":\"bj\"}"}}]},"finish_reason":""}]})).as_bytes()));
        // real terminal chunk
        ev.extend(d.feed(line(json!({"choices":[{"index":0,"delta":{"content":""},"finish_reason":"tool_calls"}]})).as_bytes()));
        let calls: Vec<_> = ev
            .iter()
            .filter_map(|e| {
                if let StreamEvent::ToolCall(t) = e {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            calls.len(),
            1,
            "empty-string finish_reason must not drop the tool call: {ev:?}"
        );
        assert_eq!(calls[0].name, "web_search");
        assert_eq!(calls[0].arguments, "{\"query\":\"bj\"}");
    }

    #[test]
    fn sse_tool_call_flushed_at_done_without_a_nonempty_finish_reason() {
        // Defensive companion to the test above: a gateway that reports ONLY
        // `finish_reason:""` (never a real non-empty reason) and terminates with
        // `data: [DONE]` must still get its accumulated tool call flushed. Since
        // "" is (correctly) non-terminal, the flush now has to happen at [DONE]
        // — which mirrors the stream-EOF `finish()` path.
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line(json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"web_search","arguments":"{\"q\":\"x\"}"}}]},"finish_reason":""}]})).as_bytes()));
        ev.extend(d.feed(b"data: [DONE]\n"));
        let calls: Vec<_> = ev
            .iter()
            .filter_map(|e| {
                if let StreamEvent::ToolCall(t) = e {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            calls.len(),
            1,
            "tool call must be flushed at [DONE] even without a non-empty finish_reason: {ev:?}"
        );
        assert_eq!(calls[0].name, "web_search");
        assert_eq!(calls[0].arguments, "{\"q\":\"x\"}");
        assert!(
            ev.iter().any(|e| matches!(e, StreamEvent::Done { .. })),
            "Done must still be emitted at [DONE]: {ev:?}"
        );
    }

    #[test]
    fn sse_multi_index_tool_calls() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(json!({"choices":[{"delta":{"tool_calls":[
                    {"index":0,"id":"c0","function":{"name":"a","arguments":"{}"}},
                    {"index":1,"id":"c1","function":{"name":"b","arguments":"{}"}}
                ]}}]}))
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(line(json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})).as_bytes()),
        );
        let calls: Vec<_> = ev
            .iter()
            .filter_map(|e| {
                if let StreamEvent::ToolCall(t) = e {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].name, "a");
        assert_eq!(calls[1].name, "b");
    }

    #[test]
    fn sse_byte_split_robust_and_utf8_safe() {
        let payload = format!(
            "{}{}",
            line(json!({"choices":[{"delta":{"content":"héllo世界"}}]})),
            "data: [DONE]\n"
        );
        let mut d1 = SseDecoder::new();
        let whole = d1.feed(payload.as_bytes());
        let mut d2 = SseDecoder::new();
        let mut split = Vec::new();
        for b in payload.as_bytes() {
            split.extend(d2.feed(&[*b]));
        }
        assert_eq!(format!("{:?}", whole), format!("{:?}", split));
        assert!(matches!(&whole[0], StreamEvent::TextDelta(s) if s == "héllo世界"));
    }

    #[test]
    fn sse_length_sets_truncated() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(json!({"choices":[{"delta":{"content":"x"},"finish_reason":"length"}]}))
                    .as_bytes(),
            ),
        );
        ev.extend(d.feed(b"data: [DONE]\n"));
        assert!(matches!(
            ev.last().unwrap(),
            StreamEvent::Done { truncated: true }
        ));
    }

    #[test]
    fn sse_record_replay_fixture() {
        let fixture = [
            json!({"choices":[{"delta":{"role":"assistant","content":""}}]}),
            json!({"choices":[{"delta":{"reasoning_content":"think"}}]}),
            json!({"choices":[{"delta":{"content":"Hi "}}]}),
            json!({"choices":[{"delta":{"content":"there"}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"now","arguments":"{}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":4,"prompt_cache_hit_tokens":8}}),
        ];
        let mut sse = String::new();
        for v in &fixture {
            sse.push_str(&line(v.clone()));
        }
        sse.push_str("data: [DONE]\n");

        let mut d = SseDecoder::new();
        let ev = d.feed(sse.as_bytes());
        // The tool_calls delta chunk now also emits a streaming `tooldelta` fragment
        // (live display) BEFORE the whole `tool` call is emitted at finish_reason.
        assert_eq!(
            kinds(&ev),
            vec![
                "reason",
                "text",
                "text",
                "tooldelta",
                "tool",
                "usage",
                "done"
            ]
        );
        let usage = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::Usage(u) = e {
                    Some(*u)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(usage.cached, 8);
    }

    #[test]
    fn streaming_tool_call_emits_deltas_then_whole_call() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        // id+name arrive first, then arguments stream across two chunks.
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"search","arguments":"{\"q\":"}}]}}]})).as_bytes()));
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"hi\"}"}}]}}]})).as_bytes()));
        ev.extend(
            d.feed(line(json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})).as_bytes()),
        );

        // Streaming fragments (live display): id/name on the first, args chunks on both.
        let deltas: Vec<(u32, Option<String>, Option<String>, String)> = ev
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments,
                } => Some((*index, id.clone(), name.clone(), arguments.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(deltas.len(), 2);
        assert_eq!(
            deltas[0],
            (
                0,
                Some("c1".into()),
                Some("search".into()),
                "{\"q\":".into()
            )
        );
        assert_eq!(deltas[1], (0, None, None, "\"hi\"}".into()));

        // The WHOLE call (execution) is emitted once at finish, args reassembled.
        let whole: Vec<_> = ev
            .iter()
            .filter_map(|e| {
                if let StreamEvent::ToolCall(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].id, "c1");
        assert_eq!(whole[0].name, "search");
        assert_eq!(whole[0].arguments, "{\"q\":\"hi\"}");
    }

    #[test]
    fn usage_cache_field_fallback_glm() {
        let mut d = SseDecoder::new();
        let ev = d.feed(
            format!(
                "{}{}",
                line(json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1,"cached_tokens":2}})),
                "data: [DONE]\n"
            )
            .as_bytes(),
        );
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
        assert_eq!(u.cached, 2);
    }

    #[test]
    fn sse_emits_provider_response_id_once() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(line(json!({"id":"resp_xyz","choices":[{"delta":{"content":"a"}}]})).as_bytes()),
        );
        // same id repeats on later chunks — must NOT re-emit.
        ev.extend(
            d.feed(line(json!({"id":"resp_xyz","choices":[{"delta":{"content":"b"}}]})).as_bytes()),
        );
        let ids: Vec<String> = ev
            .iter()
            .filter_map(|e| {
                if let StreamEvent::ResponseId(id) = e {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            ids,
            vec!["resp_xyz".to_string()],
            "response id emitted exactly once, with value"
        );
    }

    #[test]
    fn sse_emits_provider_response_model_once() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(
            d.feed(
                line(json!({
                    "id":"resp_xyz",
                    "model":"deepseek-v4-flash",
                    "choices":[{"delta":{"content":"a"}}]
                }))
                .as_bytes(),
            ),
        );
        ev.extend(
            d.feed(
                line(json!({
                    "id":"resp_xyz",
                    "model":"deepseek-v4-flash",
                    "choices":[{"delta":{"content":"b"}}]
                }))
                .as_bytes(),
            ),
        );
        let models: Vec<String> = ev
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ResponseModel(model) => Some(model.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(models, vec!["deepseek-v4-flash"]);
    }

    #[test]
    fn sse_mid_stream_error_chunk_surfaces_code_and_reason() {
        let mut d = SseDecoder::new();
        let ev = d.feed(
            line(json!({"error":{"message":"the model is overloaded","type":"server_error","code":"overloaded"}}))
                .as_bytes(),
        );
        let err = ev
            .iter()
            .find_map(|e| {
                if let StreamEvent::Error(e) = e {
                    Some(e.clone())
                } else {
                    None
                }
            })
            .expect("a mid-stream error chunk must surface a StreamEvent::Error");
        assert!(
            err.message.contains("server_error"),
            "must carry error type: {}",
            err.message
        );
        assert!(
            err.message.contains("overloaded"),
            "must carry error code: {}",
            err.message
        );
        assert!(
            err.message.contains("the model is overloaded"),
            "must carry reason: {}",
            err.message
        );
        assert!(!err.retryable, "mid-stream errors are non-retryable");
        assert_eq!(
            err.code.as_deref(),
            Some("overloaded"),
            "structured code on mid-stream error"
        );
    }

    #[test]
    fn error_obj_and_code_extract_type_code_reason() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"message":"The model `x` does not exist","type":"invalid_request_error","code":"model_not_found"}"#,
        )
        .unwrap();
        let formatted = extract_error_detail(&v.to_string());
        assert!(formatted.contains("invalid_request_error"), "{formatted}");
        assert!(formatted.contains("model_not_found"), "{formatted}");
        assert!(formatted.contains("does not exist"), "{formatted}");
        assert_eq!(provider_error_code(&v).as_deref(), Some("model_not_found"));
        // missing `code` falls back to `type`; numeric code normalizes to a string.
        let v2: serde_json::Value =
            serde_json::from_str(r#"{"message":"x","type":"server_error"}"#).unwrap();
        assert_eq!(provider_error_code(&v2).as_deref(), Some("server_error"));
        let v3: serde_json::Value = serde_json::from_str(r#"{"message":"x","code":429}"#).unwrap();
        assert_eq!(provider_error_code(&v3).as_deref(), Some("429"));
    }

    #[test]
    fn extract_error_detail_covers_all_envelope_shapes() {
        // OpenAI / Anthropic `{"error":{...}}` → tagged "[type/code] message".
        let openai = extract_error_detail(
            r#"{"error":{"message":"boom","type":"rate_limit","code":"429"}}"#,
        );
        assert!(
            openai.contains("boom") && openai.contains("rate_limit"),
            "{openai}"
        );
        // FastAPI / JeikCode `{"detail":{"message":...}}`.
        assert_eq!(
            extract_error_detail(r#"{"detail":{"code":"X","message":"请升级"}}"#),
            "[X] 请升级"
        );
        // FastAPI `{"detail":"..."}` string form.
        assert_eq!(extract_error_detail(r#"{"detail":"nope"}"#), "nope");
        // GLM-style TOP-LEVEL `{"code","message"}` keeps both fields so callers can
        // distinguish auth, quota, and concurrency failures that share one HTTP status.
        assert_eq!(
            extract_error_detail(r#"{"code":"1113","message":"余额不足或无可用资源包,请充值。"}"#),
            "[1113] 余额不足或无可用资源包,请充值。"
        );
        // Non-JSON / unknown shape → raw body (truncated).
        assert_eq!(extract_error_detail("plain text error"), "plain text error");
        assert_eq!(
            provider_error_code(&json!({
                "detail": {
                    "code": "jeikcode_session_concurrency_conflict",
                    "message": "busy"
                }
            })),
            Some("jeikcode_session_concurrency_conflict".into())
        );
    }

    #[test]
    fn friendly_http_error_wraps_billing_and_auth_codes() {
        // Shared across provider protocols; lives in the parent `provider` module.
        use super::super::friendly_http_error;
        // The headline comes from the i18n catalog, so assert the WRAPPING contract
        // instead of a fixed language: `{headline} (HTTP <code>)` with the raw
        // upstream detail dropped (it is redundant next to the headline).
        // Pinning a literal translation here made this test fail whenever the
        // active locale was not the one the assertion was written in.
        let balance = jeikcode_config::i18n::format_agent_status_insufficient_balance();
        assert_eq!(
            friendly_http_error(402, "Insufficient Balance"),
            format!("{balance} (HTTP 402)")
        );
        assert!(
            !friendly_http_error(402, "Insufficient Balance").contains("Insufficient Balance"),
            "raw upstream detail must be folded away"
        );
        // 401 is auth. Headline from the catalog, code preserved.
        let unauthorized = jeikcode_config::i18n::format_agent_status_unauthorized();
        assert_eq!(
            friendly_http_error(401, " nope "),
            format!("{unauthorized} (HTTP 401)")
        );
        assert!(!unauthorized.is_empty());
        // 403 is NOT necessarily auth: JeikCode also uses it for session-concurrency
        // conflicts. Preserve the structured reason instead of inventing an API-key error.
        assert_eq!(
            friendly_http_error(
                403,
                "[jeikcode_session_concurrency_conflict/403] 该模型不支持多窗口同时发起请求"
            ),
            "HTTP 403: [jeikcode_session_concurrency_conflict/403] 该模型不支持多窗口同时发起请求"
        );
        // 429 is NOT wrapped (kernel rate-limit path owns it — must keep the
        // literal `HTTP 429: ` prefix so `rate_limit_server_message` can strip it).
        assert_eq!(friendly_http_error(429, "slow down"), "HTTP 429: slow down");
        // Unknown/other codes keep the original shape (detail is the only signal).
        assert_eq!(friendly_http_error(500, "boom"), "HTTP 500: boom");
    }

    #[test]
    fn sse_finish_without_done_flushes() {
        let mut d = SseDecoder::new();
        let mut ev = d.feed(line(json!({"choices":[{"delta":{"content":"x"}}]})).as_bytes());
        // no [DONE]; the network loop calls finish() on EOF
        ev.extend(d.finish());
        assert!(matches!(
            ev.last().unwrap(),
            StreamEvent::Done { truncated: false }
        ));
    }

    #[test]
    fn sse_degenerate_stream_after_finish_reason() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"content":"ok"}}]})).as_bytes()));
        ev.extend(
            d.feed(line(json!({"choices":[{"delta":{},"finish_reason":"stop"}]})).as_bytes()),
        );
        assert!(!d.done);

        // This tool call delta chunk arrives after finish_reason.
        // It must trigger early termination:
        ev.extend(d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"x"}}]}}]})).as_bytes()));
        assert!(d.done);
        assert_eq!(kinds(&ev), vec!["text", "done"]);

        // Any further feed calls should produce nothing because the decoder is done.
        let further = d.feed(line(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"y"}}]}}]})).as_bytes());
        assert!(further.is_empty());
    }

    #[test]
    fn sse_degenerate_stream_exceeding_hard_limit() {
        let mut d = SseDecoder::new();
        let mut ev = Vec::new();
        // Send a tool call delta 20000 times.
        // On the 20001-th time, it should terminate.
        let delta_chunk = line(
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"w","arguments":"x"}}]}}]}),
        );
        let delta_bytes = delta_chunk.as_bytes();
        for _ in 0..20000 {
            ev.extend(d.feed(delta_bytes));
            if d.done {
                break;
            }
        }
        // At this point, tool_call_delta_count should be exactly 20000. It hasn't terminated yet.
        assert!(!d.done);

        // The 20001-st chunk should trigger early termination.
        ev.extend(d.feed(delta_bytes));
        assert!(d.done);
        assert!(matches!(ev.last().unwrap(), StreamEvent::Done { .. }));
    }

    // ---- mid-stream re-open (v1 parity: retry a body that dies before any event) ----

    /// Fully consume one HTTP request (headers + Content-Length body) so the
    /// client's `send()` always completes — otherwise an unread body can surface
    /// as an OPEN error and mask the mid-stream behaviour under test.
    fn read_http_request(s: &mut std::net::TcpStream) {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = match s.read(&mut tmp) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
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
                        Ok(n) => remaining = remaining.saturating_sub(n),
                    }
                }
                return;
            }
        }
    }

    /// 中流断连后由**内核**统一重试：适配器只发一次流，并把失败标记为
    /// `resumable`（可续写），不再自己偷偷重开。
    #[tokio::test]
    async fn midstream_eof_before_any_event_surfaces_a_resumable_error() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            read_http_request(&mut s1);
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);
        });

        let cfg = OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}"), "glm-test");
        let provider = OpenAiCompatProvider::new(cfg).unwrap();

        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("open should succeed");
        let events: Vec<StreamEvent> = stream.collect().await;

        let err = events
            .iter()
            .find_map(|e| match e {
                StreamEvent::Error(err) => Some(err),
                _ => None,
            })
            .expect("a mid-stream drop must surface as an error");
        assert!(
            err.resumable && !err.retryable,
            "the kernel owns the retry; the adapter must mark it resumable: {err:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(_))),
            "nothing was delivered before the drop: {events:?}"
        );

        let _ = handle.join();
    }

    #[tokio::test]
    async fn midstream_eof_after_an_event_surfaces_error_without_retry() {
        use std::io::Write;
        use std::net::TcpListener;

        // Once a delta has reached the consumer, a mid-stream EOF must NOT re-open
        // (that would duplicate output) — it surfaces verbatim. The mock serves a
        // single chunk carrying one content delta, then drops before the chunked
        // terminator. The provider serves ONLY this one connection.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            read_http_request(&mut s);
            let payload = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n";
            s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .unwrap();
            // One complete chunk (delivers the delta), then abrupt close before the
            // `0\r\n\r\n` terminator → mid-stream EOF after an event was emitted.
            s.write_all(format!("{:x}\r\n{payload}\r\n", payload.len()).as_bytes())
                .unwrap();
            s.flush().unwrap();
            drop(s);
        });

        let cfg = OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}"), "glm-test");
        let provider = OpenAiCompatProvider::new(cfg).unwrap();

        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("open should succeed");
        let events: Vec<StreamEvent> = stream.collect().await;

        let text: String = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            text, "x",
            "the one delivered delta must appear exactly once: {events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, StreamEvent::Error(_))),
            "a post-emit mid-stream EOF must surface an error: {events:?}"
        );

        let _ = handle.join();
    }

    // ---- gateway identity headers (session affinity + product UA) ----

    /// Capture the raw request head (everything before the blank line) so a test can
    /// assert on outbound headers, then drain the declared body so the client's
    /// `send()` resolves cleanly.
    fn capture_request_head(s: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = match s.read(&mut tmp) {
                Ok(0) | Err(_) => return String::from_utf8_lossy(&buf).into_owned(),
                Ok(n) => n,
            };
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                let clen = head
                    .to_lowercase()
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length:")
                            .map(|v| v.trim().to_string())
                    })
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let mut remaining = clen.saturating_sub(buf.len() - (pos + 4));
                while remaining > 0 {
                    match s.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => remaining = remaining.saturating_sub(n),
                    }
                }
                return head;
            }
        }
    }

    /// Spin up a one-shot mock gateway that captures the first request's head and
    /// answers with a complete SSE body. Returns (port, captured-head handle, join handle).
    fn spawn_capture_gateway() -> (
        u16,
        std::sync::Arc<std::sync::Mutex<String>>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let cap = captured.clone();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            *cap.lock().unwrap() = capture_request_head(&mut s);
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            s.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}")
                    .as_bytes(),
            )
            .unwrap();
            s.flush().unwrap();
            drop(s);
        });
        (port, captured, handle)
    }

    #[tokio::test]
    async fn forwards_session_id_and_product_ua_headers() {
        let (port, captured, handle) = spawn_capture_gateway();

        let mut cfg = OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}"), "glm-test");
        cfg.user_agent = Some("jeikcode/9.9.9".to_string());
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        provider.bind_session_id("sess-abc-123");
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("open should succeed");
        let _: Vec<StreamEvent> = stream.collect().await;
        let _ = handle.join();

        let head = captured.lock().unwrap().to_lowercase();
        assert!(
            head.contains("x-jeikcode-session-id: sess-abc-123"),
            "product session-affinity header must be forwarded: {head}"
        );
        assert!(
            head.contains("x-session-id: sess-abc-123"),
            "gateway cache-affinity header must be forwarded: {head}"
        );
        assert!(
            head.contains("user-agent: jeikcode/9.9.9"),
            "product UA must be sent, not the reqwest default: {head}"
        );
    }

    #[tokio::test]
    async fn omits_session_header_when_unset_but_keeps_ua() {
        let (port, captured, handle) = spawn_capture_gateway();

        // No bind_session_id ⇒ unset ⇒ header omitted; UA falls back to the bare default.
        let cfg = OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}"), "glm-test");
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("open should succeed");
        let _: Vec<StreamEvent> = stream.collect().await;
        let _ = handle.join();

        let head = captured.lock().unwrap().to_lowercase();
        assert!(
            !head.contains("x-jeikcode-session-id"),
            "no session id ⇒ product affinity header must be omitted: {head}"
        );
        assert!(
            !head.contains("x-session-id"),
            "no session id ⇒ gateway header must be omitted: {head}"
        );
        assert!(
            !head.contains("x-jeikcode-session-id"),
            "no session id ⇒ legacy jeikcode header must stay omitted: {head}"
        );
        assert!(
            head.contains("user-agent: jeikcode"),
            "UA fallback must still be present: {head}"
        );
    }

    // ---- reasoning_effort 400 self-heal (b2) ----

    #[test]
    fn is_reasoning_effort_rejection_matches_only_the_field_400() {
        let mk = |code: u16, msg: &str| ProviderError {
            retryable: false,
            resumable: false,
            message: msg.into(),
            http_status: Some(code),
            code: None,
            retry_after_secs: None,
        };
        // Real SenseNova shape.
        assert!(is_reasoning_effort_rejection(&mk(
            400,
            "HTTP 400: field ReasoningEffort invalid, should be one of: low, medium, high, xhigh, none"
        )));
        // snake_case variant.
        assert!(is_reasoning_effort_rejection(&mk(
            400,
            "HTTP 400: reasoning_effort not supported"
        )));
        // Unrelated 400 must NOT be misrouted into the effort-strip path.
        assert!(!is_reasoning_effort_rejection(&mk(
            400,
            "HTTP 400: invalid api key"
        )));
        // Right text but not a 400 (e.g. a 500 that echoes the field) must not match.
        assert!(!is_reasoning_effort_rejection(&mk(
            500,
            "reasoning_effort invalid"
        )));
    }

    /// Read a full HTTP request (headers + Content-Length body) and return it as
    /// a string so a stub can assert what the client sent.
    fn read_req_full(s: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = match s.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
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
                break;
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    }

    #[tokio::test]
    async fn reasoning_effort_400_disables_it_for_session_then_succeeds() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies_w = bodies.clone();

        let handle = std::thread::spawn(move || {
            // #1: request carries reasoning_effort → gateway 400s rejecting it.
            let (mut s1, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s1));
            let err = r#"{"error":{"message":"field ReasoningEffort invalid, should be one of: low, medium, high, xhigh, none","type":"invalid_request_error","code":"3"}}"#;
            s1.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err.len(), err)
                    .as_bytes(),
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);

            // #2: after self-heal the retry must NOT carry reasoning_effort → 200.
            let (mut s2, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}")
                    .as_bytes(),
            )
            .unwrap();
            s2.flush().unwrap();
            drop(s2);
        });

        let cfg =
            OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}"), "deepseek-v4-flash");
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::Max),
            ..Default::default()
        };

        // Call 1: 400 → actionable error, effort flagged for the session.
        let err = provider
            .chat_stream(&[Message::user("hi")], &[], &opts)
            .await
            .err()
            .expect("first open should fail on the effort 400");
        assert!(
            err.message.contains("强度")
                || err
                    .message
                    .to_ascii_lowercase()
                    .contains("reasoning_effort"),
            "must surface the actionable effort message, got: {}",
            err.message
        );
        assert!(
            !err.message.contains("field ReasoningEffort invalid"),
            "raw gateway text must be replaced: {}",
            err.message
        );

        // Call 2: SAME Max options → effort stripped up front → 200 succeeds.
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &opts)
            .await
            .expect("second open should succeed after self-heal");
        let events: Vec<StreamEvent> = stream.collect().await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok")),
            "self-healed turn must deliver the response: {events:?}"
        );

        let _ = handle.join();
        let bodies = bodies.lock().unwrap();
        assert!(
            bodies[0].contains("reasoning_effort"),
            "1st request should carry reasoning_effort: {}",
            bodies[0]
        );
        assert!(
            !bodies[1].contains("reasoning_effort"),
            "2nd request must have effort stripped after the 400: {}",
            bodies[1]
        );
    }

    #[tokio::test]
    async fn off_reasoning_effort_400_probes_allowed_enum_and_caches_wire_value() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies_w = bodies.clone();
        let handle = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s1));
            let err = r#"{"error":{"message":"Invalid option: expected one of \"off\"|\"low\"|\"medium\"|\"high\"|\"xhigh\"|\"max\"","type":"invalid_request_error"}}"#;
            s1.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err.len(), err)
                    .as_bytes(),
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}")
                    .as_bytes(),
            )
            .unwrap();
            s2.flush().unwrap();
            drop(s2);
        });

        let cfg = OpenAiCompatConfig::new(
            "k",
            format!("http://127.0.0.1:{port}"),
            "deepseek/deepseek-v4.1-flash",
        );
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let opts = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::Off),
            ..Default::default()
        };
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &opts)
            .await
            .expect("off 400 should be learned and retried internally");
        let events: Vec<StreamEvent> = stream.collect().await;
        assert!(events
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok")));
        let _ = handle.join();
        let bodies = bodies.lock().unwrap();
        assert!(
            bodies[0].contains("\"reasoning_effort\":\"none\""),
            "{}",
            bodies[0]
        );
        assert!(
            bodies[1].contains("\"reasoning_effort\":\"off\""),
            "{}",
            bodies[1]
        );
        assert_eq!(
            crate::provider::load_off_wire_override(&provider.provider_scope()).as_deref(),
            Some("off")
        );
    }

    #[tokio::test]
    async fn history_reasoning_400_retries_without_history_and_persists_exclude() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies_w = bodies.clone();
        let handle = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s1));
            let err = r#"{"error":{"message":"messages[1].reasoning_content: Extra inputs are not permitted","type":"invalid_request_error"}}"#;
            s1.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err.len(), err)
                    .as_bytes(),
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}")
                    .as_bytes(),
            )
            .unwrap();
            s2.flush().unwrap();
            drop(s2);
        });

        let cfg = OpenAiCompatConfig::new(
            "k",
            format!("http://127.0.0.1:{port}"),
            "deepseek/deepseek-v4.1-flash",
        );
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let mut assistant = Message::assistant("answer", vec![]);
        assistant.reasoning = Some("hidden historical reasoning".into());
        let messages = vec![Message::user("hi"), assistant];
        let stream = provider
            .chat_stream(&messages, &[], &ChatOptions::default())
            .await
            .expect("history-rejection 400 should be learned and retried internally");
        let events: Vec<StreamEvent> = stream.collect().await;
        assert!(events
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok")));
        let _ = handle.join();
        let bodies = bodies.lock().unwrap();
        assert!(
            bodies[0].contains("reasoning_content"),
            "first request should echo historical reasoning: {}",
            bodies[0]
        );
        assert!(
            !bodies[1].contains("reasoning_content"),
            "retry must omit reasoning_content: {}",
            bodies[1]
        );
        assert_eq!(
            crate::provider::load_history_echo_override(&provider.provider_scope()),
            Some(ReasoningPolicy::Exclude)
        );
        assert!(
            provider.excludes_reasoning_history(),
            "kernel estimator must observe the probe-learned history_echo=exclude"
        );
        // Clean the probe-learned capability so parallel/real config stays tidy.
        crate::provider::update_reasoning_compat_profile(&provider.provider_scope(), |p| {
            p.history_echo = None;
        });
    }

    #[tokio::test]
    async fn missing_assistant_reasoning_field_400_retries_with_placeholder_and_persists() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::<String>::new()));
        let bodies_w = bodies.clone();
        let handle = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s1));
            let err = r#"{"error":{"message":"messages[1].reasoning_content: Field required","type":"invalid_request_error"}}"#;
            s1.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err.len(), err)
                    .as_bytes(),
            )
            .unwrap();
            s1.flush().unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            bodies_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}")
                    .as_bytes(),
            )
            .unwrap();
            s2.flush().unwrap();
            drop(s2);
        });

        let cfg = OpenAiCompatConfig::new(
            "k",
            format!("http://127.0.0.1:{port}"),
            "deepseek/deepseek-v4.1-flash",
        );
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let messages = vec![
            Message::user("hi"),
            Message::assistant("answer without reasoning", vec![]),
        ];
        let stream = provider
            .chat_stream(&messages, &[], &ChatOptions::default())
            .await
            .expect("missing-field 400 should be learned and retried internally");
        let events: Vec<StreamEvent> = stream.collect().await;
        assert!(events
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok")));
        let _ = handle.join();
        let bodies = bodies.lock().unwrap();
        assert!(
            !bodies[0].contains("reasoning_content"),
            "first request has no reasoning field: {}",
            bodies[0]
        );
        assert!(
            bodies[1].contains(crate::provider::REASONING_PLACEHOLDER),
            "retry must carry the compatibility placeholder: {}",
            bodies[1]
        );
        assert!(crate::provider::load_require_assistant_field_override(
            &provider.provider_scope()
        ));
        crate::provider::update_reasoning_compat_profile(&provider.provider_scope(), |p| {
            p.require_assistant_field = None;
        });
    }

    // ---- TLS root trust (issue #514) ----

    #[test]
    #[serial_test::serial(ssl_cert_file_env)]
    fn build_http_client_builds_with_webpki_base_no_ssl_cert_file() {
        std::env::remove_var("SSL_CERT_FILE");
        // Plain build must succeed on the webpki base roots.
        assert!(build_http_client(std::time::Duration::from_secs(5), false, None, false).is_ok());
    }

    #[test]
    #[serial_test::serial(ssl_cert_file_env)]
    fn build_http_client_recovers_from_malformed_ssl_cert_file_via_backstop() {
        // A malformed SSL_CERT_FILE poisons the first `.build()` (rustls rejects the
        // cert). BEFORE the #514 backstop this killed the whole client and left every
        // provider dead on startup with an opaque "builder error". Now it must fall
        // back to the infallible webpki base and STILL build — resilience over outage.
        let tmp = tempfile::tempdir().unwrap();
        let cert_path = tmp.path().join("roots.pem");
        std::fs::write(
            &cert_path,
            "-----BEGIN CERTIFICATE-----\nZm9v\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::env::set_var("SSL_CERT_FILE", &cert_path);
        let built = build_http_client(std::time::Duration::from_secs(5), false, None, false);
        std::env::remove_var("SSL_CERT_FILE");
        assert!(
            built.is_ok(),
            "a malformed SSL_CERT_FILE must fall back to the webpki base, not abort the client"
        );
    }

    #[test]
    fn reqwest_aborts_whole_build_on_one_bad_root() {
        // ROOT-CAUSE PROOF (issue #514): `reqwest::Certificate::from_der` stores bytes
        // WITHOUT validating under rustls; validation is deferred to
        // `rustls::RootCertStore::add` inside `.build()`, which propagates an error and
        // aborts the ENTIRE client on the first cert it rejects. A single legacy OS root
        // is therefore enough to take every provider down — which is exactly why
        // `add_trusted_roots` must pre-filter each cert.
        match reqwest::Certificate::from_der(&[0x30, 0x03, 0x02, 0x01, 0x00]) {
            Ok(junk) => {
                let built = reqwest::Client::builder()
                    .add_root_certificate(junk)
                    .build();
                assert!(
                    built.is_err(),
                    "reqwest aborts the whole build on one bad user root — the failure we defend against"
                );
            }
            Err(_) => {
                // On Windows OS backend, from_der itself rejects malformed ASN.1 immediately.
            }
        }
    }

    #[test]
    fn rustls_probe_rejects_garbage_der_and_accepts_a_real_root() {
        use rustls::pki_types::CertificateDer;
        // The same probe `add_trusted_roots` uses to skip poison certs.
        let probe = |der: Vec<u8>| {
            rustls::RootCertStore::empty()
                .add(CertificateDer::from(der))
                .is_ok()
        };
        assert!(
            !probe(vec![0x30, 0x03, 0x02, 0x01, 0x00]),
            "garbage DER must be rejected by the probe (kept out of reqwest's builder)"
        );
        // A genuine OS root — if the machine has any — must be accepted, so the probe
        // does not throw away the real trust anchors we need.
        let native = rustls_native_certs::load_native_certs();
        if let Some(good) = native.certs.into_iter().next() {
            assert!(
                probe(good.as_ref().to_vec()),
                "a real OS root must survive the probe"
            );
        }
    }

    #[test]
    #[serial_test::serial(ssl_cert_file_env)]
    fn build_http_client_skip_tls_verify_still_builds() {
        std::env::remove_var("SSL_CERT_FILE");
        // Root loading happens before the danger_accept path.
        assert!(build_http_client(std::time::Duration::from_secs(5), true, None, false).is_ok());
    }

    #[test]
    fn gpt5_and_o4_use_max_completion_tokens_and_omit_temperature() {
        for model in ["gpt-5", "openai/gpt-5-mini", "o4-mini"] {
            let mut cfg =
                OpenAiCompatConfig::new("k", "https://proxy.example/v1/chat/completions", model);
            cfg.max_tokens = Some(4096);
            let p = OpenAiCompatProvider::new(cfg.clone()).unwrap();
            assert_eq!(p.url, "https://proxy.example/v1/chat/completions");
            let body = build_request_body(
                model,
                &[Message::user("hi")],
                &[],
                &ChatOptions {
                    temperature: Some(0.5),
                    ..Default::default()
                },
                &cfg,
                ReasoningPolicy::Exclude,
            );
            assert_eq!(body["max_completion_tokens"], json!(4096), "{model}");
            assert!(body.get("max_tokens").is_none(), "{model}");
            assert!(body.get("temperature").is_none(), "{model}");
        }
        // gpt-5-chat stays a regular chat model unless overridden
        let mut chat_cfg =
            OpenAiCompatConfig::new("k", "https://proxy.example/v1", "gpt-5-chat-latest");
        chat_cfg.max_tokens = Some(2048);
        let chat_body = build_request_body(
            "gpt-5-chat-latest",
            &[Message::user("hi")],
            &[],
            &ChatOptions {
                temperature: Some(0.5),
                ..Default::default()
            },
            &chat_cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(chat_body["max_tokens"], json!(2048));
        assert_eq!(chat_body["temperature"], json!(0.5));
    }

    #[test]
    fn chat_scrubs_tool_ids_emits_empty_tools_for_history_and_lowers_mid_system() {
        let msgs = vec![
            Message::system("lead"),
            Message::user("q"),
            Message::system("mid policy"),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "call:very.long/invalid_id_0123456789_0123456789".into(),
                    name: "bash".into(),
                    arguments: "{}".into(),
                }],
            ),
            Message::tool_result("call:very.long/invalid_id_0123456789_0123456789", "", false),
        ];
        // Mistral -> 9-char alphanumeric
        let m_cfg = OpenAiCompatConfig::new("k", "https://api.mistral.ai/v1", "mistral-large");
        let m_body = build_request_body(
            "mistral-large",
            &msgs,
            &[],
            &ChatOptions::default(),
            &m_cfg,
            ReasoningPolicy::Exclude,
        );
        assert_eq!(
            m_body["tools"],
            json!([]),
            "history with tools must send tools:[] when active tools empty"
        );
        let wire_msgs = m_body["messages"].as_array().unwrap();
        assert_eq!(wire_msgs[0]["role"], "system");
        assert_eq!(wire_msgs[2]["role"], "user");
        assert!(wire_msgs[2]["content"]
            .as_str()
            .unwrap()
            .contains("<system-update>\nmid policy\n</system-update>"));
        let tc_id = wire_msgs[3]["tool_calls"][0]["id"].as_str().unwrap();
        assert_eq!(tc_id.len(), 9);
        assert!(tc_id.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(wire_msgs[4]["tool_call_id"], tc_id);
        assert_eq!(wire_msgs[4]["content"], "(no tool output)");

        // Mistral: a user message (or mid-conversation system update) following a tool
        // result inserts an assistant "Done." bridge so tool -> user stays valid.
        let mut msgs_with_tail_user = msgs;
        msgs_with_tail_user.push(Message::user("continue"));
        let bridged = build_request_body(
            "mistral-large",
            &msgs_with_tail_user,
            &[],
            &ChatOptions::default(),
            &m_cfg,
            ReasoningPolicy::Exclude,
        );
        let b_msgs = bridged["messages"].as_array().unwrap();
        assert_eq!(b_msgs[4]["role"], "tool");
        assert_eq!(b_msgs[5]["role"], "assistant");
        assert_eq!(b_msgs[5]["content"], "Done.");
        assert_eq!(b_msgs[6]["role"], "user");
        assert_eq!(b_msgs[6]["content"], "continue");

        let plain_cfg = OpenAiCompatConfig::new("k", "https://api.openai.com/v1", "gpt-4o");
        let unbridged = build_request_body(
            "gpt-4o",
            &msgs_with_tail_user,
            &[],
            &ChatOptions::default(),
            &plain_cfg,
            ReasoningPolicy::Exclude,
        );
        let u_msgs = unbridged["messages"].as_array().unwrap();
        assert_eq!(u_msgs[4]["role"], "tool");
        assert_eq!(u_msgs[5]["role"], "user");
    }

    #[test]
    fn sse_extended_reasoning_roundtrip_indexless_tools_keepalive_and_error_finish() {
        let scope = "chat:my-gw::kimi-k2.5".to_string();
        let mut dec = SseDecoder::with_scope(scope.clone());
        let sse = concat!(
            "data: null\n",
            "data: : keepalive\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\"part1\",\"reasoning_details\":[{\"type\":\"reasoning.summary\",\"index\":0,\"summary\":\"sum1\"}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\" part2\",\"reasoning_details\":[{\"type\":\"reasoning.summary\",\"index\":0,\"summary\":\" sum2\"}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"tc_a\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"p\\\":\"}}]},\"finish_reason\":\"\"}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"\\\"a\\\"}\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"tc_b\",\"extra_content\":{\"google\":{\"thought_signature\":\"gsig\"}},\"function\":{\"name\":\"grep\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n",
            "data: [DONE]\n"
        );
        let evs = dec.feed(sse.as_bytes());
        assert!(!evs.iter().any(|e| matches!(e, StreamEvent::Malformed)));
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
            "indexless concurrent tool calls must not overwrite: {calls:?}"
        );
        assert_eq!(calls[0].id, "tc_a");
        assert_eq!(calls[0].arguments, r#"{"p":"a"}"#);
        assert_eq!(calls[1].id, "tc_b");
        assert_eq!(calls[1].arguments, "{}");

        let raw_item = evs
            .iter()
            .find_map(|e| match e {
                StreamEvent::ReasoningItem { raw_item, .. } => raw_item.clone(),
                _ => None,
            })
            .expect("must emit ReasoningItem for extended chat reasoning metadata");

        // 同端还包：保留原 `reasoning` 字段、剥离 streaming `index` 的 `reasoning_details`，以及 `extra_content`！
        let mut assistant = Message::assistant("", calls.into_iter().cloned().collect());
        assistant.reasoning = Some("part1 part2".into());
        assistant.reasoning_blocks = vec![jeikcode_kernel::message::ReasoningBlock {
            text: "part1 part2".into(),
            opaque: None,
            provider: Some(scope.clone()),
            id: None,
            raw_item: Some(raw_item),
            rejected_for: vec![],
        }];
        let wire = format_messages_for_scope(
            &[Message::user("go"), assistant],
            ReasoningPolicy::Include,
            false,
            false,
            &scope,
            "kimi-k2.5",
            "https://my-gw.example/v1",
        );
        assert_eq!(wire[1]["reasoning"], json!("part1 part2"));
        assert!(wire[1]["reasoning_details"][0].get("index").is_none());
        assert_eq!(
            wire[1]["reasoning_details"][0]["summary"],
            json!("sum1 sum2")
        );
        assert_eq!(
            wire[1]["tool_calls"][1]["extra_content"]["google"]["thought_signature"],
            json!("gsig")
        );

        // finish_reason == "error" -> StreamEvent::Error
        let mut dec2 = SseDecoder::new();
        let evs2 = dec2.feed(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"error\"}]}\n");
        assert!(evs2.iter().any(|e| matches!(
            e,
            StreamEvent::Error(err) if err.retryable && err.code.as_deref() == Some("error")
        )));
    }

    #[tokio::test]
    async fn adaptive_400_switches_max_tokens_and_strips_stream_options_in_place() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap_w = captured.clone();

        let handle = std::thread::spawn(move || {
            // 1) Reject max_tokens -> switch to max_completion_tokens
            let (mut s1, _) = listener.accept().unwrap();
            cap_w.lock().unwrap().push(read_req_full(&mut s1));
            let err1 = r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead."}}"#;
            s1.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err1.len(), err1).as_bytes()
            ).unwrap();
            drop(s1);

            // 2) Reject stream_options -> strip stream_options
            let (mut s2, _) = listener.accept().unwrap();
            cap_w.lock().unwrap().push(read_req_full(&mut s2));
            let err2 = r#"{"error":{"message":"Unknown field stream_options is not supported"}}"#;
            s2.write_all(
                format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", err2.len(), err2).as_bytes()
            ).unwrap();
            drop(s2);

            // 3) Succeed!
            let (mut s3, _) = listener.accept().unwrap();
            cap_w.lock().unwrap().push(read_req_full(&mut s3));
            let sse =
                "data: {\"choices\":[{\"delta\":{\"content\":\"adapted\"}}]}\n\ndata: [DONE]\n\n";
            s3.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}").as_bytes()
            ).unwrap();
            drop(s3);
        });

        let mut cfg =
            OpenAiCompatConfig::new("", format!("http://127.0.0.1:{port}"), "custom-model");
        cfg.max_tokens = Some(1024);
        let provider = OpenAiCompatProvider::new(cfg).unwrap();
        let stream = provider
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("adaptive 400 retries should succeed seamlessly");
        let events: Vec<StreamEvent> = stream.collect().await;
        let _ = handle.join();
        assert!(events
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "adapted")));
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        assert!(
            !reqs[0].to_lowercase().contains("authorization: bearer"),
            "empty api_key must omit Authorization header"
        );
        assert!(reqs[0].contains("\"max_tokens\""));
        assert!(reqs[1].contains("\"max_completion_tokens\""));
        assert!(!reqs[2].contains("\"stream_options\""));
    }

    #[test]
    fn flatten_captures_encrypted_content_and_isolates_across_scopes() {
        let mut dec = SseDecoder::with_scope("chat:ark::doubao-seed".to_string());
        let mut events = Vec::new();
        events.extend(dec.feed(
            b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"step 1 \",\"encrypted_content\":\"enc-part-1\",\"annotations\":[{\"type\":\"url_citation\"}]}}]}\n\n",
        ));
        events.extend(dec.feed(
            b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"step 2\",\"encrypted_content\":\"enc-part-2\",\"custom_vendor_sig\":\"v-sig\",\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\n",
        ));
        events.extend(dec.feed(b"data: [DONE]\n\n"));

        let item = events
            .into_iter()
            .find_map(|e| match e {
                StreamEvent::ReasoningItem {
                    text,
                    opaque,
                    provider,
                    raw_item,
                    ..
                } => Some((text, opaque, provider, raw_item)),
                _ => None,
            })
            .expect("should emit ReasoningItem when encrypted_content or extra fields exist");
        assert_eq!(item.0.as_deref(), Some("step 1 step 2"));
        assert_eq!(item.1.as_deref(), Some("enc-part-1enc-part-2"));
        assert_eq!(item.2, "chat:ark::doubao-seed");
        let raw = item.3.unwrap();
        assert_eq!(
            raw["extra_fields"]["encrypted_content"],
            json!("enc-part-1enc-part-2")
        );
        assert_eq!(raw["extra_fields"]["custom_vendor_sig"], json!("v-sig"));
        assert!(raw["extra_fields"].get("annotations").is_none());
        assert!(raw["extra_fields"].get("role").is_none());

        let mut msg = Message::assistant("done", vec![]);
        msg.reasoning = Some("step 1 step 2".into());
        msg.reasoning_blocks = vec![jeikcode_kernel::message::ReasoningBlock {
            text: "step 1 step 2".into(),
            opaque: item.1,
            provider: Some(item.2),
            id: None,
            raw_item: Some(raw),
            rejected_for: vec![],
        }];

        let same_out = format_messages_for_scope(
            std::slice::from_ref(&msg),
            ReasoningPolicy::Include,
            false,
            false,
            "chat:ark::doubao-seed",
            "doubao-seed",
            "https://ark.cn-beijing.volces.com/api/v3",
        );
        assert_eq!(same_out[0]["reasoning_content"], json!("step 1 step 2"));
        assert_eq!(
            same_out[0]["encrypted_content"],
            json!("enc-part-1enc-part-2")
        );
        assert_eq!(same_out[0]["custom_vendor_sig"], json!("v-sig"));

        let cross_out = format_messages_for_scope(
            &[msg],
            ReasoningPolicy::Include,
            false,
            false,
            "chat:other::deepseek-chat",
            "deepseek-chat",
            "https://api.deepseek.com/v1",
        );
        assert_eq!(cross_out[0]["reasoning_content"], json!("step 1 step 2"));
        assert!(cross_out[0].get("encrypted_content").is_none());
        assert!(cross_out[0].get("custom_vendor_sig").is_none());
    }

    #[tokio::test]
    async fn same_host_same_protocol_cross_model_tries_blind_raw_then_generic_then_strips() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let reqs_w = reqs.clone();

        let handle = std::thread::spawn(move || {
            // Stage 1: sends blind-captured extra_fields; simulate server rejecting -> 400
            let (mut s1, _) = listener.accept().unwrap();
            reqs_w.lock().unwrap().push(read_req_full(&mut s1));
            let err1 = r#"{"error":{"message":"Unknown field encrypted_content"}}"#;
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

            // Stage 2: downgrades to generic reasoning_content -> 200 OK
            let (mut s2, _) = listener.accept().unwrap();
            reqs_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse =
                "data: {\"choices\":[{\"delta\":{\"content\":\"downgraded ok\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s2);
        });

        let scope_model_a = crate::provider::build_provider_scope(
            "chat",
            Some("preset-a"),
            &format!("http://127.0.0.1:{port}/v1"),
            "model-a",
        );
        let mut hist = Message::assistant("prev", vec![]);
        hist.reasoning = Some("think".into());
        hist.reasoning_blocks = vec![jeikcode_kernel::message::ReasoningBlock {
            text: "think".into(),
            opaque: Some("enc-a".into()),
            provider: Some(scope_model_a),
            id: None,
            raw_item: Some(json!({
                "protocol": "chat",
                "extra_fields": { "encrypted_content": "enc-a" }
            })),
            rejected_for: vec![],
        }];

        let mut cfg =
            OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}/v2beta"), "model-b");
        cfg.provider_identity = Some("preset-b".into());
        cfg.reasoning_policy = Some(ReasoningPolicy::Include);
        let provider = OpenAiCompatProvider::new(cfg.clone()).unwrap();
        provider.bind_session_id("sess-same-host-chat");

        let stream = provider
            .chat_stream(
                &[Message::user("hi"), hist, Message::user("go")],
                &[],
                &ChatOptions::default(),
            )
            .await
            .expect("same-host raw -> generic downgrade should succeed");
        let evs: Vec<StreamEvent> = stream.collect().await;
        let _ = handle.join();
        assert!(evs
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "downgraded ok")));

        let sent = reqs.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert!(
            sent[0].contains("\"encrypted_content\":\"enc-a\""),
            "Stage 1 must try blind-captured raw fields on same-host same-protocol"
        );
        assert!(
            !sent[1].contains("\"encrypted_content\""),
            "Stage 2 must drop blind-captured fields and send generic reasoning_content only"
        );
        assert!(sent[1].contains("\"reasoning_content\":\"think\""));

        // Reconstructed provider in same session remembers downgrade!
        let provider2 = OpenAiCompatProvider::new(cfg).unwrap();
        provider2.bind_session_id("sess-same-host-chat");
        assert!(provider2.same_host_raw_downgraded.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn chat_adaptive_flags_survive_provider_reconstruction_via_session_compat() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let reqs_w = reqs.clone();

        let handle = std::thread::spawn(move || {
            // Provider 1, req 1: server rejects `stream_options` -> 400
            let (mut s1, _) = listener.accept().unwrap();
            reqs_w.lock().unwrap().push(read_req_full(&mut s1));
            let err = r#"{"error":{"message":"Unrecognized request argument: stream_options"}}"#;
            s1.write_all(
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err.len(),
                    err
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s1);

            // Provider 1, req 2: retries without `stream_options` -> 200 OK
            let (mut s2, _) = listener.accept().unwrap();
            reqs_w.lock().unwrap().push(read_req_full(&mut s2));
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok1\"}}]}\n\ndata: [DONE]\n\n";
            s2.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s2);

            // Provider 2 (after model switch & swap back): first request already omits `stream_options`!
            let (mut s3, _) = listener.accept().unwrap();
            reqs_w.lock().unwrap().push(read_req_full(&mut s3));
            let sse2 =
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok2\"}}]}\n\ndata: [DONE]\n\n";
            s3.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse2}"
                )
                .as_bytes(),
            )
            .unwrap();
            drop(s3);
        });

        let sid = "sess-chat-adaptive-remember";
        let mut cfg = OpenAiCompatConfig::new("k", format!("http://127.0.0.1:{port}/v1"), "gpt-4o");
        cfg.provider_identity = Some("preset-adaptive".into());

        let provider1 = OpenAiCompatProvider::new(cfg.clone()).unwrap();
        provider1.bind_session_id(sid);
        let evs1: Vec<StreamEvent> = provider1
            .chat_stream(&[Message::user("hi")], &[], &ChatOptions::default())
            .await
            .expect("provider1 retry without stream_options should succeed")
            .collect()
            .await;
        assert!(evs1
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok1")));

        // Seed remaining Chat flags for another scope and verify all 4 hydrate cleanly.
        let sid2 = "sess-chat-all-flags-hydrate";
        let mut cfg2 = cfg.clone();
        cfg2.model = "o3-mini".into();
        let p2_seed = OpenAiCompatProvider::new(cfg2.clone()).unwrap();
        crate::provider::update_session_compat(sid2, &p2_seed.provider_scope(), |p| {
            p.chat_effort_unsupported = true;
            p.chat_max_tokens_field_override = MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS;
            p.chat_stream_usage_unsupported = true;
            p.chat_strict_unsupported = true;
        });
        let p2_restored = OpenAiCompatProvider::new(cfg2).unwrap();
        p2_restored.bind_session_id(sid2);
        assert!(p2_restored.effort_unsupported.load(Ordering::Relaxed));
        assert_eq!(
            p2_restored
                .max_tokens_field_override
                .load(Ordering::Relaxed),
            MAX_TOKENS_OVERRIDE_MAX_COMPLETION_TOKENS
        );
        assert!(p2_restored.stream_usage_unsupported.load(Ordering::Relaxed));
        assert!(p2_restored.strict_unsupported.load(Ordering::Relaxed));

        // Reconstruct Provider 1 in the same session and ensure no 400 retry is needed.
        let provider2 = OpenAiCompatProvider::new(cfg).unwrap();
        provider2.bind_session_id(sid);
        assert!(provider2.stream_usage_unsupported.load(Ordering::Relaxed));
        let evs2: Vec<StreamEvent> = provider2
            .chat_stream(&[Message::user("next")], &[], &ChatOptions::default())
            .await
            .expect("provider2 should skip stream_options from turn 1")
            .collect()
            .await;
        let _ = handle.join();
        assert!(evs2
            .iter()
            .any(|e| matches!(e, StreamEvent::TextDelta(t) if t == "ok2")));

        let sent = reqs.lock().unwrap();
        assert_eq!(sent.len(), 3);
        assert!(sent[0].contains("\"stream_options\""));
        assert!(!sent[1].contains("\"stream_options\""));
        assert!(!sent[2].contains("\"stream_options\""));
    }

    #[test]
    fn off_wire_override_controls_wire_spelling() {
        let mut opts = ChatOptions::default();
        opts.reasoning_effort = Some(ReasoningEffort::Off);
        assert_eq!(resolve_wire_effort("m", &opts).as_deref(), Some("none"));
        assert_eq!(
            resolve_wire_effort_with_off("m", &opts, Some("off")).as_deref(),
            Some("off")
        );
    }

    #[test]
    fn workspace_migrated_reminder_survives_model_history_as_discrete_chat_user_message() {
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
        let out = format_messages(&wire, ReasoningPolicy::Exclude, true, false);
        let n = out.len();
        assert!(n >= 2);
        assert_eq!(out[n - 2]["role"], json!("user"));
        assert!(out[n - 2]["content"]
            .as_str()
            .unwrap()
            .contains("switched this session to a new working directory"));
        assert_eq!(out[n - 1], json!({ "role": "user", "content": "next" }));
    }
}
