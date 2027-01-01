use crate::tool::ToolCall;
use serde::{Deserialize, Serialize};

/// Token usage reported by the provider for one LLM call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt: u32,
    pub completion: u32,
    pub cached: u32,
}

impl TokenUsage {
    /// Field-wise MAX merge of a later `Usage` event into this one, used by the turn
    /// loop to fold MULTIPLE `StreamEvent::Usage` events within ONE round into a single
    /// figure. Providers differ in how they report usage across a stream:
    /// * OpenAI-style: ONE cumulative `Usage` at the end → merging is a no-op (one event).
    /// * Anthropic-style: input tokens arrive in `message_start` and the running
    ///   (CUMULATIVE) output tokens in each `message_delta` → the fields are SPLIT across
    ///   events, and the output figure is re-sent as a growing total.
    ///
    /// Field-wise MAX is correct for both: it keeps the largest (final cumulative) value
    /// seen per field, so it never DOUBLE-COUNTS a cumulative delta (as summing would) and
    /// never LOSES a field that only appeared in an earlier event (as last-wins did —
    /// dropping `prompt` to 0 when a later delta carried only `completion`).
    pub fn merge_max(&mut self, other: TokenUsage) {
        self.prompt = self.prompt.max(other.prompt);
        self.completion = self.completion.max(other.completion);
        self.cached = self.cached.max(other.cached);
    }
}

/// 自动大模型压缩的失败抑制分级（抑制期间放行免费工程折叠，按级别自动解锁）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionSuppressionTier {
    /// 401/403 鉴权或权限失败：换模型 / 重登解锁。
    Auth,
    /// 402 / 余额与额度耗尽：换模型 / 换 Provider 或主对话成功 200 解锁。
    CreditBlock,
    /// 400/413 上下文超窗无解：窗口增大或历史回溯/变短解锁。
    Size,
    /// 400 请求格式/参数不兼容：换模型解锁。
    Schema,
    /// 其他确定性失败（如 404 模型不存在）：换模型解锁。
    Other,
}

/// A streaming failure surfaced by the provider. `retryable=true` =
/// 429/5xx/timeout (the loop MAY retry later); `false` = terminal
/// (auth/400/bad-request). The kernel does not retry here — it only surfaces.
#[derive(Clone, Debug, Default)]
pub struct ProviderError {
    /// 可以整请求重发（尚未向用户输出任何内容）。
    pub retryable: bool,
    /// 可以**接着已产出的内容继续生成**（中流传输失败 / 空闲超时）。
    /// 与 `retryable` 互斥语义：`retryable` 表示「可以重放」，`resumable` 表示
    /// 「已经出过内容，只能续写」。由 adapter 在传输类失败处置位。
    pub resumable: bool,
    pub message: String,
    /// HTTP status code for an OPEN failure (a non-2xx response). `None` for transport
    /// or mid-stream errors that have no HTTP status. The "error code" in the HTTP sense.
    pub http_status: Option<u16>,
    /// The provider's STRUCTURED error code (e.g. `"model_not_found"`), or its error
    /// `type` when no `code` is given. `None` if the provider surfaced neither. Lets a
    /// consumer branch on the code instead of string-matching `message`.
    pub code: Option<String>,
    /// Seconds from the response's real `Retry-After` header on a 429 OPEN failure, when
    /// the provider supplied one. Authoritative countdown for the rate-limit self-heal —
    /// preferred over scraping the error text. `None` for transport / mid-stream errors
    /// (no headers) or a 429 whose response carried no parseable `Retry-After`.
    pub retry_after_secs: Option<u64>,
}

impl ProviderError {
    /// True iff this is a hard CONTEXT-WINDOW OVERFLOW — the assembled prompt exceeded the
    /// model's window and the provider rejected the WHOLE request (a request-open 400/413,
    /// surfaced as `Err` from `chat_stream`, or mid-stream `response.failed`). Centralizes
    /// per-provider signatures so consumers can branch without string-matching at call sites.
    pub fn is_context_overflow(&self) -> bool {
        // 429 永远属于限流/额度类，绝不能因提示语包含 "too many tokens" 误判为上下文超窗。
        if self.http_status == Some(429) {
            return false;
        }
        // 1. Structured code (most reliable) — OpenAI / Anthropic / gateways.
        if let Some(code) = &self.code {
            let c = code.to_ascii_lowercase();
            if matches!(
                c.as_str(),
                "context_length_exceeded"
                    | "string_above_max_length"
                    | "model_context_window_exceeded"
                    | "request_too_large"
            ) {
                return true;
            }
            if c == "throttlingexception" {
                return false;
            }
        }
        // 2. HTTP 400 / 413 或流内无状态码错误 + 排除限流/输出上限冲突词后匹配经典超窗特征。
        if matches!(self.http_status, None | Some(400) | Some(413)) {
            let m = self.message.to_ascii_lowercase();
            const EXCLUSIONS: [&str; 6] = [
                "rate limit",
                "too many requests",
                "max_tokens must be less than",
                "max tokens must be less than",
                "please wait",
                "throttling error:",
            ];
            if EXCLUSIONS.iter().any(|ex| m.contains(ex)) {
                return false;
            }
            if self.http_status == Some(413)
                && (m.contains("payload too large")
                    || m.contains("request entity too large")
                    || m.contains("request too large")
                    || m.contains("(no body)"))
            {
                return true;
            }
            const NEEDLES: [&str; 25] = [
                "context length",
                "context window",
                "maximum context",
                "prompt is too long",
                "prompt too long",
                "prompt exceeds max length",
                "prompt 超长",
                "reduce the length",
                "too many tokens",
                "token limit exceeded",
                "exceeded model token limit",
                "range of input length",     // Bailian / Tencent gateway
                "maximum prompt length",     // Anthropic-style variant
                "too large for model with ", // trailing space: don't match "...without..."
                "too large for the model's configured input limit",
                "too large for the models configured input limit",
                "exceeded this model context window limit",
                "exceeds the available context size",
                "exceeds maximum input length",
                "exceeds maximum allowed input length",
                "exceeds the maximum allowed input length",
                "longer than the model's context length",
                "number of input tokens exceeds maximum length",
                // Gemini / Vertex: "The input token count (N) exceeds the maximum number of
                // tokens allowed (M)."
                "input token count",
                "exceeds the maximum number of tokens allowed",
            ];
            if NEEDLES.iter().any(|n| m.contains(n)) {
                return true;
            }
            if m.contains("request_too_large")
                || m.contains("context_length_exceeded")
                || m.contains("model_context_window_exceeded")
                || (m.contains("400") && m.contains("(no body)"))
            {
                return true;
            }
        }
        false
    }

    /// 识别上游网关针对图片张数、图片单包体积或媒体字段的硬性拒收错误，
    /// 以便核出站循环在不牺牲对话文本的情况下自动缩减历史图片预算后无感重试。
    pub fn is_media_limit_error(&self) -> bool {
        let m = self.message.to_ascii_lowercase();
        let c = self
            .code
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if self.http_status == Some(413)
            || matches!(
                c.as_str(),
                "image_too_large" | "too_many_images" | "invalid_image_format"
            )
        {
            return true;
        }
        if matches!(self.http_status, Some(400) | Some(422) | None) {
            const MEDIA_NEEDLES: [&str; 12] = [
                "too many images",
                "maximum number of images",
                "max images",
                "image limit",
                "images per request",
                "at most ",
                "image exceeds",
                "image size exceeds",
                "image is too large",
                "image too large",
                "exceeds maximum image",
                "exceeded media",
            ];
            if MEDIA_NEEDLES.iter().any(|n| m.contains(n))
                && (m.contains("image") || m.contains("media") || m.contains("picture"))
            {
                return true;
            }
            if m.contains("payload too large") || m.contains("request entity too large") {
                return true;
            }
        }
        false
    }

    /// 识别上游网关的 413 / 请求体字节过大错误，供摘要链路自动剥离旧工具输出与媒体后重试一次。
    pub fn is_payload_too_large(&self) -> bool {
        if self.http_status == Some(413) {
            return true;
        }
        let c = self
            .code
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if matches!(
            c.as_str(),
            "payload_too_large" | "request_entity_too_large" | "function_payload_too_large"
        ) {
            return true;
        }
        let m = self.message.to_ascii_lowercase();
        m.contains("payload too large")
            || m.contains("request entity too large")
            || m.contains("function_payload_too_large")
            || m.contains("request body too large")
    }

    /// 将确定性上游错误归类为自动压缩抑制分级；瞬态错误（网络抖动、超时、429、5xx）返回 `None`。
    pub fn classify_compaction_suppression(&self) -> Option<CompactionSuppressionTier> {
        if self.retryable || self.resumable || self.http_status == Some(429) {
            return None;
        }
        if self.is_context_overflow() {
            return Some(CompactionSuppressionTier::Size);
        }
        let code_lower = self
            .code
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let msg_lower = self.message.to_ascii_lowercase();

        if self.http_status == Some(402)
            || matches!(
                code_lower.as_str(),
                "insufficient_quota" | "billing_error" | "creditlimitexceeded" | "payment_required"
            )
            || msg_lower.contains("insufficient_quota")
            || msg_lower.contains("insufficient balance")
            || msg_lower.contains("credit balance")
            || msg_lower.contains("quota exceeded")
            || msg_lower.contains("billing")
        {
            return Some(CompactionSuppressionTier::CreditBlock);
        }

        if matches!(self.http_status, Some(401) | Some(403))
            || matches!(
                code_lower.as_str(),
                "authentication_error"
                    | "permission_error"
                    | "permission_denied"
                    | "api_key_invalid"
                    | "invalid_api_key"
                    | "authentication_expired"
            )
        {
            return Some(CompactionSuppressionTier::Auth);
        }

        if self.http_status == Some(400)
            || matches!(
                code_lower.as_str(),
                "invalid_request_error" | "invalid_argument" | "bad_request"
            )
            || msg_lower.contains("invalid_request_error")
            || msg_lower.contains("(http 400,")
            || msg_lower.contains("(http 400)")
        {
            return Some(CompactionSuppressionTier::Schema);
        }

        if self.http_status == Some(404) || code_lower == "model_not_found" {
            return Some(CompactionSuppressionTier::Other);
        }

        None
    }

    /// True iff this failure is clearly an authentication / permission / billing / missing-model
    /// error that must NEVER be misclassified into reasoning-compatibility fallback retries.
    pub fn is_auth_or_non_compat_client_error(&self) -> bool {
        if matches!(
            self.http_status,
            Some(401) | Some(402) | Some(403) | Some(404)
        ) {
            return true;
        }
        if let Some(code) = &self.code {
            let c = code.to_ascii_lowercase();
            if matches!(
                c.as_str(),
                "authentication_error"
                    | "permission_error"
                    | "permission_denied"
                    | "api_key_invalid"
                    | "invalid_api_key"
                    | "authentication_expired"
                    | "model_not_found"
                    | "insufficient_quota"
                    | "billing_error"
                    | "creditlimitexceeded"
            ) {
                return true;
            }
        }
        let m = self.message.to_ascii_lowercase();
        m.contains("incorrect api key provided")
            || m.contains("api_key_invalid")
            || m.contains("invalid api key")
            || m.contains("authentication_error")
            || m.contains("model_not_found")
            || m.contains("insufficient_quota")
            || m.contains("insufficient balance")
    }
}

/// Minimal provider stream surface. Fallible: a real streaming LLM can fail
/// mid-stream, truncate on `finish_reason=length`, or emit reasoning content —
/// each is first-class here so it never degrades into an empty SUCCESSFUL turn.
#[derive(Clone, Debug)]
pub enum StreamEvent {
    TextDelta(String),
    /// Thinking/reasoning channel — the kernel emits it live (`AgentEvent::Reasoning`)
    /// AND accumulates it onto the assistant `Message.reasoning` so a provider adapter
    /// can echo the prior turn's reasoning back next turn (thinking models require it).
    Reasoning(String),
    /// 思考/推理块收尾边界：统一承载带密文/签名块（Anthropic `signature` / `redacted_thinking`、
    /// Responses `encrypted_content`、Gemini `thoughtSignature`、Chat `reasoning_details`）与
    /// 纯明文结构化思考块，并可附带上游原始 JSON `raw_item` 供同来源适配器 100% 原样透传。
    ReasoningItem {
        /// 若上游在收尾对象内提供完整文本且未发过流式 delta，内核用其补全展示与保存；
        /// `None` 时沿用此前累积的 `StreamEvent::Reasoning` 片段。
        text: Option<String>,
        /// 不透明签密载荷（`signature` / `encrypted_content` / `thoughtSignature`）。
        opaque: Option<String>,
        /// 产生本块的来源 `provider_scope`（例如 `responses:default::gpt-5.4`）。
        provider: String,
        /// 上游原生项 ID（如 Responses `rs_…`）。
        id: Option<String>,
        /// 上游原始 JSON 项/签名锚点黑盒；内核只透传持久化，不解析其内部结构。
        raw_item: Option<serde_json::Value>,
    },
    ToolCall(ToolCall),
    /// A STREAMING fragment of a tool call the model is still emitting. `index` groups
    /// fragments of the SAME call (providers stream `tool_calls` by index); `id`/`name`
    /// typically arrive in the first fragment; `arguments` is a PARTIAL chunk of the
    /// JSON-arguments string. OBSERVATIONAL / display-only: the kernel forwards it as
    /// `AgentEvent::ToolCallStreaming` for live UI but EXECUTES the WHOLE [`ToolCall`]
    /// (still emitted separately at end). An adapter that cannot stream tool calls simply
    /// never emits this — the complete-`ToolCall` path is entirely unchanged.
    ToolCallDelta {
        index: u32,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    /// Token usage for this call. A provider MAY emit this MORE THAN ONCE per round
    /// (e.g. input tokens early, cumulative output tokens later); the kernel folds them
    /// field-wise via [`TokenUsage::merge_max`] rather than last-wins, so a split report
    /// does not drop the earlier event's fields.
    Usage(TokenUsage),
    /// The provider's OWN response/completion id (opaque upstream handle, e.g. the
    /// OpenAI/DeepSeek `id`). Emitted ONCE when first seen, for cross-referencing the
    /// provider's server-side logs / support tickets. The kernel stores it on
    /// `Message.meta.provider_response_id`. Optional — a provider/adapter that surfaces
    /// no id simply never emits this.
    ResponseId(String),
    /// The model identity reported by the provider in the response payload. This may
    /// differ from the requested model when a gateway aliases or misroutes requests.
    /// Optional and observational: adapters that do not report it emit nothing.
    ResponseModel(String),
    /// Mid-stream failure (429/5xx/timeout/auth/…). Cleanly fails the turn.
    Error(ProviderError),
    /// The adapter received a chunk it could NOT parse (e.g. a non-JSON `data:` line
    /// from an OpenAI-compatible gateway) and dropped it. Carries NO content — it is a
    /// diagnostic SIGNAL, not output — so it does NOT count toward the round's content.
    /// The kernel uses it only to DISTINGUISH a malformed/garbled response from a truly
    /// empty one when deciding the empty-response retry's wording; both still retry. An
    /// adapter that never sees unparseable data simply never emits this.
    Malformed,
    /// End of stream. `truncated` = the response was cut by `finish_reason=length`.
    Done {
        truncated: bool,
    },
}

impl StreamEvent {
    /// Thinking channel (live reasoning text or a signed block boundary).
    pub fn is_thinking(&self) -> bool {
        matches!(
            self,
            StreamEvent::Reasoning(_) | StreamEvent::ReasoningItem { .. }
        )
    }

    /// Visible model output: assistant text or a tool call.
    pub fn is_visible_output(&self) -> bool {
        matches!(
            self,
            StreamEvent::TextDelta(_)
                | StreamEvent::ToolCall(_)
                | StreamEvent::ToolCallDelta { .. }
        )
    }

    /// Any model token that resets the content sliding window.
    pub fn is_business_token(&self) -> bool {
        self.is_thinking() || self.is_visible_output()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_max_keeps_split_and_cumulative_fields() {
        // Anthropic-style split: input early, cumulative output across later deltas.
        let mut u = TokenUsage::default();
        u.merge_max(TokenUsage {
            prompt: 100,
            completion: 0,
            cached: 10,
        }); // message_start
        u.merge_max(TokenUsage {
            prompt: 0,
            completion: 20,
            cached: 0,
        }); // message_delta
        u.merge_max(TokenUsage {
            prompt: 0,
            completion: 50,
            cached: 0,
        }); // message_delta (cumulative)
        assert_eq!(
            u,
            TokenUsage {
                prompt: 100,
                completion: 50,
                cached: 10
            },
            "split fields are kept and cumulative output is not double-counted"
        );

        // OpenAI-style single cumulative event: merge is a no-op equivalent.
        let mut o = TokenUsage::default();
        o.merge_max(TokenUsage {
            prompt: 200,
            completion: 30,
            cached: 5,
        });
        assert_eq!(
            o,
            TokenUsage {
                prompt: 200,
                completion: 30,
                cached: 5
            }
        );
    }
}

#[cfg(test)]
mod overflow_tests {
    use super::ProviderError;

    fn err(http: Option<u16>, code: Option<&str>, msg: &str) -> ProviderError {
        ProviderError {
            retryable: false,
            resumable: false,
            message: msg.into(),
            http_status: http,
            code: code.map(Into::into),
            retry_after_secs: None,
        }
    }

    #[test]
    fn openai_code_is_overflow() {
        assert!(err(Some(400), Some("context_length_exceeded"), "...").is_context_overflow());
    }
    #[test]
    fn anthropic_message_is_overflow() {
        assert!(err(
            Some(400),
            None,
            "prompt is too long: 250000 tokens > 200000"
        )
        .is_context_overflow());
    }
    #[test]
    fn generic_400_context_message_is_overflow() {
        assert!(err(
            Some(400),
            None,
            "This model's maximum context length is 8192 tokens"
        )
        .is_context_overflow());
    }
    #[test]
    fn auth_and_model_errors_are_not_overflow() {
        assert!(!err(Some(401), Some("invalid_api_key"), "bad key").is_context_overflow());
        assert!(!err(Some(400), Some("model_not_found"), "no such model").is_context_overflow());
    }
    #[test]
    fn retryable_429_is_not_overflow() {
        assert!(!err(Some(429), None, "rate limited").is_context_overflow());
    }
    #[test]
    fn detects_gateway_over_limit_shapes() {
        // Bailian / Tencent shape.
        assert!(err(
            Some(400),
            None,
            "<400> InvalidParameter: Range of input length should be [1, 1000000]."
        )
        .is_context_overflow());
        assert!(err(Some(400), None, "maximum prompt length is 200000").is_context_overflow());
        assert!(err(
            Some(400),
            None,
            "too large for model with 8192 maximum context length"
        )
        .is_context_overflow());
        // Gemini / Vertex shape (real 400 body, counts included).
        assert!(err(
            Some(400),
            None,
            "The input token count (5911388) exceeds the maximum number of tokens allowed (1048576)."
        )
        .is_context_overflow());
        assert!(err(
            Some(400),
            None,
            "The input token count (154364) exceeds the maximum number of tokens allowed (131072) for model 'gemini-2.5-flash'."
        )
        .is_context_overflow());
        // Output-generation limits are NOT context overflow (real Vertex wording).
        assert!(!err(
            Some(400),
            None,
            "Unable to submit request because it has a maxOutputTokens value of 65536 but the supported range is from 1 (inclusive) to 65536 (exclusive). Update the value and try again."
        )
        .is_context_overflow());
        // Unrelated 400s stay false — including near-miss substrings of the tightened needles.
        assert!(!err(Some(400), Some("model_not_found"), "no such model").is_context_overflow());
        assert!(!err(Some(400), None, "input length must be positive").is_context_overflow());
        assert!(!err(
            Some(400),
            None,
            "payload too large for model without streaming"
        )
        .is_context_overflow());
        // HTTP 413 payload / context overflow (Cloudflare Workers AI / gateways).
        assert!(err(Some(413), None, "Payload Too Large").is_context_overflow());
        assert!(
            err(Some(413), None, "exceeded this model context window limit").is_context_overflow()
        );
        assert!(err(Some(400), None, "Prompt 超长").is_context_overflow());
        // Rate-limit / throttling wording containing "too many tokens" must NOT trigger compaction.
        assert!(
            !err(Some(429), None, "Too many tokens per day, please wait").is_context_overflow()
        );
        assert!(
            !err(Some(400), None, "Too many tokens per day, please wait").is_context_overflow()
        );
        assert!(!err(Some(400), None, "max_tokens must be less than 8192").is_context_overflow());
        // HTTP 400 auth errors (Google AI Studio / xAI) must be flagged non-compat auth errors.
        assert!(err(Some(400), Some("API_KEY_INVALID"), "API key not valid")
            .is_auth_or_non_compat_client_error());
        assert!(err(Some(400), None, "Incorrect API key provided: sk-xxx")
            .is_auth_or_non_compat_client_error());
    }
}
