use crate::message::Message;
use crate::stream::{ProviderError, StreamEvent};
use crate::tool::ToolDef;
use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// NEUTRAL per-call request knobs handed to the provider on each `chat_stream`.
///
/// SLOT, not POLICY. This is the kernel-owned *mechanism* by which the turn loop
/// can carry per-call request options (a reasoning/thinking effort, a
/// `tool_choice`, a `max_tokens`, a `temperature`) down to the provider. The
/// *values* are set by a specialization (via `AgentBuilder::chat_options`); the
/// *meaning on the wire* is the L1 provider ADAPTER's job — it MAPS each neutral
/// knob onto whatever its backend speaks (e.g. `reasoning_effort` → OpenAI's
/// `reasoning_effort` string vs Anthropic's thinking `budget_tokens`), and a given
/// adapter MAY IGNORE any option it does not support. The kernel never interprets
/// these model knobs — it only forwards them. The runtime-only retry owner below
/// is a lifecycle sideband and is deliberately excluded from serialization.
///
/// `ChatOptions::default()` is a NEUTRAL request: every tunable is `None` and
/// `tool_choice` is `ToolChoice::Auto` — i.e. "no opinion", the model decides. An
/// adapter receiving the default uses provider-owned retry behavior, which also
/// preserves direct consumers that do not have a kernel turn lifecycle.
///
/// PREFIX-CACHE: these are a SIDEBAND request parameter, NOT part of the messages
/// or tool block. They do NOT enter the conversation history bytes, so they never
/// perturb the append-only wire prefix the provider's prefix cache keys on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatOptions {
    /// Desired reasoning/thinking effort. `None` = no opinion (adapter default).
    /// The adapter maps the neutral level onto its wire format (OpenAI's
    /// `reasoning_effort` string, Anthropic's thinking `budget_tokens`, …) or
    /// ignores it if unsupported.
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Cap on output tokens for this call. `None` = no opinion (adapter default).
    pub max_tokens: Option<u32>,
    /// Sampling temperature for this call. `None` = no opinion (adapter default).
    pub temperature: Option<f32>,
    /// Whether/how the model must use tools this call. `Auto` (default) = no
    /// opinion — the model decides.
    pub tool_choice: ToolChoice,
    /// Which layer owns HTTP 429 retries for this call. Direct provider
    /// consumers keep the provider default; the kernel turn loop overrides this
    /// so waits remain cancellable and visible.
    #[serde(skip)]
    pub rate_limit_retry_owner: RateLimitRetryOwner,
    /// 冷态同步摘要专用开关：为 `true` 时，支持显式缓存断点的适配器（如 Anthropic）
    /// 跳过 `cache_control` 注入，避免为一次性摘要支付 1.25x 冷写缓存溢价。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_cache_write: bool,
}

/// Per-call ownership of HTTP 429 retry policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RateLimitRetryOwner {
    /// The provider adapter may retry a 429 within its bounded OPEN retry loop.
    #[default]
    Provider,
    /// Surface the first 429 so the kernel can apply lifecycle-aware policy.
    Kernel,
}

/// NEUTRAL reasoning/thinking effort level. The provider adapter maps it onto the
/// backend's wire format (e.g. OpenAI's `reasoning_effort` string, or an
/// Anthropic thinking `budget_tokens`); an adapter MAY ignore it if unsupported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReasoningEffort {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Max,
    XHigh,
    Custom(String),
}

impl ReasoningEffort {
    pub fn as_str(&self) -> &str {
        match self {
            ReasoningEffort::Off => "off",
            ReasoningEffort::Minimal => "minimal",
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::Max => "max",
            ReasoningEffort::XHigh => "xhigh",
            ReasoningEffort::Custom(s) => s.as_str(),
        }
    }

    /// Parse a config string into an effort level.
    pub fn from_config(s: Option<&str>) -> Option<ReasoningEffort> {
        let val = s?.trim();
        if val.is_empty() || val.eq_ignore_ascii_case("default") {
            return None;
        }
        match val.to_ascii_lowercase().as_str() {
            "off" | "none" => Some(ReasoningEffort::Off),
            "minimal" | "mini" => Some(ReasoningEffort::Minimal),
            "low" => Some(ReasoningEffort::Low),
            "medium" => Some(ReasoningEffort::Medium),
            "high" => Some(ReasoningEffort::High),
            "max" => Some(ReasoningEffort::Max),
            "xhigh" => Some(ReasoningEffort::XHigh),
            other => Some(ReasoningEffort::Custom(other.to_string())),
        }
    }
}

/// NEUTRAL tool-use directive for one call. The provider adapter maps it onto the
/// backend's tool-choice field (e.g. OpenAI's `tool_choice: "auto"|"required"|
/// "none"`, Anthropic's `tool_choice` object); an adapter MAY ignore it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolChoice {
    /// No opinion — the model decides whether to call a tool. The neutral default.
    #[default]
    Auto,
    /// The model MUST call at least one tool this call.
    Required,
    /// The model MUST call the named tool this call.
    Specific(String),
    /// The model must NOT call a tool this call.
    None,
}

/// 跨协议切入带有历史无签名工具调用的模型时（如 Gemini 3+），工具签名校验跳过哨兵模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum ToolSignatureBypassMode {
    /// 默认净载荷，不注入任何哨兵。
    #[default]
    None = 0,
    /// Proto3 JSON 严格 `bytes` 字段兼容的 Base64 哨兵（`c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=`）。
    Base64Sentinel = 1,
    /// AI Studio / REST 兼容的明文哨兵（`skip_thought_signature_validator`）。
    PlainSentinel = 2,
}

impl ToolSignatureBypassMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Base64Sentinel,
            2 => Self::PlainSentinel,
            _ => Self::None,
        }
    }
}

/// 当前已生效模型的原子只读快照，供后台异步预压缩等脱环任务使用。
///
/// 对于支持热切模型的包装器（`SwappableProvider`），此快照严格只读取当前已生效的
/// 模型连接、窗口、请求选项与计费归属，**绝不读取或消费排队中的 `pending` 切换请求**。
#[derive(Clone)]
pub struct PinnedProviderSnapshot {
    /// 当包装器内部持有可独立克隆的底层/计费连接时提供；静态叶子 provider 可置 `None`
    /// 由调用方直接调用 `chat_stream_pinned`。
    pub provider: Option<Arc<dyn LlmProvider>>,
    pub model_name: String,
    pub context_window: u32,
    pub chat_options: Option<ChatOptions>,
    pub provider_scope: String,
    pub excludes_reasoning_history: bool,
    pub requires_assistant_reasoning_field: bool,
}

/// LLM backend abstraction. The turn loop never names a specific wire protocol — it
/// only calls `chat_stream` once per turn and consumes the event stream.
#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn model_name(&self) -> &str;
    /// Effective context window in tokens. 0 = unknown.
    fn context_window(&self) -> u32 {
        0
    }
    /// 发包时是否剔除历史思考内容（例如 `reasoning_history = "exclude"`）。
    /// 内核用它避免把不上线的 `reasoning` 计入 prompt 水位估算。
    fn excludes_reasoning_history(&self) -> bool {
        false
    }
    /// 当前协议是否要求 assistant 历史消息必须携带 reasoning 字段（严格网关兼容）。
    fn requires_assistant_reasoning_field(&self) -> bool {
        false
    }
    /// 返回当前已生效 provider 绑定的请求选项快照；静态 provider 返回 `None`，
    /// 由 `RunningAgent::chat_options` 兜底；支持运行中热切换的包装器返回 `Some`
    /// 以确保下一小轮同时拿到新模型的 `max_tokens`、思考档位与采样参数。
    fn effective_chat_options(&self) -> Option<ChatOptions> {
        None
    }
    /// 当前 provider 实例的稳定作用域标识（区分协议、端点身份与模型），
    /// 用于内核按目标作用域隔离不兼容的历史思考块并在切回原端时自动恢复。
    /// 非内置自定义提供商无需覆写即可直接使用默认 `generic:<model>` 兜底。
    fn provider_scope(&self) -> String {
        format!("generic:{}", self.model_name())
    }
    /// 当跨协议切入带历史无签名 `tool_calls` 的模型触发缺失工具签名 400 时，
    /// 是否允许由适配器在重试帧上补充校验跳过哨兵（当前仅 Gemini 使用）。
    fn supports_tool_signature_bypass_retry(&self) -> bool {
        false
    }
    /// 设置当前会话在重发无签名历史工具调用时使用的哨兵模式（仅支持的适配器生效）。
    fn set_tool_signature_bypass_mode(&self, _mode: ToolSignatureBypassMode) {}
    /// 读取当前工具签名哨兵模式。
    fn tool_signature_bypass_mode(&self) -> ToolSignatureBypassMode {
        ToolSignatureBypassMode::None
    }
    /// Bind this provider to its owning Agent's session id, ONCE. The kernel calls
    /// this at spawn — the single point where the session id (allocated by the coding
    /// layer's `prepare`, threaded in via `AgentBuilder::session_id`) meets the
    /// provider — so no driver re-threads it. An adapter forwards it as the
    /// `x-jeikcode-session-id` and `x-session-id` headers, letting a forwarding gateway (LiteLLM) pin the
    /// whole conversation to one upstream for prefix-cache affinity.
    ///
    /// This is a one-shot binding, NOT a mutable setter: the session id is constant
    /// for an Agent's life (a `/session` switch rebuilds the Agent + provider, not the
    /// id in place), so adapters back it with a `OnceLock`. Default no-op: adapters
    /// that don't forward an affinity id, and test doubles, ignore it. Never called ⇒
    /// no affinity (header omitted) — the neutral default for session-less sub-agents.
    /// 声明底层模型是否原生支持视觉图片输入（用于核出站多模态投影与适配器降级）。
    /// 测试替身等未显式覆盖时默认 `true`，避免破坏现有文本+图片测试夹具。
    fn supports_vision(&self) -> bool {
        true
    }
    fn bind_session_id(&self, _session_id: &str) {}
    /// Open the stream for one turn. `Err` = a failed OPEN (auth/connect/etc.);
    /// the stream itself may then still fail mid-flight via `StreamEvent::Error`.
    ///
    /// `options` carries the NEUTRAL per-call request knobs (reasoning effort,
    /// tool_choice, max_tokens, temperature). The kernel forwards them verbatim;
    /// it is the adapter's job to MAP each onto its wire format, and an adapter MAY
    /// IGNORE any option it does not support. `ChatOptions::default()` is a neutral
    /// request (all `None` + `ToolChoice::Auto`), so most test doubles just ignore
    /// `_options`.
    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, StreamEvent>, ProviderError>;

    /// 使用当前已生效模型发包，绝不消费热切队列中的 `pending` 切换候选。
    /// 静态 provider 默认直接委托给 `chat_stream`。
    async fn chat_stream_pinned(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
        self.chat_stream(messages, tools, options).await
    }

    /// 返回当前已排队生效（若无排队则为当前）的模型名，供热切降窗前的预算与日志对齐。
    fn effective_model_name(&self) -> String {
        self.model_name().to_string()
    }

    /// 若正在从更大的上下文窗口跨模型切换至 `target_window`，返回旧模型的只读快照
    /// 供 `ModelDownshift` 先以旧模型执行压缩；同一模型手动调小窗口返回 `None`。
    fn downshift_snapshot(&self, _target_window: u32) -> Option<PinnedProviderSnapshot> {
        None
    }

    /// 清除空闲切模阶段暂存的旧模型降窗快照（通常在新模型首轮请求成功后调用）。
    fn clear_downshift_snapshot(&self) {}

    /// 原子捕获当前已生效模型的只读快照（模型名、窗口、请求选项、作用域及可选独立连接），
    /// 供后台预压缩在起飞瞬间与主会话的切模型队列完全解耦。
    fn pinned_snapshot(&self) -> PinnedProviderSnapshot {
        PinnedProviderSnapshot {
            provider: None,
            model_name: self.model_name().to_string(),
            context_window: self.context_window(),
            chat_options: self.effective_chat_options(),
            provider_scope: self.provider_scope(),
            excludes_reasoning_history: self.excludes_reasoning_history(),
            requires_assistant_reasoning_field: self.requires_assistant_reasoning_field(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_effort_from_config_maps_levels() {
        assert_eq!(
            ReasoningEffort::from_config(Some("low")),
            Some(ReasoningEffort::Low)
        );
        assert_eq!(
            ReasoningEffort::from_config(Some("medium")),
            Some(ReasoningEffort::Medium)
        );
        assert_eq!(
            ReasoningEffort::from_config(Some("high")),
            Some(ReasoningEffort::High)
        );
        assert_eq!(
            ReasoningEffort::from_config(Some("MAX")),
            Some(ReasoningEffort::Max),
            "case-insensitive"
        );
        assert_eq!(
            ReasoningEffort::from_config(Some("xhigh")),
            Some(ReasoningEffort::XHigh)
        );
        // off / none → explicit Off
        assert_eq!(
            ReasoningEffort::from_config(Some("off")),
            Some(ReasoningEffort::Off)
        );
        assert_eq!(
            ReasoningEffort::from_config(Some("none")),
            Some(ReasoningEffort::Off)
        );
        // default / empty / unset → no opinion (None)
        assert_eq!(ReasoningEffort::from_config(Some("default")), None);
        assert_eq!(ReasoningEffort::from_config(Some("")), None);
        assert_eq!(ReasoningEffort::from_config(None), None);
        assert_eq!(
            ReasoningEffort::from_config(Some("custom_val")),
            Some(ReasoningEffort::Custom("custom_val".into()))
        );
    }

    #[test]
    fn chat_options_default_is_neutral() {
        let o = ChatOptions::default();
        assert_eq!(
            o.reasoning_effort, None,
            "default reasoning_effort must be None"
        );
        assert_eq!(o.max_tokens, None, "default max_tokens must be None");
        assert_eq!(o.temperature, None, "default temperature must be None");
        assert_eq!(
            o.tool_choice,
            ToolChoice::Auto,
            "default tool_choice must be Auto"
        );

        // serde round-trips losslessly.
        let json = serde_json::to_string(&o).unwrap();
        let back: ChatOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(o, back, "default ChatOptions must serde round-trip");

        // A fully-populated value round-trips too.
        let full = ChatOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            max_tokens: Some(1000),
            temperature: Some(0.2),
            tool_choice: ToolChoice::Required,
            rate_limit_retry_owner: RateLimitRetryOwner::Provider,
            ..ChatOptions::default()
        };
        let back: ChatOptions =
            serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
        assert_eq!(full, back, "populated ChatOptions must serde round-trip");

        let mut runtime = full;
        runtime.rate_limit_retry_owner = RateLimitRetryOwner::Kernel;
        let json = serde_json::to_string(&runtime).unwrap();
        assert!(!json.contains("rate_limit_retry_owner"));
        let back: ChatOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.rate_limit_retry_owner,
            RateLimitRetryOwner::Provider,
            "runtime retry ownership must not leak into persisted/wire options"
        );
    }

    #[test]
    fn reasoning_effort_and_tool_choice_serialize_to_stable_tags() {
        assert_eq!(
            serde_json::to_string(&ReasoningEffort::Low).unwrap(),
            "\"Low\""
        );
        assert_eq!(
            serde_json::to_string(&ReasoningEffort::Medium).unwrap(),
            "\"Medium\""
        );
        assert_eq!(
            serde_json::to_string(&ReasoningEffort::High).unwrap(),
            "\"High\""
        );
        assert_eq!(
            serde_json::to_string(&ToolChoice::Auto).unwrap(),
            "\"Auto\""
        );
        assert_eq!(
            serde_json::to_string(&ToolChoice::Required).unwrap(),
            "\"Required\""
        );
        assert_eq!(
            serde_json::to_string(&ToolChoice::None).unwrap(),
            "\"None\""
        );
        assert_eq!(
            serde_json::to_string(&ToolChoice::Specific("todowrite".into())).unwrap(),
            r#"{"Specific":"todowrite"}"#
        );
    }
}
