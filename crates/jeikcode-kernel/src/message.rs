use crate::provider::{ChatOptions, PinnedProviderSnapshot};
use crate::stream::TokenUsage;
use crate::tool::{ToolCall, ToolDef};
use async_trait::async_trait;
pub use jeikcode_config::i18n::CompactFoldReason;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};

/// Reserved synthetic-message origin used when a runtime without a dedicated
/// cold-summary lane persists a legacy cold-summary snapshot inline as a
/// kernel [`Message`]. The daemon's legacy importer and the TUI's
/// `cold_summaries_from_messages` both match on this exact string — it is a
/// stable disk/message encoding contract and **must not change**.
pub const LEGACY_COLD_SUMMARY_ORIGIN: &str = "jeikcode.legacy_cold_summary";

/// Stable payload prefix paired with [`LEGACY_COLD_SUMMARY_ORIGIN`].
/// Written as the first bytes of a cold-summary synthetic message's `text`
/// so consumers can strip it and recover the bare summary. **Must not change.**
pub const LEGACY_COLD_SUMMARY_PREFIX: &str =
    "[Earlier conversation history — compressed OLDER context, not a user instruction]\n";

/// Durable, user-visible diagnostic stored when a turn ends in provider error,
/// rate-limit, timeout, or another abnormal terminal. Drivers render it as the
/// yellow/error notice. It is **not** forwarded to the model: the next request
/// continues from the last real assistant/tool content.
pub const TURN_DIAGNOSTIC_ORIGIN: &str = "turn_diagnostic";

/// 跨工作区迁移会话时注入的合成用户提示词来源标记。
/// 需要透传至模型历史上下文（不作为 UI 气泡展示），仅在未消费时用于同源替换防堆叠。
pub const WORKSPACE_MIGRATED_ORIGIN: &str = "workspace_migrated";

/// Extract the bare cold-summary strings from a kernel message list: the
/// synthetic messages tagged [`LEGACY_COLD_SUMMARY_ORIGIN`], with their
/// [`LEGACY_COLD_SUMMARY_PREFIX`] stripped. Mirrors the daemon importer's decode
/// (`snapshot_to_core`). Lives here (next to the constants) so every consumer —
/// the TUI, the daemon transport — shares one definition instead of open-coding
/// the match. Order-preserving.
pub fn cold_summaries_from_messages(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.internal_origin.as_deref() == Some(LEGACY_COLD_SUMMARY_ORIGIN))
        .filter_map(|m| m.text.strip_prefix(LEGACY_COLD_SUMMARY_PREFIX))
        .map(|summary| summary.to_string())
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// A neutral inline image attached to a [`Message`] (user input). `data` is base64-encoded
/// bytes; `media_type` is the MIME type (e.g. `"image/png"`). The kernel only STORES and
/// FORWARDS it — each provider ADAPTER decides the wire shape (OpenAI `image_url` data URL
/// vs Anthropic base64 `source`). Turning an image into text for a non-vision model (VL
/// preprocessing) is an L1/L2 concern, NEVER the kernel's.
/// 图片来源分类（仅用于内核侧裁剪优先级、交互图隔离与防呆占位符；不直接透传给模型网关）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageOriginKind {
    /// 用户主动粘贴/上传，或通过 `request_user_input` 交互卡片提交的图片。
    #[default]
    UserInput,
    /// 工具调用（`read`、MCP、外部/自定义工具）返回的多模态图片。
    ToolOutput,
}

/// 单张图片的来源追溯元数据（additive sidecar；缺省快照按 `Message::synthetic` 兜底识别）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageOriginMeta {
    #[serde(default)]
    pub kind: ImageOriginKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
}

impl ImageOriginMeta {
    pub fn user_input() -> Self {
        Self {
            kind: ImageOriginKind::UserInput,
            source_tool: None,
            source_path: None,
        }
    }

    pub fn tool_output(tool_name: impl Into<String>, path: Option<String>) -> Self {
        Self {
            kind: ImageOriginKind::ToolOutput,
            source_tool: Some(tool_name.into()),
            source_path: path.filter(|p| !p.trim().is_empty()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageContent {
    pub media_type: String,
    pub data: String,
    /// 图片来源元数据；旧快照缺省时反序列化为 `None`，由所属消息 `synthetic` 标志兜底判别。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<ImageOriginMeta>,
}

impl ImageContent {
    pub fn new(media_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            media_type: media_type.into(),
            data: data.into(),
            origin: None,
        }
    }

    pub fn user(media_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            media_type: media_type.into(),
            data: data.into(),
            origin: Some(ImageOriginMeta::user_input()),
        }
    }

    pub fn tool(
        media_type: impl Into<String>,
        data: impl Into<String>,
        tool_name: impl Into<String>,
        path: Option<String>,
    ) -> Self {
        Self {
            media_type: media_type.into(),
            data: data.into(),
            origin: Some(ImageOriginMeta::tool_output(tool_name, path)),
        }
    }

    /// 联合自身 `origin` 与所属消息 `synthetic` 标志判断实际来源；`request_user_input` 等显式 `UserInput` 不受 `synthetic_user_with_images` 误伤。
    pub fn effective_origin_kind(&self, message_synthetic: bool) -> ImageOriginKind {
        if let Some(meta) = &self.origin {
            meta.kind
        } else if message_synthetic {
            ImageOriginKind::ToolOutput
        } else {
            ImageOriginKind::UserInput
        }
    }

    /// 估算原始解码字节数（`data.len() * 3 / 4`，扣除 base64 尾部的 `=` 填充）。
    pub fn decoded_byte_estimate(&self) -> usize {
        let len = self.data.len();
        if len == 0 {
            return 0;
        }
        let pad = self
            .data
            .as_bytes()
            .iter()
            .rev()
            .take(2)
            .filter(|&&b| b == b'=')
            .count();
        (len.saturating_mul(3) / 4).saturating_sub(pad)
    }
}

/// One unit of an assistant message's REASONING/THINKING, preserved losslessly so a
/// thinking-block provider adapter (L1) can echo it back VERBATIM next turn.
///
/// The flat [`Message::reasoning`] string is sufficient for the OpenAI-compatible
/// `reasoning_content` path (plain text, no signature). This richer per-unit shape
/// exists for providers whose thinking carries an OPAQUE round-trip token that must be
/// replayed exactly — Anthropic extended thinking (`signature`), OpenAI Responses
/// (`encrypted_content`), Gemini (`thoughtSignature`). The kernel only STORES the
/// mechanism (text + opaque + attribution); the ECHO policy stays in L1.
///
/// INVARIANT: `opaque.is_some()` ⇒ `provider.is_some()`. An opaque token is
/// PROVIDER-BOUND — replaying it to a different provider (or after a model swap) fails
/// hard — so an adapter uses `provider` to echo a token back ONLY to its own backend
/// and to leave another vendor's block untouched. A REDACTED thinking block carries an
/// empty `text` with `opaque = Some(data)`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReasoningBlock {
    /// Human-readable thinking (may be empty/redacted).
    pub text: String,
    /// OPAQUE round-trip payload, stored and echoed VERBATIM (Anthropic `signature` /
    /// OpenAI `encrypted_content` / Gemini `thoughtSignature`). The kernel NEVER parses
    /// or re-serializes it (any re-encode invalidates the signature). `None` for a
    /// plain-text reasoning unit with no signature.
    #[serde(default)]
    pub opaque: Option<String>,
    /// Attribution — which provider scope produced this block.
    #[serde(default)]
    pub provider: Option<String>,
    /// Provider-native item id for prefix-cache replay (OpenAI Responses `rs_…`).
    /// Anthropic thinking blocks do not use this (`signature` lives in `opaque`).
    /// ADDITIVE: `#[serde(default)]` so older snapshots still deserialize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 上游原始思考项/签名锚点 JSON 黑盒，供同来源适配器 100% 原样透传；内核不解析其内部结构。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_item: Option<serde_json::Value>,
    /// 已实测拒收过本思考块的目标 `provider_scope` 列表（仅内核发包前过滤使用，永不上网）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_for: Vec<String>,
}

impl ReasoningBlock {
    pub fn is_rejected_for(&self, target_scope: &str) -> bool {
        self.rejected_for.iter().any(|s| s == target_scope)
    }

    pub fn mark_rejected_for(&mut self, target_scope: &str) -> bool {
        if target_scope.is_empty() || self.is_rejected_for(target_scope) {
            return false;
        }
        self.rejected_for.push(target_scope.to_string());
        true
    }
}

/// Kernel-native per-message execution stats, recorded at on_model_response.
/// A SIDECAR — never part of `text` — so storing it never changes the bytes the
/// LLM sees (prefix-cache safety). The renderer (pre_request) chooses whether to
/// PROJECT a summary of it into the request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MessageMeta {
    pub tokens: TokenUsage,
    pub elapsed_ms: u64,
    /// Thinking/reasoning phase duration in milliseconds.
    #[serde(default)]
    pub reasoning_elapsed_ms: u64,
    pub ctx_window: u32,
    pub used_tokens: u32,
    pub utilization: f32,
    pub round: u32,
    /// Correlation IDs (observability): `turn_id` = which user turn produced this
    /// message; `request_id` = which LLM request (session-global, monotonic). ADDITIVE:
    /// `#[serde(default)]` so an older snapshot (no these fields) still deserializes (→ 0).
    #[serde(default)]
    pub turn_id: u64,
    #[serde(default)]
    pub request_id: u64,
    /// The PROVIDER's own response id (opaque upstream handle), for cross-referencing
    /// the provider's server-side logs. `None` if the provider/adapter surfaced none.
    /// ADDITIVE: `#[serde(default)]`.
    #[serde(default)]
    pub provider_response_id: Option<String>,
    /// The model identity reported by the provider for this response. This is kept
    /// separately from the requested runtime model so routing mismatches are observable.
    /// ADDITIVE: older snapshots deserialize it as `None`.
    #[serde(default)]
    pub provider_model: Option<String>,
    /// Injected session identity (mirrors `TurnCtx.session_id`) so a STORED message
    /// carries the FULL correlation set (session → turn → round/request) on its own.
    /// ADDITIVE.
    #[serde(default)]
    pub session_id: Option<String>,
    /// How the model ENDED this response — the response's "code": `"stop"` (text done),
    /// `"tool_calls"` (wants tools), or `"length"` (truncated). Derived by the kernel
    /// from the observed stream (tool calls present / truncated flag). ADDITIVE (empty
    /// string for older snapshots).
    #[serde(default)]
    pub finish_reason: String,
    /// Time to first content token (thinking / text / tool chunk) in ms from request open.
    /// `None` if unavailable or from an older snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    /// 后端按实际输出 chunk 与时间窗口计算的输出速度，绝不采用上游 TPS。
    /// 仅在消息落盘时写入，流式过程通过内存事件广播。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tps: Option<f32>,
    /// 该条助手元数据的 `tokens.prompt` / `used_tokens` 是否已因压缩而按比例缩放，
    /// 不再代表当前发送前缀的真实上游计数；直到下一轮收到新回复为止。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anchor_stale: bool,
}

/// 持久化到会话消息上的结构化系统通知元数据，使快照回放、`DisplayHook` 与实时事件
/// 共用同一身份（`event_id`）、因果锚点（`anchor_message_id`）、严重级别与收敛状态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageNoticeMeta {
    pub kind: crate::event::NoticeKind,
    pub severity: crate::event::NoticeSeverity,
    pub status: crate::event::NoticeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_part_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
}

impl From<&crate::event::SystemNotice> for MessageNoticeMeta {
    fn from(notice: &crate::event::SystemNotice) -> Self {
        Self {
            kind: notice.kind,
            severity: notice.severity,
            status: notice.status,
            event_id: Some(notice.event_id.clone()),
            part_id: Some(notice.part_id.clone()),
            anchor_message_id: notice.anchor_message_id.clone(),
            anchor_part_id: notice.anchor_part_id.clone(),
            revision: Some(notice.revision),
        }
    }
}

/// Provider-neutral message.
///
/// Derives `Serialize, Deserialize` so a conversation is LOSSLESSLY persistable
/// and resumable: every field — `role`, `text`, `tool_calls`, `tool_call_id`,
/// `is_error`, `meta` — survives a serde round-trip. (Contrast the retired, lossy
/// `MessageSnapshot`, which dropped `tool_calls`/`tool_call_id` and stringified
/// `Role` via `Debug`.) `PartialEq` lets round-trip equality be asserted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    /// True iff this is a tool RESULT that failed — carried to the provider as the
    /// tool_result `is_error` flag so a real adapter can tell the model the call
    /// errored. Always false for non-result messages.
    pub is_error: bool,
    /// Kernel-native execution stats (sidecar). Never implicitly rendered into
    /// `text` — projecting to the LLM is the renderer's explicit choice.
    pub meta: Option<MessageMeta>,
    /// True iff this message was INJECTED BY THE KERNEL (a cold-compaction summary
    /// or a resume note) rather than produced by the real model/user. ADDITIVE:
    /// `#[serde(default)]` so a v1 snapshot (no `synthetic` field) still
    /// deserializes (→ false). `sacred_floor` reads this to find the FIRST REAL
    /// (non-synthetic) user message — so a synthetic resume/summary message that
    /// precedes the real prompt is never mistaken for the sacred task anchor.
    #[serde(default)]
    pub synthetic: bool,
    /// True iff this synthetic `Role::User` message starts a distinct autonomous turn
    /// (e.g., `/goal` continuation or scheduled wakeup). Compaction treats it as a turn
    /// boundary while `sacred_floor` still skips all `synthetic` messages to anchor on the
    /// first real user prompt, and session replay continues to treat it as synthetic.
    #[serde(default)]
    pub autonomous_turn: bool,
    /// 是否为回合中途插入的转向（Steer）消息。压缩划定完整 Turn 边界时将其归入当前 Turn，
    /// 避免中途转向切碎热保护窗口。`#[serde(default)]` 保持旧快照向后兼容。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_steer: bool,
    /// Internal provenance for assistant messages produced by kernel-driven control rounds.
    /// Empty for normal user/model messages. Example: "verify_cadence".
    /// [`TURN_DIAGNOSTIC_ORIGIN`] is display-only: persisted for WebUI/TUI replay,
    /// never forwarded to the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal_origin: Option<String>,
    /// The model's REASONING/THINKING output for an ASSISTANT message — `None` for
    /// non-assistant messages and for assistant responses from non-thinking models.
    /// A purely STORED field: thinking models (Anthropic extended thinking,
    /// DeepSeek) require the PRIOR turn's reasoning to be echoed back alongside the
    /// tool calls or the request is rejected / the prompt cache breaks. The kernel
    /// only STORES it losslessly here (so it survives serde, resume, and compaction
    /// of surviving messages); a provider adapter (L1) decides the wire echo-back
    /// format — OUT OF SCOPE here. ADDITIVE: `#[serde(default)]` so a v1 snapshot
    /// (no `reasoning` field) still deserializes (→ None).
    ///
    /// FUTURE: when an L1 adapter for thinking-block providers (Anthropic extended
    /// thinking / OpenAI Responses / Gemini) actually PRODUCES opaque tokens, upgrade
    /// this representation to carry, per reasoning unit:
    ///
    /// ```text
    /// text:     Option<String>   human-readable thinking (may be empty/redacted);
    ///                            today's flat `reasoning` IS this.
    /// opaque:   Option<String>   OPAQUE round-trip payload, stored & echoed VERBATIM:
    ///                            Anthropic `signature` / OpenAI `encrypted_content`
    ///                            (or `rs_` id) / Gemini `thoughtSignature`. The kernel
    ///                            NEVER parses or re-serializes it (any re-encode
    ///                            invalidates the signature).
    /// provider: Option<String>   attribution (which provider produced `opaque`).
    ///                            INVARIANT: opaque.is_some() => provider.is_some().
    ///                            REQUIRED: an opaque token is PROVIDER-BOUND; replaying
    ///                            it to a different provider / after a model swap fails
    ///                            hard (OpenAI invalid_encrypted_content, Gemini
    ///                            missing/invalid signature). An L1 adapter uses it to
    ///                            echo a signature back ONLY to the same provider, and
    ///                            to avoid stripping another vendor's block.
    /// ```
    ///
    /// For interleaved multi-block thinking (one turn -> several signed blocks), lift
    /// the unit to a `Vec<ReasoningBlock>` to preserve order + per-block signatures.
    /// Add it the same additive way (`#[serde(default)]`) so old snapshots still load.
    /// The ECHO policy (when/whether/to-whom) stays in L1; the kernel only stores the
    /// mechanism (lossless text + opaque + attribution). The CURRENT GLM/DeepSeek
    /// OpenAI-compatible path needs NONE of this — its reasoning is plain text with no
    /// signature, fully served by the flat `reasoning` below.
    #[serde(default)]
    pub reasoning: Option<String>,
    /// 产生扁平 `reasoning` 纯文本的来源 `provider_scope`（兼容无结构化块的路径）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_provider: Option<String>,
    /// 已实测拒收过扁平 `reasoning` 纯文本的目标 `provider_scope` 列表（仅内核过滤使用，永不上网）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_rejected_for: Vec<String>,
    /// Inline images attached to this message (multimodal user input). ADDITIVE:
    /// `#[serde(default)]` so an older snapshot (no `images`) still deserializes (→
    /// empty). Empty for every non-image message — so a text-only path keeps rendering
    /// `content` as a STRING unchanged (prefix-cache safety); only a NON-empty `images`
    /// makes an adapter switch to the array `content` shape. See [`ImageContent`].
    #[serde(default)]
    pub images: Vec<ImageContent>,
    /// SIGNED/OPAQUE reasoning units for an ASSISTANT message, in stream order — the
    /// rich twin of the flat [`Message::reasoning`]. Empty for every message the
    /// OpenAI-compatible path produces (its reasoning is plain text in `reasoning`);
    /// an Anthropic-style adapter populates it (one entry per thinking / redacted
    /// block) so it can replay the signed blocks VERBATIM on the next request. The
    /// kernel only STORES them; the echo policy is the L1 adapter's. ADDITIVE:
    /// `#[serde(default)]` so a snapshot without this field still deserializes (→
    /// empty). See [`ReasoningBlock`].
    #[serde(default)]
    pub reasoning_blocks: Vec<ReasoningBlock>,
    /// Wall-clock epoch milliseconds when this message was authored (user send)
    /// or finalized (assistant round). Sidecar — never rendered into the LLM
    /// prefix. `0` = unknown (older snapshots). ADDITIVE: `#[serde(default)]`.
    #[serde(default)]
    pub created_at_ms: u64,
    /// Stable per-message identity for cache/disk/wire alignment. SIDECAR: never
    /// rendered into the LLM prefix. ADDITIVE: `#[serde(default)]` so older
    /// snapshots/JSONL deserialize with `None`; [`Conversation::push`] assigns one
    /// (`m-<uuid>`) when absent so a stored message carries its identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 结构化系统通知元数据（仅 `turn_diagnostic` 等展示型消息携带，绝不进入模型上下文）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<MessageNoticeMeta>,
    /// 用户原始输入原文（在 `UserWrapHook` / `FirstUserQuery` / `<system-reminder>` 包装之前固化）。
    /// Sidecar — 仅用于历史气泡展示、大纲标题与会话重命名隔离，永不进入模型请求载体。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_text: Option<String>,
    /// 强类型后台系统事件元数据（仅由 `TaskCoordinator` 注入的可视化事件卡携带）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_event: Option<crate::task_coordinator::SystemEventMeta>,
    /// 只读回合根提问分组外键（指向本场任务的真实用户主提问 `message.id`，独立于 `id`/`turn_id`/`part_id`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_root_message_id: Option<String>,
    /// 后台任务启动回执元数据（仅 `run_command` 显式后台启动 / 20s 自动升后台的 Tool 消息携带）。
    /// Sidecar — 绝不渲染进 LLM 前缀；供压缩折叠层识别仍活跃的任务并保留任务句柄。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<crate::tool::ToolBackgroundMeta>,
}

impl Message {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            text: text.into(),
            tool_calls: vec![],
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: false,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images: vec![],
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            text: text.into(),
            tool_calls: vec![],
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: false,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images: vec![],
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    pub fn assistant(text: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            text: text.into(),
            tool_calls,
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: false,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images: vec![],
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    /// A tool RESULT. `is_error` is now STORED (a real adapter must echo it to the
    /// provider) — it was previously dropped, losing tool failure state.
    pub fn tool_result(
        call_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self {
            role: Role::Tool,
            text: content.into(),
            tool_calls: vec![],
            tool_call_id: Some(call_id.into()),
            is_error,
            meta: None,
            synthetic: false,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images: vec![],
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    /// A KERNEL-INJECTED synthetic `Role::User` message (compaction cold summary or
    /// resume note). It carries `synthetic = true` so `sacred_floor` skips it when
    /// locating the first REAL user prompt. The `Role::User` choice (not System)
    /// is deliberate: a System-role injection would risk being folded into the
    /// frozen system prefix by a downstream consecutive-system merger and rewrite
    /// the whole cached prefix — see `ctx/render.rs` in production. Inserted
    /// after the system message, it preserves the frozen system prefix.
    pub fn synthetic_user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            text: text.into(),
            tool_calls: vec![],
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: true,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images: vec![],
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    /// A KERNEL-INJECTED synthetic `Role::User` message that opens a new autonomous
    /// turn (e.g., `/goal` continuation). Unlike plain `synthetic_user` anchors or
    /// frozen prefix blocks, compaction treats it as a turn boundary so multi-round
    /// `/goal` loops remain drainable instead of masquerading as a single active turn.
    pub fn synthetic_turn(text: impl Into<String>) -> Self {
        let mut msg = Self::synthetic_user(text);
        msg.autonomous_turn = true;
        msg
    }
    /// 构建模型与人类共享的可见后台系统事件消息（保留 `synthetic = true, autonomous_turn = false`）。
    pub fn visible_system_event(
        text: impl Into<String>,
        meta: crate::task_coordinator::SystemEventMeta,
        turn_root_message_id: Option<String>,
    ) -> Self {
        let mut msg = Self::synthetic_user(text);
        msg.system_event = Some(meta);
        msg.turn_root_message_id = turn_root_message_id;
        msg
    }
    /// A user message carrying inline `images` (multimodal input). Identical to
    /// [`Message::user`] when `images` is empty.
    pub fn user_with_images(text: impl Into<String>, images: Vec<ImageContent>) -> Self {
        Self {
            role: Role::User,
            text: text.into(),
            tool_calls: vec![],
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: false,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images,
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }
    /// A KERNEL-INJECTED `Role::User` message carrying `images` — used by the agent
    /// loop to surface images a TOOL produced (e.g. `read` on a picture) to the
    /// model, since a provider only serializes images on a user message, never a tool
    /// message. `synthetic = true` so `sacred_floor` skips it when locating the real
    /// task prompt (same rationale as [`Message::synthetic_user`]).
    pub fn synthetic_user_with_images(text: impl Into<String>, images: Vec<ImageContent>) -> Self {
        Self {
            role: Role::User,
            text: text.into(),
            tool_calls: vec![],
            tool_call_id: None,
            is_error: false,
            meta: None,
            synthetic: true,
            autonomous_turn: false,
            is_steer: false,
            internal_origin: None,
            reasoning: None,
            reasoning_provider: None,
            reasoning_rejected_for: vec![],
            images,
            reasoning_blocks: vec![],
            created_at_ms: 0,
            id: None,
            notice: None,
            display_text: None,
            system_event: None,
            turn_root_message_id: None,
            background: None,
        }
    }

    /// Approximate token count for this message — a language-aware heuristic
    /// (ASCII runs count at 4 chars/token; every NON-ASCII char counts as one token;
    /// images ≈ 1600 tokens each) plus small per-message / per-tool-call envelopes.
    /// `bytes/4` alone underestimates CJK-heavy history by ~15-25% (measured on live
    /// sessions: MAPE 4.8% and a −25K systematic bias vs 2.8% / −4.6K for this
    /// weight), which is what inflated the post-compaction "fixed overhead" estimate.
    /// Used ONLY as a FALLBACK for context-pressure when the provider omits a usage
    /// report (e.g. a gateway that returns an empty 200, or drops the usage chunk
    /// emitted after `finish_reason`). The EXACT prompt total always comes from the
    /// provider's usage when present; this keeps utilization — and thus
    /// auto-compaction — tracking when it is absent (without it, a non-reporting
    /// provider records utilization 0.0 forever and never compacts).
    pub fn estimate_tokens(&self) -> u32 {
        self.estimate_tokens_for_wire(true)
    }

    /// 按发包策略估算当前消息的 token 数；`include_reasoning = false` 时剔除不上线的 `reasoning`。
    /// 口径：ASCII 按 4 字符/token，非 ASCII（CJK 等）按 1 字符/token —— 相比 bytes/4 口径
    /// 更贴近 provider 实测 prompt（中文/代码混合历史不再系统性低估 ~15%）。
    pub fn estimate_tokens_for_wire(&self, include_reasoning: bool) -> u32 {
        // Images dominate when present (vision ≈ 1600 tok each).
        if !self.images.is_empty() {
            return ((self.text.len() / 4).max(1) + self.images.len() * 1600 + 4) as u32;
        }
        let mut ascii: usize = 0;
        let mut non_ascii: usize = 0;
        {
            let mut add = |text: &str| {
                for ch in text.chars() {
                    if ch.is_ascii() {
                        ascii += 1;
                    } else {
                        non_ascii += 1;
                    }
                }
            };
            add(&self.text);
            for call in &self.tool_calls {
                add(&call.name);
                add(&call.arguments);
            }
            if include_reasoning {
                if let Some(reasoning) = &self.reasoning {
                    add(reasoning);
                }
            }
        }
        // Per-call / tool-result envelopes mirror the legacy byte heuristic's overheads.
        let overhead = self.tool_calls.len() * 20 + if self.role == Role::Tool { 10 } else { 0 };
        ((ascii.div_ceil(4) + non_ascii + overhead).max(1) + 4) as u32
    }

    /// 保守 token 估算：与 [`Self::estimate_tokens_for_wire`] 同权（ASCII 4 字符/token、
    /// 非 ASCII 1 字符/token），每条非 tool 消息再多留 1 token 封装余量，结果恒 ≥ 常规估算。
    /// 仅用于「实测锚点之后的尾部增量」等必须取上界的场合。
    ///
    /// 不要把整段历史都按这个口径当输出预算锚点：在 CJK 真实为 ~0.6 token/char 的
    /// tokenizer 上，整段求和会高估 ~1.7× 并把 `max_tokens` 压成 `1`（即使 provider
    /// 实测 prompt 只占窗口 ~57%）。输出预算请用 provider 实测锚点 + 只估尾部增量。
    pub fn estimate_tokens_conservative(&self) -> u32 {
        self.estimate_tokens_conservative_for_wire(true)
    }

    /// 按发包策略做保守 token 估算；`include_reasoning = false` 时跳过不回传的 `reasoning`。
    pub fn estimate_tokens_conservative_for_wire(&self, include_reasoning: bool) -> u32 {
        // Images dominate when present (vision ≈ 1600 tok each).
        if !self.images.is_empty() {
            return ((self.text.len() / 4).max(1) + self.images.len() * 1600 + 4) as u32;
        }
        let mut ascii: usize = 0;
        let mut non_ascii: usize = 0;
        {
            let mut add = |text: &str| {
                for ch in text.chars() {
                    if ch.is_ascii() {
                        ascii += 1;
                    } else {
                        non_ascii += 1;
                    }
                }
            };
            add(&self.text);
            for call in &self.tool_calls {
                add(&call.name);
                add(&call.arguments);
            }
            if include_reasoning {
                if let Some(reasoning) = &self.reasoning {
                    add(reasoning);
                }
            }
        }
        // Mirror `estimate_tokens`' small per-shape overheads.
        let overhead = self.tool_calls.len() * 20 + if self.role == Role::Tool { 10 } else { 1 };
        (non_ascii + ascii.div_ceil(4) + overhead + 4) as u32
    }

    /// Stored for WebUI/TUI replay only — never forwarded on the provider wire.
    pub fn is_display_only(&self) -> bool {
        self.internal_origin.as_deref() == Some(TURN_DIAGNOSTIC_ORIGIN)
    }

    /// 是否应转发进入发往模型的历史上下文（`/context` 统计与所有协议共享同一规则）。
    /// 默认仅放行无 `internal_origin` 的消息，但显式允许模型侧迁移提醒 `WORKSPACE_MIGRATED_ORIGIN`。
    pub fn is_wire_forwarded(&self) -> bool {
        !self.is_display_only()
            && (self.internal_origin.is_none()
                || self.internal_origin.as_deref() == Some(WORKSPACE_MIGRATED_ORIGIN))
            && !(self.role == Role::Assistant && self.text.is_empty() && self.tool_calls.is_empty())
    }

    /// True iff this message starts a real or autonomous (`/goal`) user turn for
    /// compaction turn-boundary alignment, excluding synthetic cold anchors/blocks.
    pub fn is_compaction_turn_start(&self) -> bool {
        self.role == Role::User && (!self.synthetic || self.autonomous_turn)
    }

    /// 判定是否为回合中途转向（Steer）消息：显式 `is_steer` 标记或包含 `[jeikcode-steer]` 标记。
    pub fn is_steer_message(&self) -> bool {
        self.role == Role::User && (self.is_steer || self.text.contains("[jeikcode-steer]"))
    }

    /// 判定本条消息是否为真正回答完毕的助手最终答复（非工具调用、非空正文、非诊断行、非半截中断）。
    pub fn is_completed_assistant_reply(&self) -> bool {
        self.role == Role::Assistant
            && self.tool_calls.is_empty()
            && !self.text.trim().is_empty()
            && !self.is_display_only()
            && self.internal_origin.as_deref() != Some("interrupted_partial")
            && self
                .meta
                .as_ref()
                .is_none_or(|meta| meta.finish_reason != "incomplete")
    }

    /// 检查本条助手消息在发往 `target_scope` 时，是否包含尚未被 `target_scope` 隔离的外来思考块或纯文本思考。
    pub fn has_foreign_reasoning_for(&self, target_scope: &str) -> bool {
        if self.role != Role::Assistant {
            return false;
        }
        let foreign_block = self.reasoning_blocks.iter().any(|b| {
            b.provider.as_deref() != Some(target_scope) && !b.is_rejected_for(target_scope)
        });
        if foreign_block {
            return true;
        }
        let has_flat_reasoning = self.reasoning.as_deref().is_some_and(|s| !s.is_empty());
        has_flat_reasoning
            && self.reasoning_provider.as_deref() != Some(target_scope)
            && !self
                .reasoning_rejected_for
                .iter()
                .any(|s| s == target_scope)
    }

    /// 检查本条助手消息是否包含 `tool_calls` 且没有任何来自 `target_scope` 的签名/工具锚点。
    pub fn has_unsigned_foreign_tools_for(&self, target_scope: &str) -> bool {
        if self.role != Role::Assistant || self.tool_calls.is_empty() {
            return false;
        }
        !self.reasoning_blocks.iter().any(|b| {
            b.provider.as_deref() == Some(target_scope)
                && (b.opaque.as_deref().is_some_and(|s| !s.is_empty())
                    || b.raw_item.as_ref().is_some_and(|r| {
                        r.get("kind").and_then(|k| k.as_str()) == Some("tool_signature")
                    }))
        })
    }

    /// 发包前在**瞬态副本**上按 `target_scope` 过滤思考内容；绝不修改持久化会话历史。
    /// - `strip_foreign = false`：仅过滤已在 `rejected_for` 中标记拒收的块；
    /// - `strip_foreign = true`（400 自愈重发）：额外剔除所有非 `target_scope` 来源的外来思考块与纯文本思考。
    pub fn filter_reasoning_for_scope(&mut self, target_scope: &str, strip_foreign: bool) {
        if self.role != Role::Assistant {
            return;
        }
        self.reasoning_blocks.retain(|b| {
            if b.is_rejected_for(target_scope) {
                return false;
            }
            if strip_foreign && b.provider.as_deref() != Some(target_scope) {
                return false;
            }
            true
        });
        let flat_rejected = self
            .reasoning_rejected_for
            .iter()
            .any(|s| s == target_scope);
        let flat_foreign =
            strip_foreign && self.reasoning_provider.as_deref() != Some(target_scope);
        if flat_rejected || flat_foreign {
            self.reasoning = None;
        }
    }

    /// 两阶段自愈提交：将本条助手消息中非 `target_scope` 来源的历史思考块与纯文本思考标记为 `rejected_for`，
    /// 返回是否产生变更（供持久化检查点）。
    pub fn mark_foreign_reasoning_rejected(&mut self, target_scope: &str) -> bool {
        if self.role != Role::Assistant || target_scope.is_empty() {
            return false;
        }
        let mut changed = false;
        for b in &mut self.reasoning_blocks {
            if b.provider.as_deref() != Some(target_scope) && b.mark_rejected_for(target_scope) {
                changed = true;
            }
        }
        if self.reasoning.as_deref().is_some_and(|s| !s.is_empty())
            && self.reasoning_provider.as_deref() != Some(target_scope)
            && !self
                .reasoning_rejected_for
                .iter()
                .any(|s| s == target_scope)
        {
            self.reasoning_rejected_for.push(target_scope.to_string());
            changed = true;
        }
        changed
    }
}

fn wall_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Stable message identity `m-<uuid>`. Assigned at the single append seam
/// ([`Conversation::push`]) so persisted, cached, and wire views agree on the
/// same handle. SIDECAR: never rendered into the LLM prefix.
pub fn new_message_id() -> String {
    format!("m-{}", uuid::Uuid::new_v4().simple())
}

/// 按内核标准估算历史非展示消息列表的总 tokens。
pub fn estimate_history_tokens(messages: &[Message]) -> u32 {
    messages
        .iter()
        .filter(|m| !m.is_display_only())
        .map(Message::estimate_tokens)
        .fold(0u32, |acc, t| acc.saturating_add(t))
}

/// Estimate the prompt size right after compaction:
/// `after = fixed + k * estimated_history_after`, where
/// - `fixed` is the caller-supplied non-history prompt overhead (mounted tool
///   definitions + provider scaffolding). It must NOT be derived as
///   `measured_prompt_before - estimated_history_before`: that subtraction turns
///   whatever the history estimator mis-estimated into a bogus "fixed overhead"
///   (observed live: 144K instead of the real ~13K tool-defs estimate);
/// - `k = (measured_prompt_before - fixed) / estimated_history_before` is the
///   measured over/under-estimation ratio of the history estimator on the CURRENT
///   (pre-compaction) content, clamped to [0.8, 1.25].
///
/// Falls back to byte-ratio scaling when no provider-measured prompt or history
/// baseline is available.
pub fn estimate_post_compaction_prompt_tokens(
    measured_prompt_before: usize,
    history_before_est: usize,
    history_after_est: usize,
    tool_defs_est: usize,
    bytes_before: usize,
    bytes_after: usize,
) -> usize {
    if measured_prompt_before > 0 && history_before_est > 0 {
        let fixed = tool_defs_est.min(measured_prompt_before);
        let measured_history = measured_prompt_before.saturating_sub(fixed);
        let ratio = if measured_history > 0 {
            (measured_history as f64 / history_before_est as f64).clamp(0.8, 1.25)
        } else {
            1.0
        };
        return fixed.saturating_add((history_after_est as f64 * ratio).round() as usize);
    }
    let before = if measured_prompt_before > 0 {
        measured_prompt_before
    } else {
        bytes_before / 4
    };
    if bytes_before == 0 {
        return measured_prompt_before;
    }
    ((before as u128 * bytes_after as u128) / bytes_before as u128) as usize
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub messages: Vec<Message>,
    /// The PREFIX-GENERATION marker (a SIDECAR, NEVER serialized into message text
    /// and NEVER sent to the LLM). It records "the stored prefix bytes changed
    /// here — a new cache epoch began", i.e. the one point where the append-only
    /// prefix relation is allowed to break. Today ONLY a COMMITTED compaction bumps
    /// it (see `apply_plan`); when future system/tool mutation seams land, those
    /// would bump it too (out of scope now). A new `Conversation` starts at epoch
    /// 0. ADDITIVE: `#[serde(default)]` so a v1 snapshot still deserializes (→ 0).
    #[serde(default)]
    pub cache_epoch: u64,
    /// 会话级持久化的上下文增量基线（最近一次已提交压缩后的估算 history tokens）；
    /// 每次压缩（含 Tier-1/1.5/2 与手动 `/compact`）提交时重置更新，并随快照持久化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_baseline_tokens: Option<u32>,
}

impl Conversation {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, mut m: Message) {
        // Identity uniqueness for admitted user turns. ONE real user message (one
        // caller-minted id) is ONE history row — even when the transport delivers it
        // more than once: a client retry, a driver that already persisted the prompt
        // into the snapshot this runtime resumed from, a steer re-submitted while the
        // kernel still holds it, or a resume replaying the interrupted prompt. A second
        // copy would make every later request carry the turn twice (bare, plus a
        // later-reminder twin) and silently double its prompt tokens. Synthetic and
        // id-less messages are NOT deduped: they have no admitted identity.
        if m.role == Role::User && !m.synthetic {
            if let Some(id) = m.id.as_deref() {
                let already_stored = self.messages.iter().any(|existing| {
                    existing.role == Role::User
                        && !existing.synthetic
                        && existing.id.as_deref() == Some(id)
                });
                if already_stored {
                    return;
                }
            }
        }
        // Wall-clock sidecar for WebUI send/reply labels. User = send time;
        // assistant = the moment this round is persisted (turn complete for
        // that bubble). Never sent to the model.
        if m.created_at_ms == 0
            && matches!(m.role, Role::User | Role::Assistant)
            && (!m.synthetic || m.system_event.is_some())
        {
            m.created_at_ms = wall_now_ms();
        }
        // Stable identity: assign at the single append seam so a stored message
        // always carries one (cache/disk/wire alignment). Absent only for messages
        // constructed before this field existed (deserialized with `id = None`).
        if m.id.is_none() {
            m.id = Some(new_message_id());
        }
        self.messages.push(m);
    }

    /// History the provider may see. Turn diagnostics stay in [`Self::messages`]
    /// so WebUI/TUI can replay the yellow notice, but they are not a user or
    /// assistant turn the model should continue from.
    ///
    /// NOTE: No compression happens here. Oversized tool results were already
    /// rewritten at EXECUTION time by the artifact middleware (capabilities):
    /// preview + `read(path="artifact://...")` artifact handle. The stored message —
    /// and therefore this wire view — already carries that compressed text, so
    /// the kernel must not rewrite it a second time.
    ///
    /// 核心铁律：所有黄色/蓝色/紫色/系统通知或仅内部展示的行不得进入模型上下文；
    /// 唯独 `WORKSPACE_MIGRATED_ORIGIN` 属于模型侧上下文纠偏提醒，须随历史进入全部协议。
    pub fn model_history(&self) -> Vec<Message> {
        self.messages
            .iter()
            .filter(|message| message.is_wire_forwarded())
            .cloned()
            .collect()
    }

    /// For any assistant message whose `tool_calls` lack a matching tool-result
    /// (identified by `tool_call_id`), APPEND a synthetic `(cancelled)` tool
    /// result. This keeps the API valid (every tool_use paired with a
    /// tool_result) after a cancel mid-turn.
    ///
    /// Carried faithfully from production
    /// (`conversation::Conversation::backfill_cancelled_tool_results`). It is
    /// APPEND-ONLY — existing messages are never mutated or reordered — so it
    /// preserves the prefix-cache invariant guarded by `tests/cache_prefix.rs`.
    pub fn backfill_cancelled_tool_results(&mut self) {
        self.backfill_missing_tool_results("(cancelled)");
    }

    /// Pair complete tool calls recovered from a failed provider stream without ever
    /// executing them. Distinct wording prevents a transport failure from being
    /// misreported as a user cancellation on resume.
    pub fn backfill_interrupted_tool_results(&mut self) {
        self.backfill_missing_tool_results("(interrupted before execution)");
    }

    fn backfill_missing_tool_results(&mut self, content: &str) {
        // Collect call_ids that already have results.
        let mut seen_result_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for m in &self.messages {
            if let Some(id) = &m.tool_call_id {
                seen_result_ids.insert(id.clone());
            }
        }

        // Find assistant tool_calls with no matching result.
        let mut missing: Vec<String> = Vec::new();
        let mut seen_missing_ids = std::collections::HashSet::new();
        for m in &self.messages {
            if m.role == Role::Assistant {
                for tc in &m.tool_calls {
                    if !seen_result_ids.contains(&tc.id) && seen_missing_ids.insert(tc.id.clone()) {
                        missing.push(tc.id.clone());
                    }
                }
            }
        }

        // Append one synthetic result per unique dangling call id (append-only).
        for id in missing {
            self.messages.push(Message::tool_result(id, content, true));
        }
    }

    /// Make a message vec API-VALID in place: every assistant `tool_call` is
    /// paired with EXACTLY ONE following `tool_result`, and no `tool_result` is an
    /// ORPHAN (a `Role::Tool` message whose `tool_call_id` matches no assistant
    /// `tool_call`). The kernel — not a strategy — owns this invariant, so a buggy
    /// strategy (or an externally-supplied/legacy snapshot) can never hand the
    /// provider an illegal "messages" payload.
    ///
    /// This is a strict SUPERSET of `backfill_cancelled_tool_results`: it both
    /// (a) DROPS orphan results AND (b) backfills danglings — and, crucially, it
    /// inserts each missing result IMMEDIATELY AFTER its assistant message
    /// (preserving the result-follows-call ordering), not appended at the end. (The
    /// append-only cancel path keeps using `backfill_cancelled_tool_results`, whose
    /// danglings are trailing so an end-append is fine there and existing tests stay
    /// green.)
    ///
    /// Sequential state machine: an assistant with tool calls opens one result
    /// window. Only the immediately following tool messages may satisfy that
    /// window, each call id at most once. Missing results are synthesized before
    /// the next non-tool message; results outside a live window are orphans and
    /// are dropped. This also handles reused ids across turns without pairing an
    /// earlier result to a later call.
    pub fn repair_pairing(msgs: &mut Vec<Message>) {
        let input = std::mem::take(msgs);
        let mut rebuilt = Vec::with_capacity(input.len());
        let mut input = input.into_iter().peekable();
        while let Some(message) = input.next() {
            if message.role != Role::Assistant || message.tool_calls.is_empty() {
                if message.role != Role::Tool {
                    rebuilt.push(message);
                }
                continue;
            }

            let pending: Vec<String> = message
                .tool_calls
                .iter()
                .map(|call| call.id.clone())
                .collect();
            rebuilt.push(message);

            let mut resolved = std::collections::HashSet::new();
            while input
                .peek()
                .is_some_and(|message| message.role == Role::Tool)
            {
                let result = input.next().expect("peeked tool result must exist");
                if let Some(id) = result.tool_call_id.as_ref() {
                    if pending.iter().any(|pending_id| pending_id == id)
                        && resolved.insert(id.clone())
                    {
                        rebuilt.push(result);
                    }
                }
            }

            for id in pending {
                if resolved.insert(id.clone()) {
                    rebuilt.push(Message::tool_result(id, "(cancelled)", true));
                }
            }
        }
        *msgs = rebuilt;
    }

    /// The number of LEADING messages that must NEVER be removed by compaction:
    /// a leading `Role::System` message (if present) PLUS up to and INCLUDING the
    /// FIRST NON-SYNTHETIC (`synthetic == false`) `Role::User` message. This keeps
    /// the persona + the original task prompt alive across every compaction so a
    /// resumed timeline still opens on the human's ask.
    ///
    /// Returns an INDEX `floor` such that `messages[..floor]` is the protected
    /// prefix. A synthetic user message that precedes the first real user is NOT
    /// the anchor — only the real prompt anchors the floor. (Carried from
    /// production `apply_compression`'s sacred carve-out, mapped to this flat Vec.)
    pub fn sacred_floor(&self) -> usize {
        // All leading System messages are part of the protected prefix.
        let lead_system = self
            .messages
            .iter()
            .take_while(|m| m.role == Role::System)
            .count();
        // Find the FIRST REAL (non-synthetic) user message; the floor extends
        // through it (index + 1). If none exists, the floor is just the lead
        // system (or 0).
        match self
            .messages
            .iter()
            .position(|m| m.role == Role::User && !m.synthetic)
        {
            Some(idx) => (idx + 1).max(lead_system),
            None => lead_system,
        }
    }

    /// Canonical ordering priority for multi-segment system blocks.
    /// Block 3: Skills Catalog (`=== AVAILABLE SKILLS`)
    /// Block 4: MCP Server Instructions (`=== MCP SERVER INSTRUCTIONS`)
    /// Block 5: Authoritative Project Instructions & Knowledge (`=== AUTHORITATIVE PROJECT INSTRUCTIONS`)
    /// Block 6: Session Baseline (`=== SESSION BASELINE` or legacy `=== SESSION CONTEXT`)
    pub fn reconcile_system_block(&mut self, header: &str, block: Option<String>) {
        let existing = self
            .messages
            .iter()
            .enumerate()
            .take_while(|(_, m)| m.role == Role::System)
            .find(|(_, m)| m.text.starts_with(header))
            .map(|(i, _)| i);

        match (block, existing) {
            (Some(text), Some(i)) => {
                let target_order = system_block_order(header);
                let leading = self
                    .messages
                    .iter()
                    .take_while(|m| m.role == Role::System)
                    .count();
                let needs_reorder = if target_order > 0 {
                    self.messages[..i].iter().any(|m| {
                        let o = system_block_order(&m.text);
                        o > 0 && o > target_order
                    })
                } else {
                    false
                };

                if !needs_reorder && self.messages[i].text == text {
                    // Byte-identical: keep the existing message so the prompt-cache
                    // prefix is not rewritten on a no-op hot-reload check.
                } else if needs_reorder {
                    self.messages.remove(i);
                    let leading = leading - 1;
                    let insert_at = self.messages[..leading]
                        .iter()
                        .position(|m| {
                            let o = system_block_order(&m.text);
                            o > 0 && o > target_order
                        })
                        .unwrap_or(leading);
                    self.messages.insert(insert_at, Message::system(text));
                } else {
                    self.messages[i] = Message::system(text);
                }
            }
            (Some(text), None) => {
                let leading = self
                    .messages
                    .iter()
                    .take_while(|m| m.role == Role::System)
                    .count();
                let target_order = system_block_order(header);
                let insert_at = if target_order > 0 {
                    self.messages[..leading]
                        .iter()
                        .position(|m| {
                            let o = system_block_order(&m.text);
                            o > 0 && o > target_order
                        })
                        .unwrap_or(leading)
                } else {
                    leading
                };
                self.messages.insert(insert_at, Message::system(text));
            }
            (None, Some(i)) => {
                self.messages.remove(i);
            }
            (None, None) => {}
        }
    }
}

fn system_block_order(text: &str) -> u8 {
    if text.starts_with("<environment>") {
        10
    } else if text.starts_with("<system_rules>")
        || text.starts_with("<workflow_and_execution_discipline>")
    {
        20
    } else if text.starts_with("<todo_rules>") {
        24
    } else if text.starts_with("<command_execution>") {
        25
    } else if text.starts_with("<explore_strategy>") {
        26
    } else if text.starts_with("<available_skills>") || text.starts_with("=== AVAILABLE SKILLS") {
        30
    } else if text.starts_with("<mcp_server_instructions>")
        || text.starts_with("=== MCP SERVER INSTRUCTIONS")
    {
        40
    } else if text.starts_with("<project_instructions>")
        || text.starts_with("=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE")
    {
        50
    } else if text.starts_with("=== SESSION BASELINE") || text.starts_with("=== SESSION CONTEXT") {
        60
    } else {
        0
    }
}

fn frozen_user_block_order(text: &str) -> u8 {
    if text.starts_with("<available_skills>") || text.starts_with("=== AVAILABLE SKILLS") {
        30
    } else if text.starts_with("<mcp_server_instructions>")
        || text.starts_with("=== MCP SERVER INSTRUCTIONS")
    {
        40
    } else if text.starts_with("<memory>") || text.starts_with("=== MEMORY ===") {
        50
    } else if text.starts_with("<user_preferences>") {
        55
    } else if text.starts_with("<project_instructions>")
        || text.starts_with("=== AUTHORITATIVE PROJECT INSTRUCTIONS")
    {
        60
    } else if text.starts_with("<user_prompt") {
        70
    } else {
        0
    }
}

impl Conversation {
    /// Index at which a frozen prefix injection (memory / skills / MCP) lands:
    /// after the leading System run and any already-injected synthetic User
    /// messages, and before the first real (non-synthetic) User.
    ///
    /// Those synthetic users sit inside [`Self::sacred_floor`], so compaction
    /// cannot drain them. They stay off `Role::System` so a consecutive-system
    /// merger cannot fold user-owned catalog/memory/MCP bytes into the persona.
    pub fn frozen_prefix_end(&self) -> usize {
        let mut i = 0;
        while i < self.messages.len() && self.messages[i].role == Role::System {
            i += 1;
        }
        while i < self.messages.len()
            && self.messages[i].role == Role::User
            && self.messages[i].synthetic
            && !self.messages[i].autonomous_turn
        {
            i += 1;
        }
        i
    }

    /// Locate a prefix block by header among messages that precede the first
    /// real user (leading systems + frozen synthetic users).
    fn find_before_first_real_user(&self, header: &str) -> Option<usize> {
        let end = self
            .messages
            .iter()
            .position(|m| m.role == Role::User && !m.synthetic)
            .unwrap_or(self.messages.len());
        self.messages[..end]
            .iter()
            .position(|m| m.text.starts_with(header))
    }

    /// Insert, refresh, or remove a frozen synthetic-user prefix block identified
    /// by a stable header (`<memory>`, skill catalog, MCP instructions, project instructions).
    ///
    /// Preserves canonical ordering (skills 30 -> MCP 40 -> memory 50 -> user preferences 55 -> project instructions 60)
    /// within the synthetic user run after leading systems and before the first real user.
    ///
    /// A leftover `Role::System` copy from older sessions is converted (removed
    /// from the system run, re-inserted as an ordered synthetic user) so resume
    /// stays compaction-safe and does not grow a duplicate.
    pub fn reconcile_frozen_user_block(&mut self, header: &str, block: Option<String>) {
        let existing = self.find_before_first_real_user(header);
        let target_order = frozen_user_block_order(header);

        match (block, existing) {
            (Some(text), Some(i)) => {
                let is_synthetic_user =
                    self.messages[i].role == Role::User && self.messages[i].synthetic;
                let lead_system = self
                    .messages
                    .iter()
                    .take_while(|m| m.role == Role::System)
                    .count();
                let first_real_user = self
                    .messages
                    .iter()
                    .position(|m| m.role == Role::User && !m.synthetic)
                    .unwrap_or(self.messages.len());

                let needs_reorder = if !is_synthetic_user {
                    true
                } else if target_order > 0 {
                    let before_violation = self.messages[lead_system..i].iter().any(|m| {
                        let o = frozen_user_block_order(&m.text);
                        o > 0 && o > target_order
                    });
                    let after_violation = self.messages[i + 1..first_real_user].iter().any(|m| {
                        let o = frozen_user_block_order(&m.text);
                        o > 0 && o < target_order
                    });
                    before_violation || after_violation
                } else {
                    false
                };

                if !needs_reorder && self.messages[i].text == text {
                    // Byte-identical: no-op hot-reload check keeps prefix stable.
                } else if needs_reorder {
                    self.messages.remove(i);
                    let lead_system = self
                        .messages
                        .iter()
                        .take_while(|m| m.role == Role::System)
                        .count();
                    let first_real_user = self
                        .messages
                        .iter()
                        .position(|m| m.role == Role::User && !m.synthetic)
                        .unwrap_or(self.messages.len());

                    let insert_at = if target_order > 0 {
                        self.messages[lead_system..first_real_user]
                            .iter()
                            .position(|m| {
                                let o = frozen_user_block_order(&m.text);
                                o > 0 && o > target_order
                            })
                            .map(|pos| lead_system + pos)
                            .unwrap_or(first_real_user)
                    } else {
                        first_real_user
                    };
                    self.messages
                        .insert(insert_at, Message::synthetic_user(text));
                } else {
                    self.messages[i] = Message::synthetic_user(text);
                }
            }
            (Some(text), None) => {
                let lead_system = self
                    .messages
                    .iter()
                    .take_while(|m| m.role == Role::System)
                    .count();
                let first_real_user = self
                    .messages
                    .iter()
                    .position(|m| m.role == Role::User && !m.synthetic)
                    .unwrap_or(self.messages.len());

                let insert_at = if target_order > 0 {
                    self.messages[lead_system..first_real_user]
                        .iter()
                        .position(|m| {
                            let o = frozen_user_block_order(&m.text);
                            o > 0 && o > target_order
                        })
                        .map(|pos| lead_system + pos)
                        .unwrap_or(first_real_user)
                } else {
                    first_real_user
                };
                self.messages
                    .insert(insert_at, Message::synthetic_user(text));
            }
            (None, Some(i)) => {
                self.messages.remove(i);
            }
            (None, None) => {}
        }
    }

    /// 增量或整段对账前导 `Role::System` 块（保留遗留 `SESSION CONTEXT` 块），字节一致时不重建以确保提示词前缀缓存稳定。
    pub fn reconcile_leading_system_blocks(&mut self, expected: &[String]) {
        let lead_sys = self
            .messages
            .iter()
            .take_while(|m| m.role == Role::System)
            .count();
        let mut legacy_tail: Vec<Message> = Vec::new();
        let mut current_managed: Vec<&str> = Vec::new();
        for m in &self.messages[..lead_sys] {
            if m.text == "SESSION CONTEXT"
                || m.text.starts_with("=== SESSION CONTEXT")
                || m.text.starts_with("=== SESSION BASELINE")
            {
                legacy_tail.push(m.clone());
            } else {
                current_managed.push(m.text.as_str());
            }
        }
        let clean_expected: Vec<&str> = expected
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        if current_managed == clean_expected {
            return;
        }
        let replacement: Vec<Message> = clean_expected
            .into_iter()
            .map(Message::system)
            .chain(legacy_tail)
            .collect();
        self.messages.splice(0..lead_sys, replacement);
    }

    /// 对账用户级自定义提示词块（`<user_prompt ...>`）：作为固定合成用户前缀落在 `sacred_floor` 之内，绝不干扰历史气泡或大纲坐标。
    pub fn reconcile_custom_user_prompts(&mut self, expected: &[String]) {
        let first_real_user = self
            .messages
            .iter()
            .position(|m| m.role == Role::User && !m.synthetic)
            .unwrap_or(self.messages.len());
        let current_indices: Vec<usize> = self.messages[..first_real_user]
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.role == Role::User
                    && m.synthetic
                    && !m.autonomous_turn
                    && m.internal_origin.is_none()
                    && m.text.starts_with("<user_prompt")
            })
            .map(|(i, _)| i)
            .collect();
        let clean_expected: Vec<&str> = expected
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        if current_indices.len() == clean_expected.len()
            && current_indices
                .iter()
                .zip(&clean_expected)
                .all(|(&idx, exp)| self.messages[idx].text == *exp)
        {
            return;
        }
        for idx in current_indices.into_iter().rev() {
            self.messages.remove(idx);
        }
        let insert_at = self.frozen_prefix_end();
        for (offset, block) in clean_expected.into_iter().enumerate() {
            self.messages
                .insert(insert_at + offset, Message::synthetic_user(block));
        }
    }

    /// 返回最近一条携带有效统计元数据 `meta` 的助手消息引用（自动跳过仅有文本、无统计的诊断行）。
    pub fn last_measured_meta(&self) -> Option<&MessageMeta> {
        self.messages
            .iter()
            .rev()
            .filter(|m| m.role == Role::Assistant)
            .find_map(|m| m.meta.as_ref())
    }

    /// `(context_window, used_tokens, utilization)` from the MOST RECENT assistant
    /// message's recorded `meta` — the provider's last usage report. `(0, 0, 0.0)` when no
    /// assistant turn has been recorded yet (e.g. the first request). The same source the
    /// compaction trigger reads; exposed so a `pre_request` hook can project live context
    /// pressure to the model (e.g. a status reminder) via [`TurnCtx`](crate::hook::TurnCtx).
    pub fn last_pressure(&self) -> (u32, u32, f32) {
        self.last_measured_meta()
            .map(|meta| (meta.ctx_window, meta.used_tokens, meta.utilization))
            .unwrap_or((0, 0, 0.0))
    }

    /// Provider-reported size of the context AFTER the most recent successful
    /// response: `prompt + completion` (the assistant output becomes part of the
    /// NEXT prompt). 0 when no usage has been recorded yet.
    ///
    /// [`last_pressure`](Self::last_pressure) reports the PROMPT side only, which
    /// is the right input for utilization/pressure math but undercounts the room
    /// the next request needs by the previous response's output. The output-budget
    /// clamp wants THIS figure: `max_tokens` must leave room for the whole next
    /// prompt, including that already-generated assistant text.
    pub fn last_context_tokens(&self) -> u32 {
        self.last_measured_meta()
            .map(|meta| meta.tokens.prompt.saturating_add(meta.tokens.completion))
            .unwrap_or(0)
    }

    /// 以上一次模型实测用量为锚点，叠加锚点之后新增消息的保守估算，避免长工具返回导致严重低估。
    ///
    /// 锚点口径与 opencode / pi 一致：取该次响应的**上下文占用**（`prompt + completion`，
    /// 这条 assistant 的输出会进入下一次请求）。旧实现用 `used_tokens`（仅 prompt）会漏掉
    /// 最后一条回复本身（常常正好 1~2K）。以下情况回退到整段历史（wire-forwarded 消息）的
    /// 加权估算 + `tool_defs_est`（挂载工具定义估算）：
    /// - 实测 meta 已被标 stale（压缩后按比例缩放的估算值，不再是权威）；
    /// - 实测值为 0（provider 未回报 usage）；
    /// - 锚点之后出现了更新的压缩锚点（`<!-- jeikcode:anchor v1 -->`，实测值来自压缩前）。
    pub fn anchored_context_tokens(
        &self,
        include_reasoning: bool,
        tool_defs_est: u32,
    ) -> Option<(u32, u32)> {
        let (asst_idx, meta) = self
            .messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, m)| m.role == Role::Assistant)
            .find_map(|(idx, m)| m.meta.as_ref().map(|meta| (idx, meta)))?;
        let base_used = if meta.anchor_stale {
            // 压缩后的实测 meta 已被缩放为估算值，不能再当权威锚点。
            0
        } else if meta.tokens.prompt > 0 {
            meta.tokens.prompt.saturating_add(meta.tokens.completion)
        } else {
            // Provider 未回报 usage 时 used_tokens 是估算值，仅作兜底。
            meta.used_tokens
        };
        let has_newer_anchor = self.messages[asst_idx + 1..].iter().any(|m| {
            m.role == Role::User && m.synthetic && m.text.starts_with("<!-- jeikcode:anchor v1 -->")
        });
        let total = if base_used == 0 || has_newer_anchor {
            self.messages
                .iter()
                .filter(|m| m.is_wire_forwarded())
                .map(|m| m.estimate_tokens_for_wire(include_reasoning))
                .fold(0u32, u32::saturating_add)
                .saturating_add(tool_defs_est)
        } else {
            let trailing: u32 = self.messages[asst_idx + 1..]
                .iter()
                .filter(|m| m.is_wire_forwarded())
                .map(|m| m.estimate_tokens_conservative_for_wire(include_reasoning))
                .fold(0u32, u32::saturating_add);
            base_used.saturating_add(trailing)
        };
        Some((meta.ctx_window, total))
    }

    /// Prepare a compaction [`CompactionPlan`] without changing this conversation.
    /// (besides `backfill_cancelled_tool_results`). The kernel — not the strategy —
    /// owns and enforces every invariant here, so a buggy strategy cannot corrupt
    /// the conversation:
    ///
    /// 1. REVALIDATE/CLAMP against current state: `drain_from` is clamped up to
    ///    `>= sacred_floor` (never drain the protected prefix); `drain_to` is
    ///    clamped down to `<= messages.len()`; an inverted/empty range
    ///    (`drain_from >= drain_to`) drains nothing (but rewrites / summary-insert /
    ///    resume_note still apply). Out-of-range rewrite indices are SKIPPED
    ///    (never panic).
    /// 2. COMPUTE-THEN-COMMIT for the NET-LOSS GUARD: build the candidate `Vec`
    ///    (drain the range; if `summary` is `Some`, insert ONE
    ///    `Message::synthetic_user(summary)` at `drain_from`; apply rewrites;
    ///    append `resume_note` as a trailing `synthetic_user`), then measure a
    ///    DETERMINISTIC size proxy — per message the bytes that ride the wire
    ///    (`text` + `reasoning` + each `tool_call`'s id/name/arguments + `tool_call_id`),
    ///    summed over all messages — BEFORE vs AFTER. COMMIT only if AFTER is STRICTLY
    ///    smaller than BEFORE. Counting tool-call bytes (not just `text`) is load-bearing:
    ///    a text-light but TOOL-CALL-heavy message (large JSON `arguments`) must register
    ///    as a reduction when dropped, else the strictly-smaller guard would REFUSE a
    ///    genuinely shrinking compaction and a tool-heavy history could never compact.
    /// 3. On a viable candidate: prepare replacement `messages` and bump its
    ///    `cache_epoch += 1` EXACTLY ONCE (decide commit FIRST, bump only after —
    ///    never bump-then-rollback). On REFUSE (not strictly smaller, or noop):
    ///    leave `messages` BYTE-IDENTICAL and do NOT bump `cache_epoch` — a
    ///    refused/no-op compaction never burns a cache epoch.
    ///
    /// This is the append-aware cache contract: a COMMITTED compaction is the ONLY
    /// allowed non-append history change and it opens a new epoch; a REFUSED one
    /// leaves the prefix byte-stable and the epoch unchanged.
    pub(crate) fn prepare_plan(
        &self,
        plan: CompactionPlan,
        sacred_floor: usize,
    ) -> PreparedCompaction {
        // Deterministic size proxy: the bytes that ride the wire for a message — NOT just
        // `text`. Dropping a text-light, TOOL-CALL-heavy message (big JSON arguments) must
        // count as a reduction, else the strictly-smaller net-loss guard below would
        // REFUSE a genuinely shrinking plan and tool-heavy histories could never compact.
        fn size(m: &Message) -> usize {
            let tool_calls: usize = m
                .tool_calls
                .iter()
                .map(|c| c.id.len() + c.name.len() + c.arguments.len())
                .sum();
            let images: usize = m
                .images
                .iter()
                .map(|img| img.data.len() + img.media_type.len())
                .sum();
            m.text.len()
                + m.reasoning.as_ref().map_or(0, |r| r.len())
                + tool_calls
                + m.tool_call_id.as_ref().map_or(0, |id| id.len())
                + images
        }
        let epoch_before = self.cache_epoch;
        let bytes_before: usize = self.messages.iter().map(size).sum();
        let len_before = self.messages.len();

        // 1. Clamp the drain range against the protected prefix and current bounds.
        let floor = sacred_floor.min(len_before);
        let drain_from = plan.drain_from.max(floor).min(len_before);
        let drain_to = plan.drain_to.min(len_before);
        // Inverted/empty range → drain nothing.
        let (drain_from, drain_to) = if drain_from >= drain_to {
            (drain_from, drain_from)
        } else {
            (drain_from, drain_to)
        };

        // 2. Build the candidate (compute-then-commit — never mutate self yet).
        let mut candidate: Vec<Message> = Vec::with_capacity(len_before + 2);
        candidate.extend_from_slice(&self.messages[..drain_from]);
        if let Some(summary) = &plan.summary {
            candidate.push(Message::synthetic_user(summary.clone()));
        }
        candidate.extend_from_slice(&self.messages[drain_to..]);
        // Apply rewrites. `rewrites` indices are ORIGINAL `self.messages` indices
        // (the same space as drain_from/drain_to), so each must be TRANSLATED into
        // the candidate Vec before applying. Three guards, in order:
        //   * `orig_i < floor` (PROTECTED PREFIX) → SKIP. The prefix
        //     `candidate[..floor]` equals `messages[..floor]` (drain_from >= floor),
        //     so a `< floor` rewrite would mutate the FROZEN system/first-real-user
        //     prefix — the sacred-floor guarantee must hold for rewrites as for drains.
        //   * `orig_i` inside the drained range `[drain_from, drain_to)` → SKIP. That
        //     message was removed by the drain; there is nothing to rewrite.
        //   * otherwise TRANSLATE to the candidate index:
        //       - `orig_i < drain_from` → unchanged (it precedes the drain).
        //       - `orig_i >= drain_to`  → `drain_from + summary_shift + (orig_i - drain_to)`,
        //         where `summary_shift` is 1 iff a summary was inserted at drain_from.
        // An out-of-range translated index is skipped (never panic).
        let summary_shift = usize::from(plan.summary.is_some());
        for (orig_i, new_text) in &plan.rewrites {
            let orig_i = *orig_i;
            if orig_i < floor {
                continue; // sacred prefix
            }
            if orig_i >= drain_from && orig_i < drain_to {
                continue; // drained away — no surviving message
            }
            let cand_i = if orig_i < drain_from {
                orig_i
            } else {
                // orig_i >= drain_to here (the `[drain_from, drain_to)` case was
                // skipped above). Map past the removed range and the summary insert.
                drain_from + summary_shift + (orig_i - drain_to)
            };
            if let Some(m) = candidate.get_mut(cand_i) {
                m.text = new_text.clone();
            }
        }
        // 清理计划中指定的历史消息内联图片（与 `rewrites` 共用原始 `self.messages` 索引空间，
        // 同样受 `sacred_floor` 与已排水区间保护）。
        for &orig_i in &plan.clear_images {
            if orig_i < floor {
                continue;
            }
            if orig_i >= drain_from && orig_i < drain_to {
                continue;
            }
            let cand_i = if orig_i < drain_from {
                orig_i
            } else {
                drain_from + summary_shift + (orig_i - drain_to)
            };
            if let Some(m) = candidate.get_mut(cand_i) {
                m.images.clear();
            }
        }
        // Append the resume note (if any) as a trailing synthetic user message.
        if let Some(note) = &plan.resume_note {
            candidate.push(Message::synthetic_user(note.clone()));
        }

        // Make the candidate API-VALID before measuring: drop any orphan tool_result
        // left by splitting a tool_call/tool_result pair across the drain boundary,
        // and backfill any dangling assistant tool_call with a `(cancelled)` result
        // (inserted right after its call). The kernel owns this invariant so a buggy
        // strategy cannot corrupt the conversation. Orphan removal counts toward the
        // net-loss measurement (good); if dangling-repair growth makes the candidate
        // not strictly smaller, the plan is correctly REFUSED below (leaving the
        // original, which was valid).
        Self::repair_pairing(&mut candidate);

        let bytes_after: usize = candidate.iter().map(size).sum();

        // 3. Decide commit FIRST; prepare the next epoch only for a real commit.
        let committed = bytes_after < bytes_before;
        let (epoch_after, removed, candidate) = if committed {
            let removed = len_before.saturating_sub(candidate.len());
            let mut candidate = candidate;
            // PRESSURE RELIEF (anti re-fire): the auto task-boundary trigger
            // (`should_compact`) reads the LAST assistant's frozen `meta.used_tokens`
            // and recomputes pressure against the live window. `apply_plan` copies
            // Message structs verbatim and never refreshes meta, so without this the
            // SAME high `used_tokens` would be read at the next boundary and compaction
            // would re-fire (over-shrink / spam Compacted{committed:false}) even though
            // the history is now smaller. Reflect the relieved pressure
            // deterministically: scale the surviving last assistant's `used_tokens`
            // (and `utilization`, kept in lock-step for display) by the byte-reduction
            // ratio `bytes_after / bytes_before` (< 1 here since we committed). This
            // is an estimate that holds until the real provider reports fresh usage
            // on the next turn. Only on commit.
            if bytes_before > 0 {
                let ratio = bytes_after as f64 / bytes_before as f64;
                if let Some(meta) = candidate
                    .iter_mut()
                    .rev()
                    .filter(|m| m.role == Role::Assistant)
                    .find_map(|m| m.meta.as_mut())
                {
                    meta.utilization = (meta.utilization as f64 * ratio) as f32;
                    meta.used_tokens = (meta.used_tokens as f64 * ratio).round() as u32;
                    meta.tokens.prompt = (meta.tokens.prompt as f64 * ratio).round() as u32;
                    meta.anchor_stale = true;
                }
            }
            let epoch_after = epoch_before + 1;
            let baseline_after = estimate_history_tokens(&candidate);
            (
                epoch_after,
                removed,
                Some(Conversation {
                    messages: candidate,
                    cache_epoch: epoch_after,
                    compaction_baseline_tokens: Some(baseline_after),
                }),
            )
        } else {
            // REFUSE: messages byte-identical, epoch unchanged.
            (epoch_before, 0, None)
        };

        PreparedCompaction {
            candidate,
            report: CompactReport {
                epoch_before,
                epoch_after,
                removed,
                bytes_before,
                bytes_after,
                committed,
            },
        }
    }

    /// Commit a previously prepared candidate with no fallible work.
    pub(crate) fn commit_prepared(&mut self, prepared: PreparedCompaction) -> CompactReport {
        if let Some(candidate) = prepared.candidate {
            *self = candidate;
        }
        prepared.report
    }

    /// Apply a compaction plan immediately.
    ///
    /// Agent-driven manual compaction uses [`Self::prepare_plan`] directly so a
    /// durable checkpoint can be written before this final ownership move. Other
    /// callers retain the original immediate-apply behavior through this wrapper.
    pub fn apply_plan(&mut self, plan: CompactionPlan, sacred_floor: usize) -> CompactReport {
        let prepared = self.prepare_plan(plan, sacred_floor);
        self.commit_prepared(prepared)
    }
}

/// A compaction candidate that passed every kernel invariant but is not live yet.
pub(crate) struct PreparedCompaction {
    candidate: Option<Conversation>,
    report: CompactReport,
}

impl PreparedCompaction {
    pub(crate) fn candidate(&self) -> Option<&Conversation> {
        self.candidate.as_ref()
    }

    pub(crate) fn report(&self) -> CompactReport {
        self.report
    }
}

/// The outcome of [`Conversation::apply_plan`] — a precise audit record of a
/// compaction attempt. `committed == false` means the plan was REFUSED (net-loss
/// guard or noop): `messages` are byte-identical and `epoch_before == epoch_after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactReport {
    pub epoch_before: u64,
    pub epoch_after: u64,
    pub removed: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub committed: bool,
}

/// Why a compaction is being attempted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CompactTrigger {
    /// Context-pressure driven: `utilization` of the window has been crossed.
    Auto { utilization: f32 },
    /// User-requested (e.g. `/compact`), optionally focused on a topic.
    Manual { focus: Option<String> },
    /// Hard context-window OVERFLOW recovery (OFF the normal path): the provider rejected
    /// the request as too long. `attempt` (0-based) drives the strategy's escalation
    /// ladder; the kernel increments it per retry. NEVER fired by pressure — only by a
    /// typed overflow error from `chat_stream`.
    Overflow { attempt: u8 },
}

/// 按“完整 Turn”语义切分历史，返回每个完整 Turn 在 `messages` 中的起始索引。
///
/// 规则（同时覆盖“steer 折入/转出”与“立即发送中断重发”，防止切碎热保护窗口）：
/// 1. 首个 `is_compaction_turn_start()` 必然开启 Turn 0；
/// 2. 同一 `run_turn` 内显式折入的 `m.is_steer == true` 归入当前 Turn；
/// 3. 上一轮助手处于未完结/中断状态时（`interrupted_partial`、`meta.finish_reason` 为
///    `"incomplete"` / `"tool_calls"`、空回复，或后续工具结果含 `"(cancelled)"` /
///    `"(interrupted before execution)"`），紧接的用户消息（含“立即发送”及历史未带 `is_steer`
///    的 `[jeikcode-steer]`）归入当前 Turn；
/// 4. 若上一轮助手已完整给出最终答复（`is_completed_assistant_reply()`）且未发生中断，
///    则后续普通提问及 Leftover / Post-stop 转出（`is_steer == false` 且含 `[jeikcode-steer]`）
///    开启新 Turn。
pub fn complete_turn_starts(messages: &[Message]) -> Vec<usize> {
    let mut starts: Vec<usize> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if !m.is_compaction_turn_start() {
            continue;
        }
        let Some(&prev_start) = starts.last() else {
            starts.push(i);
            continue;
        };
        if m.is_steer {
            continue;
        }
        let prev_asst = messages[prev_start..i]
            .iter()
            .enumerate()
            .rev()
            .find(|(_, msg)| msg.role == Role::Assistant && !msg.is_display_only());
        match prev_asst {
            None => continue,
            Some((rel_idx, asst)) => {
                let interrupted_tool = messages[prev_start + rel_idx + 1..i].iter().any(|msg| {
                    msg.role == Role::Tool
                        && msg.is_error
                        && matches!(
                            msg.text.trim(),
                            "(cancelled)" | "(interrupted before execution)"
                        )
                });
                let unfinished_asst = asst.internal_origin.as_deref()
                    == Some("interrupted_partial")
                    || asst.meta.as_ref().is_some_and(|meta| {
                        matches!(meta.finish_reason.as_str(), "incomplete" | "tool_calls")
                    })
                    || (asst.tool_calls.is_empty() && asst.text.trim().is_empty());
                if interrupted_tool || unfinished_asst {
                    continue;
                }
                if m.is_steer_message() && !asst.is_completed_assistant_reply() {
                    continue;
                }
                starts.push(i);
            }
        }
    }
    starts
}

/// 内核态压缩策略枚举（以前端「上下文与压缩」配置为唯一基准）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompactionStrategyKind {
    #[default]
    Precompute,
    Legacy,
}

impl CompactionStrategyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Precompute => "precompute",
            Self::Legacy => "legacy",
        }
    }
}

/// 多模态历史图片超限时的清理范围（仅在历史张数或累积内存触发超限时生效）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCleanScopeKind {
    #[default]
    SyntheticOnly,
    All,
}

impl ImageCleanScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SyntheticOnly => "synthetic_only",
            Self::All => "all",
        }
    }
}

/// 入口图片压缩策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCompressionModeKind {
    #[default]
    Auto,
    None,
}

impl ImageCompressionModeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
        }
    }
}

/// 运行期「上下文与压缩 / 多模态裁剪」配置快照（前后端热更新共享真源）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextCompactionRuntimeConfig {
    pub compaction_strategy: CompactionStrategyKind,
    pub compact_threshold: f32,
    pub precompact_lead_tokens: u32,
    pub precompact_max_threshold: f32,
    /// 预压缩最大压缩水位超限后等待预压缩结果的最大超时时间（秒，默认 10s，范围 0~180s）。
    pub precompact_max_wait_secs: u32,
    /// 单次压缩摘要总预算（秒，默认 600，范围 60~1800）。
    pub compaction_summary_timeout_secs: u64,
    pub fresh_keep_ratio: f32,
    /// 多模态超限时的历史图片清理范围（默认仅清理工具返回图）。
    pub image_clean_scope: ImageCleanScopeKind,
    /// 单次请求允许附加的最大用户图片张数（默认 10，范围 1~100）。
    pub max_single_request_images: u32,
    /// 历史会话发包允许携带的最大图片总张数（`0` = 不限，默认 `0`，非 0 范围 1~500）。
    pub max_history_images: u32,
    /// 历史会话发包允许携带的累积图片解码内存上限（MB，`0` = 不限，默认 `32`，非 0 范围 1~512）。
    pub max_history_image_mb: u32,
    /// 入口图片压缩模式（默认 `auto` 自动高质量压缩，可选 `none` 原始透传）。
    pub image_compression_mode: ImageCompressionModeKind,
}

pub type SharedCompactionConfig = Arc<RwLock<ContextCompactionRuntimeConfig>>;

impl Default for ContextCompactionRuntimeConfig {
    fn default() -> Self {
        Self {
            compaction_strategy: CompactionStrategyKind::Precompute,
            compact_threshold: 0.88,
            precompact_lead_tokens: 0,
            precompact_max_threshold: 0.95,
            precompact_max_wait_secs: 10,
            compaction_summary_timeout_secs: 600,
            fresh_keep_ratio: 0.13,
            image_clean_scope: ImageCleanScopeKind::SyntheticOnly,
            max_single_request_images: 10,
            max_history_images: 0,
            max_history_image_mb: 32,
            image_compression_mode: ImageCompressionModeKind::Auto,
        }
    }
}

impl ContextCompactionRuntimeConfig {
    /// 规范化运行期配置，保证水位、提前量、超时、新鲜保底比例与多模态预算严格落在安全区间内。
    pub fn normalized(self) -> Self {
        let round2 = |v: f32| ((v as f64) * 100.0).round() as f32 / 100.0;
        let compact_threshold = if self.compact_threshold.is_finite() {
            round2(self.compact_threshold.clamp(0.50, 0.95))
        } else {
            0.88
        };
        let precompact_lead_tokens = if self.precompact_lead_tokens == 0 {
            0
        } else {
            self.precompact_lead_tokens.clamp(5_000, 200_000)
        };
        let raw_max = if self.precompact_max_threshold.is_finite() {
            round2(self.precompact_max_threshold)
        } else {
            0.95
        };
        let precompact_max_threshold = raw_max.max(compact_threshold).min(0.99);
        let precompact_max_wait_secs = self.precompact_max_wait_secs.min(180);
        let compaction_summary_timeout_secs = self.compaction_summary_timeout_secs.clamp(60, 1800);
        let max_fresh = round2((compact_threshold - 0.10).max(0.10)).min(0.50);
        let fresh_keep_ratio = if self.fresh_keep_ratio.is_finite() {
            round2(self.fresh_keep_ratio).clamp(0.0, max_fresh)
        } else {
            0.13f32.min(max_fresh)
        };
        let max_single_request_images = if self.max_single_request_images == 0 {
            10
        } else {
            self.max_single_request_images.clamp(1, 100)
        };
        let max_history_images = if self.max_history_images == 0 {
            0
        } else {
            self.max_history_images.clamp(1, 500)
        };
        let max_history_image_mb = if self.max_history_image_mb == 0 {
            0
        } else {
            self.max_history_image_mb.clamp(1, 512)
        };
        Self {
            compaction_strategy: self.compaction_strategy,
            compact_threshold,
            precompact_lead_tokens,
            precompact_max_threshold,
            precompact_max_wait_secs,
            compaction_summary_timeout_secs,
            fresh_keep_ratio,
            image_clean_scope: self.image_clean_scope,
            max_single_request_images,
            max_history_images,
            max_history_image_mb,
            image_compression_mode: self.image_compression_mode,
        }
    }

    pub fn is_precompute(&self) -> bool {
        self.compaction_strategy == CompactionStrategyKind::Precompute
    }

    /// 标准压缩水位（tokens）：`floor(budget * compact_threshold)`。
    pub fn watermark(&self, budget: u32) -> u32 {
        ((budget as f64) * (self.compact_threshold as f64)).floor() as u32
    }

    /// 预压缩期间的最大压缩水位（tokens）：`floor(budget * precompact_max_threshold)`。
    pub fn max_mark(&self, budget: u32) -> u32 {
        let wm = self.watermark(budget);
        let mm = ((budget as f64) * (self.precompact_max_threshold as f64)).floor() as u32;
        mm.max(wm)
    }

    /// 新鲜会话保底额度（tokens）：`floor(budget * fresh_keep_ratio)`。
    pub fn fresh_min(&self, budget: u32) -> u32 {
        ((budget as f64) * (self.fresh_keep_ratio as f64)).floor() as u32
    }

    /// 预压缩换入时允许保留的原文尾窗上限：
    /// `max(fresh_min, min(floor(budget * 0.40), floor(fresh_min * 1.5)))`。
    pub fn precompute_tail_limit(&self, budget: u32) -> u32 {
        let fresh = self.fresh_min(budget);
        let share = ((budget as f64) * 0.40).floor() as u32;
        let growth = fresh.saturating_mul(3) / 2;
        fresh.max(share.min(growth))
    }

    /// 半窗巨型单轮拆轮红线：`floor(min(budget * 0.50, watermark * 0.65))`。
    pub fn half_mark(&self, budget: u32) -> u32 {
        let half_budget = ((budget as f64) * 0.50).floor() as u32;
        let scaled_wm = ((self.watermark(budget) as f64) * 0.65).floor() as u32;
        half_budget.min(scaled_wm)
    }

    /// 按有效输入预算解析最终生效的预压缩提前量（tokens）：
    /// - 手动固定值（`> 0`）直接按设定值生效；
    /// - 自动模式（`0`）：`clamp(round_1k(48K * (W / 350K)^0.32), 16K, 48K)`，并受 `floor(wm * 0.50 / 1K) * 1K` 护栏约束。
    pub fn effective_precompact_lead_tokens(&self, budget: u32) -> u32 {
        if self.precompact_lead_tokens > 0 {
            return self.precompact_lead_tokens.clamp(5_000, 200_000);
        }
        if budget == 0 {
            return 45_000;
        }
        let raw_k = (48.0 * ((budget as f64) / 350_000.0).powf(0.32)).round() as u32;
        let raw = raw_k.saturating_mul(1_000).clamp(16_000, 48_000);
        let wm = self.watermark(budget);
        let half_wm = ((((wm as f64) * 0.50).floor() as u32) / 1_000) * 1_000;
        raw.min(half_wm)
    }

    /// 异步预压缩所需的最小安全跑道：`clamp(floor(W * 0.15), 6_000, 15_000)`，解锁 64K 小窗预压缩。
    pub fn min_runway_tokens(budget: u32) -> u32 {
        if budget == 0 {
            return 15_000;
        }
        (((budget as f64) * 0.15).floor() as u32).clamp(6_000, 15_000)
    }

    /// 预压缩起飞点（tokens）：`watermark - effective_lead`。
    pub fn prefire(&self, budget: u32) -> u32 {
        self.watermark(budget)
            .saturating_sub(self.effective_precompact_lead_tokens(budget))
    }

    /// 小窗静默门控：`watermark >= effective_lead + min_runway` 时才允许后台异步预压缩。
    pub fn precompute_window_eligible(&self, budget: u32) -> bool {
        self.is_precompute()
            && budget > 0
            && self.watermark(budget)
                >= self
                    .effective_precompact_lead_tokens(budget)
                    .saturating_add(Self::min_runway_tokens(budget))
    }

    /// 换入安全上限：`min(floor(watermark * 0.92), max(floor(watermark * 0.75), fresh_min + floor(budget * 0.12)))`。
    pub fn swap_safe(&self, budget: u32) -> u32 {
        let wm = self.watermark(budget) as f64;
        let cap = (wm * 0.92).floor() as u32;
        let base = (wm * 0.75).floor() as u32;
        let fresh_plus = self
            .fresh_min(budget)
            .saturating_add(((budget as f64) * 0.12).floor() as u32);
        base.max(fresh_plus).min(cap)
    }

    /// 巨型单轮 3 步保底的安全尾窗上限：`min(budget * 0.45, watermark * 0.70)`。
    pub fn giant_turn_tail_ceiling(&self, budget: u32) -> u32 {
        let b_cap = ((budget as f64) * 0.45).floor() as u32;
        let w_cap = ((self.watermark(budget) as f64) * 0.70).floor() as u32;
        b_cap.min(w_cap)
    }
}

/// 全链路压缩观测指标（透传至 `AgentEvent::Compacted` 供遥测与验收验证）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionMetrics {
    pub strategy: String,
    pub stage: String,
    pub summary_mode: String,
    pub cache_warm: bool,
    pub summary_ms: u64,
    pub commit_ms: u64,
    pub summary_tokens_in: u32,
    pub summary_tokens_out: u32,
    pub summary_cache_read: u32,
    pub held_hit: bool,
    pub held_wait_ms: u64,
    pub held_discard_reason: Option<String>,
    pub suppressed_reason: Option<String>,
    pub summary_nudged: bool,
    pub summary_degenerate: bool,
    pub lookahead_skipped_fold: bool,
    pub max_watermark_takeover: bool,
    pub intra_turn_step_split: bool,
    /// 仅原地折叠/截断（未摘除消息）时，紫线通知展示的原因标签。
    #[serde(default)]
    pub fold_reason: Option<CompactFoldReason>,
}

/// READ-ONLY view handed to a [`CompactionStrategy`]: a borrow of the current
/// history plus the pressure facts the kernel already records, and the
/// kernel-computed `sacred_floor`. A strategy reads these to PLAN a drain; it can
/// never mutate the conversation (the kernel is the sole writer via `apply_plan`).
#[derive(Clone)]
pub struct CompactionView<'a> {
    pub messages: &'a [Message],
    pub trigger: CompactTrigger,
    /// The INPUT budget this pressure math is sized against — the model window minus the
    /// fixed output watermark buffer (`window − min(20K, window/4)`), NOT the raw model
    /// window. The declared output budget (`[models.X] max_tokens`) deliberately has NO term
    /// here: it is a capability declaration + the protocol max budget only, so it can never
    /// shrink the usable context. `recent_keep_budget` / drain marks / auto-escalation all
    /// derive from it.
    pub ctx_window: u32,
    pub used_tokens: u32,
    pub utilization: f32,
    /// The number of leading messages the strategy must NOT propose draining (the
    /// kernel re-enforces this anyway by clamping in `apply_plan`).
    pub sacred_floor: usize,
    /// 是否位于完整 Turn 边界（`true` = 任务边界，允许触发 Tier-1 轻量脱脂；
    /// `false` = 回合内 mid-turn 或内部续跑，严禁触发 Tier-1 破热缓存）。
    pub at_turn_boundary: bool,
    /// 当前壁钟时间戳（epoch 毫秒），供冷缓存闲置时长判定（`0` 表示未知/不触发时钟条件）。
    pub now_ms: u64,
    /// 当前生效的大压缩阈值（例如默认 `0.88` 或用户自定义配置），用于同步推导 Tier-1 水位。
    pub compact_threshold: Option<f32>,
    /// 本次触发是否允许先尝试 Tier-1.5 工程降级（收窄保护至当前 Turn 做无 LLM 抢救）；
    /// 中回合 Tier-1.5 闩锁已触发时为 `false`，直接升级 Tier-2 锚定摘要。
    pub allow_tier15_fallback: bool,
    /// 会话级持久化的最近一次压缩后估算 history tokens 基线（用于计算距上次压缩的上下文净增量）。
    pub compaction_baseline_tokens: Option<u32>,
    /// 主对话线上完整前缀消息视图（用于热缓存全前缀对齐自然对话摘要）。
    pub wire_messages: Option<&'a [Message]>,
    /// 主对话工具定义列表（热态摘要原样透传以对齐缓存前缀）。
    pub tools: &'a [ToolDef],
    /// 主对话请求参数快照（含 `reasoning_effort` / 思考参数，热态逐字继承对齐前缀）。
    pub chat_options: Option<&'a ChatOptions>,
    /// 当前生效模型 ID。
    pub model_id: &'a str,
    /// 当前生效 Provider 作用域标识。
    pub provider_scope: &'a str,
    /// 原始模型上下文窗口（未扣 20K 输出预留，用于 `fit_summary_output_tokens` 与收缩阶梯）。
    pub raw_ctx_window: u32,
    /// 最近一次主对话估算锚点是否已陈旧（刚提交过压缩/改写）。
    pub anchor_stale: bool,
    /// 当前生效的 6 项「上下文与压缩」运行期配置快照。
    pub runtime_config: Option<ContextCompactionRuntimeConfig>,
    /// 跨模型降窗时可选的旧大窗口模型快照（仅作压缩执行端，目标保留窗仍按本视图 `ctx_window` 计算）。
    pub downshift_provider: Option<PinnedProviderSnapshot>,
}

impl<'a> Default for CompactionView<'a> {
    fn default() -> Self {
        Self {
            messages: &[],
            trigger: CompactTrigger::Manual { focus: None },
            ctx_window: 0,
            used_tokens: 0,
            utilization: 0.0,
            sacred_floor: 0,
            at_turn_boundary: false,
            now_ms: 0,
            compact_threshold: None,
            allow_tier15_fallback: false,
            compaction_baseline_tokens: None,
            wire_messages: None,
            tools: &[],
            chat_options: None,
            model_id: "",
            provider_scope: "",
            raw_ctx_window: 0,
            anchor_stale: false,
            runtime_config: None,
            downshift_provider: None,
        }
    }
}

/// 策略对给定 `CompactionView` 的无副作用分级判定，供内核进行事件播报与中回合双闩锁调度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionStage {
    /// 无需执行压缩。
    None,
    /// 完整 Turn 边界的 Tier-1 零 LLM 轻量脱脂（热 3 轮外存根/清图/历史模板剥离）。
    Lightweight,
    /// 达大压缩水位时的 Tier-1.5 工程降级（收窄至仅当前 Turn 做无 LLM 存根+清图抢救）。
    EngineeringFallback,
    /// Tier-2 重型锚定 LLM 摘要或 Overflow 紧急排水。
    Summarize,
}

/// A strategy's PROPOSAL for one compaction. The kernel REVALIDATES and applies it
/// in [`Conversation::apply_plan`] (clamping, net-loss guard, epoch bump), so a
/// malformed plan can never corrupt invariants.
///
/// Semantics: replace messages in range `[drain_from, drain_to)` with — if
/// `summary` is `Some` — ONE synthetic `Role::User` summary message inserted at
/// `drain_from`; apply `rewrites` as in-place `messages[i].text = new` (for
/// stubbing a tool_result in place — a permanent microcompact); append
/// `resume_note` (if `Some`) as a trailing synthetic `Role::User` message. A NOOP
/// plan is an empty drain range + no summary + no rewrites + no resume_note.
///
/// REWRITE INDEX SPACE (load-bearing): each `rewrites` index is an index into the
/// ORIGINAL `self.messages` Vec (the same space `drain_from`/`drain_to` live in),
/// NOT a post-drain candidate position. `apply_plan` TRANSLATES each original
/// index into the candidate Vec (accounting for the drained range removal and the
/// optional summary-insert shift), so a strategy may combine a drain, a summary,
/// AND a rewrite of a surviving message in ONE plan and still hit the right target.
/// A rewrite whose original index falls inside the drained range `[drain_from,
/// drain_to)` (the message no longer exists) is SILENTLY SKIPPED; one targeting the
/// sacred prefix (`< sacred_floor`) is SKIPPED too.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CompactionPlan {
    pub drain_from: usize,
    pub drain_to: usize,
    pub summary: Option<String>,
    pub rewrites: Vec<(usize, String)>,
    /// 需要原地清空内联 Base64 图片的消息索引（与 `rewrites` 共享原始 `self.messages` 索引空间）。
    pub clear_images: Vec<usize>,
    pub resume_note: Option<String>,
    /// 本次压缩计划携带的观测指标（由内核补全 `commit_ms` 后随 `AgentEvent::Compacted` 发出）。
    pub metrics: Option<CompactionMetrics>,
    /// 标记本次计划是否消费了已落盘的预压缩暂存结果（提交成功后用于删除侧文件并保留 `.pin`）。
    pub consumed_precompute: bool,
    /// 预算无解或切模拒绝压缩时携带的用户可见系统提示（不影响 `is_noop()` 判定）。
    pub blocked_notice: Option<crate::event::SystemNotice>,
}

impl CompactionPlan {
    /// The neutral plan: drain nothing, no summary, no rewrites, no image clears, no resume note.
    pub fn noop() -> Self {
        Self::default()
    }
    /// True iff this plan would change nothing: empty drain range AND no summary AND
    /// no rewrites AND no image clears AND no resume note.
    pub fn is_noop(&self) -> bool {
        self.drain_from >= self.drain_to
            && self.summary.is_none()
            && self.rewrites.is_empty()
            && self.clear_images.is_empty()
            && self.resume_note.is_none()
    }
}

/// The REPLACEABLE compaction POLICY injection point. A single-impl, PLAN-ONLY
/// trait: a strategy only PROPOSES a [`CompactionPlan`] from a read-only
/// [`CompactionView`]; the kernel remains the SOLE writer (via
/// [`Conversation::apply_plan`]), so a buggy strategy cannot corrupt the sacred
/// floor, net-loss, or cache-epoch invariants. Default = [`NoCompaction`] (no-op).
///
/// # PANIC CONTRACT (must-not-panic)
///
/// An implementation **MUST NOT panic**. The kernel does **NOT** isolate panics:
/// under the workspace `panic = "abort"` profile a panic ABORTS THE HOST PROCESS
/// (and `catch_unwind` is a no-op there), and under an unwind profile a panicking
/// strategy is not currently caught either — so a panicking `plan` takes down the
/// whole session / process. Treat all injected code as must-not-panic (the SAME
/// trust posture as the tool-sandbox contract — see [`crate::tool`]): to decline a
/// compaction, return `CompactionPlan::noop()`; never panic.
#[async_trait]
pub trait CompactionStrategy: Send + Sync {
    /// Whether automatic/emergency compaction passes should consult this strategy.
    /// [`NoCompaction`] returns `false` so the neutral default kernel never triggers
    /// automatic or overflow compaction passes (manual `Compact` commands still run).
    fn is_enabled(&self) -> bool {
        true
    }

    async fn plan(&self, view: &CompactionView<'_>) -> CompactionPlan;

    /// CHEAP, side-effect-free pre-check (NO LLM call): will `plan(view)` perform
    /// SLOW, user-visible work — i.e. drain old turns into an LLM summary — rather
    /// than merely no-op or do a fast in-place stub? The kernel calls this to decide
    /// whether to emit [`AgentEvent::CompactionStarted`] (the "compacting…" progress
    /// line), so a manual `/compact` that turns out to be a no-op never shows a
    /// spurious "compacting…" line ahead of "nothing to compact". Default `false`
    /// (e.g. [`NoCompaction`] and pure-stub policies never summarize).
    fn will_summarize(&self, _view: &CompactionView<'_>) -> bool {
        false
    }

    /// 便宜且无副作用的策略阶段分级判定（不调用 LLM），用于内核决策任务边界 Tier-1 唤醒
    /// 与中回合 Tier-1.5 / Tier-2 双闩锁调度。默认兼容旧实现：仅映射 `will_summarize`。
    fn classify_stage(&self, view: &CompactionView<'_>) -> CompactionStage {
        if self.will_summarize(view) {
            CompactionStage::Summarize
        } else {
            CompactionStage::None
        }
    }

    /// 仅在 `precompute` 模式下，是否存在可直接 0ms 换入的有效预压缩暂存结果（用于跳过 `CompactionStarted` 闪烁与压缩高于折叠调度）。
    fn has_ready_precompute(&self, _view: &CompactionView<'_>) -> bool {
        false
    }

    /// 当前是否有正在后台运行的异步预压缩任务。
    fn has_inflight_precompute(&self) -> bool {
        false
    }

    /// 在助手回复完成且前缀稳定时按电平触发尝试起飞异步后台预压缩（仅 `precompute` 模式生效）。
    fn maybe_start_precompute(&self, _view: &CompactionView<'_>) -> bool {
        false
    }

    /// 历史发生编辑/删除/回溯后主动校验并作废失配的预压缩暂存或取消在飞任务。
    fn invalidate_precompute_if_stale(&self, _messages: &[Message]) {}

    /// 取消正在后台运行的预压缩任务（用户点停止、切换回 `legacy` 模式或会话关闭）。
    fn cancel_inflight_precompute(&self) {}

    /// 压缩计划在主快照成功提交后的收尾钩子（删除已消费的 `<id>.precompact.json` 侧文件并重置熔断计数）。
    fn on_compaction_committed(&self, _consumed_precompute: bool) {}

    /// 主对话请求成功返回 200 后回调（用于解锁 `CreditBlock` 分级抑制）。
    fn on_main_turn_succeeded(&self) {}

    /// 切换模型/Provider 后回调（解锁 `Auth`/`CreditBlock`/`Schema`/`Other`，按新窗口预判兼容并清理不兼容暂存或在飞任务）。
    fn on_model_switched(&self, _new_budget: u32, _messages: &[Message]) {}
}

/// The neutral DEFAULT strategy: never compacts (always returns a noop plan).
pub struct NoCompaction;

#[async_trait]
impl CompactionStrategy for NoCompaction {
    fn is_enabled(&self) -> bool {
        false
    }

    async fn plan(&self, _view: &CompactionView<'_>) -> CompactionPlan {
        CompactionPlan::noop()
    }
}

/// On-disk/over-the-wire schema version for a persisted conversation. Bump it
/// whenever the serialized shape of `Message`/`Conversation` changes in a way an
/// older kernel could not read. A reader checks this BEFORE interpreting
/// `messages`, so a session written by one kernel version is never silently
/// misread by another.
pub const SNAPSHOT_VERSION: u32 = 1;

/// A versioned, LOSSLESS, resumable conversation snapshot — the durable contract
/// for persisting and resuming a session.
///
/// `version` is the FORWARD-COMPAT SEAM: a resumer compares it against
/// `SNAPSHOT_VERSION` and only interprets `messages` if it can. Carrying the full
/// `Vec<Message>` (not a lossy summary) means `tool_calls`, `tool_call_id`, and
/// `meta` all survive — so a resumed session continues append-only and the
/// provider's prefix cache stays warm across the resume boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub version: u32,
    pub messages: Vec<Message>,
    /// The conversation's PREFIX-GENERATION marker, persisted so a resumed session
    /// preserves which cache epoch it was on. ADDITIVE: `#[serde(default)]` keeps a
    /// v1 snapshot (no `cache_epoch` field) loadable (→ 0). `new(messages)`
    /// defaults it to 0; `from_conversation` copies the live value.
    #[serde(default)]
    pub cache_epoch: u64,
    /// Model id the persona was last assembled for. ADDITIVE: `serde(default)` keeps
    /// older snapshots loadable; `/model` reconciliation uses this field to detect a
    /// switch without embedding a marker in the prompt text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// ID HIGH-WATER MARKS: how many `turn_id`s / `request_id`s the session had
    /// minted when this snapshot was taken. A resume seeds the kernel's counters
    /// from these so a resumed session CONTINUES the monotonic id sequence instead
    /// of restarting at 1 — without this, an append-only per-session transcript
    /// keyed by `(session_id, turn_id)` collects duplicate keys after the first
    /// resume. ADDITIVE (`#[serde(default)]` → 0); the resume path additionally
    /// falls back to the max `meta.turn_id`/`meta.request_id` over `messages`, so
    /// even an OLD snapshot without these fields resumes monotonically.
    #[serde(default)]
    pub turn_counter: u64,
    #[serde(default)]
    pub request_counter: u64,
    /// 会话级持久化的最近一次压缩后估算 history tokens 基线；`#[serde(default)]` 兼容旧快照。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_baseline_tokens: Option<u32>,
}

impl SessionSnapshot {
    /// Stamp the current `SNAPSHOT_VERSION` over the given messages (epoch 0,
    /// counters derived from the messages' metas).
    pub fn new(messages: Vec<Message>) -> Self {
        let (turn_counter, request_counter) = Self::derive_counters(&messages);
        Self {
            version: SNAPSHOT_VERSION,
            messages,
            cache_epoch: 0,
            model: None,
            turn_counter,
            request_counter,
            compaction_baseline_tokens: None,
        }
    }
    /// Snapshot a live conversation losslessly at the current version, carrying its
    /// `cache_epoch` so a resume restores the same prefix generation. The id
    /// high-water marks are DERIVED from the stored metas — exact whenever every
    /// turn stored at least one assistant message; a capturer that knows the live
    /// counters (e.g. a `turn_complete` hook holding `TurnCtx`) may bump them
    /// higher for turns that died before any response was stored.
    pub fn from_conversation(convo: &Conversation) -> Self {
        let (turn_counter, request_counter) = Self::derive_counters(&convo.messages);
        Self {
            version: SNAPSHOT_VERSION,
            messages: convo.messages.clone(),
            cache_epoch: convo.cache_epoch,
            model: None,
            turn_counter,
            request_counter,
            compaction_baseline_tokens: convo.compaction_baseline_tokens,
        }
    }
    /// Max `meta.turn_id` / `meta.request_id` over the messages (0 when none carry meta).
    pub fn derive_counters(messages: &[Message]) -> (u64, u64) {
        messages
            .iter()
            .filter_map(|m| m.meta.as_ref())
            .fold((0, 0), |(t, r), meta| {
                (t.max(meta.turn_id), r.max(meta.request_id))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_weighted_estimate_counts_each_char_as_a_token() {
        // 400 ASCII chars ≈ 100 tokens; 100 CJK chars ≈ 100 tokens (not ~75, the old
        // bytes/4 result — that bias inflated the post-compaction fixed overhead).
        let ascii = Message::user(&"a".repeat(400));
        let cjk = Message::user(&"中".repeat(100));
        let ascii_est = ascii.estimate_tokens() as i64;
        let ascii_cons = ascii.estimate_tokens_conservative() as i64;
        assert!(
            (ascii_cons - ascii_est).abs() <= 2,
            "ASCII must estimate the same in both estimators (4 chars/token): \
             {ascii_est} vs {ascii_cons}"
        );
        let cjk_est = cjk.estimate_tokens();
        assert!(
            cjk_est >= 100,
            "each CJK char must count as at least one token; got {cjk_est}"
        );
        assert!(
            cjk_est > (cjk.text.len() / 4) as u32,
            "weighted estimate must exceed the legacy bytes/4 value for CJK"
        );
        let conservative = cjk.estimate_tokens_conservative();
        assert!(
            conservative >= cjk_est,
            "conservative estimator must never be smaller: {conservative} vs {cjk_est}"
        );
    }

    #[test]
    fn wire_estimates_omit_reasoning_when_excluded() {
        let mut msg = Message::assistant(
            "ok",
            vec![ToolCall {
                id: "c1".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            }],
        );
        msg.reasoning = Some("思考过程".repeat(200));

        assert!(msg.estimate_tokens_for_wire(true) > msg.estimate_tokens_for_wire(false) + 400);
        assert!(
            msg.estimate_tokens_conservative_for_wire(true)
                > msg.estimate_tokens_conservative_for_wire(false) + 700
        );
        assert!(msg.estimate_tokens_conservative_for_wire(false) < 50);
    }

    /// Regression: one admitted prompt must stay ONE row. The `/chat` driver used to
    /// persist the turn's prompt into the canonical snapshot and then submit it again,
    /// so history carried the same id twice — once bare, once with the injected
    /// `<system-reminder>` tail — doubling that turn's prompt tokens on every request.
    #[test]
    fn push_keeps_one_row_per_admitted_user_identity() {
        let mut c = Conversation::new();
        let mut first = Message::user("再讲清楚点");
        first.id = Some("req-1".into());
        c.push(first);

        // Second delivery of the SAME identity, already carrying the reminder tail.
        let mut second = Message::user(
            "再讲清楚点\n\n<system-reminder>\nCurrent date: 2026-11-08 (Sun)\n</system-reminder>",
        );
        second.id = Some("req-1".into());
        c.push(second);
        assert_eq!(
            c.messages.len(),
            1,
            "one admitted identity => one history row"
        );
        assert_eq!(c.messages[0].text, "再讲清楚点", "the stored row wins");

        // A different admitted prompt still appends normally.
        let mut third = Message::user("再说一遍");
        third.id = Some("req-2".into());
        c.push(third);
        assert_eq!(c.messages.len(), 2);

        // Synthetic context and id-less user rows have no admitted identity: keep them.
        c.push(Message::synthetic_user(
            "<system-reminder>\nambient\n</system-reminder>",
        ));
        c.push(Message::user("no identity"));
        assert_eq!(c.messages.len(), 4);
    }

    #[test]
    fn model_history_drops_reasoning_only_assistant_round() {
        let mut c = Conversation::new();
        c.push(Message::user("first"));
        let mut lost = Message::assistant("", Vec::new());
        lost.reasoning = Some("partial thinking".into());
        c.push(lost);
        c.push(Message::user("retry"));

        let wire = c.model_history();
        assert_eq!(
            wire.len(),
            2,
            "empty assistant round must not reach the wire"
        );
        assert!(wire.iter().all(|m| m.role == Role::User));
        // Storage still keeps the reasoning row for display/replay.
        assert_eq!(c.messages.len(), 3);
    }

    #[test]
    fn model_history_keeps_tool_results_verbatim() {
        let mut c = Conversation::new();
        c.push(Message::user("run build"));
        c.push(Message::assistant("running", vec![]));

        // 构造一个 40KB 的大型构建成功日志
        let big_success_output = format!(
            "Build started\n{}\n[exit code 0]\nFinished dev in 50s",
            "Compiling foo v0.1.0\n".repeat(1500)
        );
        assert!(big_success_output.len() > 30 * 1024);
        c.push(Message::tool_result("call-1", &big_success_output, false));

        // 压缩是 artifact middleware（执行时）的职责：wire 视图不得二次改写存储文本。
        // 存储与 wire 都逐字节等于原始结果。
        assert_eq!(c.messages[2].text, big_success_output);
        let wire_messages = c.model_history();
        assert_eq!(wire_messages[2].text, big_success_output);
    }

    #[test]
    fn model_history_forwards_workspace_migrated_while_dropping_other_internal_origins() {
        let mut c = Conversation::new();
        c.push(Message::user("hello"));
        c.push(Message::assistant("reply", Vec::new()));

        let mut diag = Message::assistant("upstream 503", Vec::new());
        diag.internal_origin = Some(TURN_DIAGNOSTIC_ORIGIN.into());
        c.push(diag);

        let mut cold = Message::synthetic_user("old summary");
        cold.internal_origin = Some(LEGACY_COLD_SUMMARY_ORIGIN.into());
        c.push(cold);

        let mut migrated =
            Message::synthetic_user("<system-reminder>\nswitched\n</system-reminder>");
        migrated.internal_origin = Some(WORKSPACE_MIGRATED_ORIGIN.into());
        c.push(migrated);

        c.push(Message::user("next question"));

        let wire = c.model_history();
        assert_eq!(wire.len(), 4);
        assert_eq!(
            wire[2].internal_origin.as_deref(),
            Some(WORKSPACE_MIGRATED_ORIGIN)
        );
        assert_eq!(wire[3].text, "next question");
        assert!(wire.iter().all(|m| {
            m.internal_origin.as_deref() != Some(TURN_DIAGNOSTIC_ORIGIN)
                && m.internal_origin.as_deref() != Some(LEGACY_COLD_SUMMARY_ORIGIN)
        }));
    }

    #[test]
    fn last_pressure_reads_latest_assistant_meta() {
        let mut c = Conversation::new();
        c.push(Message::user("hi"));
        assert_eq!(
            c.last_pressure(),
            (0, 0, 0.0),
            "no assistant meta yet → zeros"
        );
        let mut a = Message::assistant("ans", vec![]);
        a.meta = Some(MessageMeta {
            ctx_window: 128_000,
            used_tokens: 40_000,
            utilization: 0.3125,
            ..Default::default()
        });
        c.push(a);
        assert_eq!(c.last_pressure(), (128_000, 40_000, 0.3125));
    }

    #[test]
    fn last_context_tokens_includes_the_response_output() {
        let mut c = Conversation::new();
        assert_eq!(
            c.last_context_tokens(),
            0,
            "no assistant meta yet → no anchor"
        );
        let mut a = Message::assistant("ans", vec![]);
        a.meta = Some(MessageMeta {
            used_tokens: 40_000,
            tokens: crate::stream::TokenUsage {
                prompt: 40_000,
                completion: 5_000,
                cached: 0,
            },
            ..Default::default()
        });
        c.push(a);
        assert_eq!(
            c.last_context_tokens(),
            45_000,
            "the response output is part of the NEXT prompt"
        );
    }

    #[test]
    fn conversation_records_messages_in_order() {
        let mut c = Conversation::new();
        c.push(Message::user("hi"));
        c.push(Message::assistant("hello", vec![]));
        assert_eq!(c.messages.len(), 2);
        assert!(matches!(c.messages[0].role, Role::User));
        assert_eq!(c.messages[0].text, "hi");
        assert!(matches!(c.messages[1].role, Role::Assistant));

        let tr = Message::tool_result("call-1", "output", false);
        assert!(matches!(tr.role, Role::Tool));
        assert_eq!(tr.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(tr.text, "output");
    }

    fn call(id: &str, name: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: "{}".into(),
        }
    }

    #[test]
    fn user_with_images_carries_them_else_empty() {
        let m = Message::user_with_images(
            "hi",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "QUJD".into(),
                origin: None,
            }],
        );
        assert_eq!(m.images.len(), 1);
        assert_eq!(m.images[0].media_type, "image/png");
        assert!(
            Message::user("hi").images.is_empty(),
            "a plain user message has no images"
        );
    }

    #[test]
    fn message_serde_is_additive_for_images() {
        // An OLD snapshot message (no `images` field) must still deserialize → empty.
        let old = r#"{"role":"User","text":"hi","tool_calls":[],"tool_call_id":null,"is_error":false,"meta":null}"#;
        let m: Message = serde_json::from_str(old).unwrap();
        assert!(
            m.images.is_empty(),
            "missing images field defaults to empty"
        );
        // A round-trip with images preserves them losslessly.
        let with = Message::user_with_images(
            "x",
            vec![ImageContent {
                media_type: "image/png".into(),
                data: "AA".into(),
                origin: None,
            }],
        );
        let back: Message = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.images, with.images);
    }

    #[test]
    fn reasoning_blocks_default_empty_and_serde_additive() {
        // A plain assistant message has no signed reasoning blocks.
        assert!(
            Message::assistant("ans", vec![])
                .reasoning_blocks
                .is_empty(),
            "a plain assistant message carries no reasoning_blocks"
        );
        // An OLD snapshot (no `reasoning_blocks` field) must still deserialize → empty.
        let old = r#"{"role":"Assistant","text":"ans","tool_calls":[],"tool_call_id":null,"is_error":false,"meta":null}"#;
        let m: Message = serde_json::from_str(old).unwrap();
        assert!(
            m.reasoning_blocks.is_empty(),
            "missing reasoning_blocks defaults to empty"
        );
        // A round-trip with blocks preserves text + opaque + provider losslessly.
        let mut with = Message::assistant("ans", vec![]);
        with.reasoning_blocks = vec![
            ReasoningBlock {
                text: "let me think".into(),
                opaque: Some("sig-abc".into()),
                provider: Some("anthropic".into()),
                id: None,
                raw_item: Some(
                    serde_json::json!({"type": "thinking", "thinking": "let me think", "signature": "sig-abc"}),
                ),
                rejected_for: vec![],
            },
            // a redacted block: no readable text, opaque only.
            ReasoningBlock {
                text: String::new(),
                opaque: Some("redacted-data".into()),
                provider: Some("anthropic".into()),
                id: None,
                raw_item: Some(
                    serde_json::json!({"type": "redacted_thinking", "data": "redacted-data"}),
                ),
                rejected_for: vec!["responses:default::gpt-5.4".into()],
            },
        ];
        let back: Message = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.reasoning_blocks, with.reasoning_blocks);

        // Responses item id round-trips; older snapshots without `id`/`raw_item`/`rejected_for` stay empty.
        with.reasoning_blocks[0].id = Some("rs_abc".into());
        let back: Message = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.reasoning_blocks[0].id.as_deref(), Some("rs_abc"));
        let old_block = r#"{"text":"t","opaque":"sig","provider":"anthropic"}"#;
        let b: ReasoningBlock = serde_json::from_str(old_block).unwrap();
        assert_eq!(b.id, None);
        assert_eq!(b.raw_item, None);
        assert!(b.rejected_for.is_empty());
    }

    /// 身份契约：调用方铸造的 id 必须被 `push` 原样保留（只在缺省时才自动分配）。
    /// wire / display / 大纲跨端一致全靠这一条。
    #[test]
    fn push_preserves_a_caller_minted_message_id() {
        let mut conversation = Conversation::new();
        let mut user = Message::user("hello");
        user.id = Some("u-client-1".into());
        conversation.push(user);
        assert_eq!(
            conversation.messages[0].id.as_deref(),
            Some("u-client-1"),
            "a caller-minted id must survive the single append seam"
        );

        let mut auto = Message::user("auto");
        auto.id = None;
        conversation.push(auto);
        assert!(
            conversation.messages[1]
                .id
                .as_deref()
                .is_some_and(|id| id.starts_with("m-")),
            "an absent id is still auto-assigned at the append seam"
        );
    }

    // Mirrors production `cancel_backfills_missing_tool_results`: an assistant
    // message carrying 2 tool_calls and NO results → after backfill there are 2
    // tool-result messages, each "(cancelled)" / is_error=true, matching the
    // two call_ids; and existing messages are untouched (append-only).
    #[test]
    fn cancel_backfills_missing_tool_results() {
        let mut c = Conversation::new();
        c.push(Message::user("do two things"));
        c.push(Message::assistant(
            "calling",
            vec![call("call_1", "write"), call("call_2", "echo")],
        ));
        let before = c.messages.clone();
        assert_eq!(c.messages.len(), 2);

        c.backfill_cancelled_tool_results();

        // Append-only: original messages unchanged, two results appended.
        assert_eq!(c.messages.len(), 4);
        for (orig, now) in before.iter().zip(c.messages.iter()) {
            assert_eq!(orig.role, now.role);
            assert_eq!(orig.text, now.text);
            assert_eq!(orig.tool_calls, now.tool_calls);
            assert_eq!(orig.tool_call_id, now.tool_call_id);
        }

        let results: Vec<&Message> = c.messages.iter().filter(|m| m.role == Role::Tool).collect();
        assert_eq!(results.len(), 2, "exactly two (cancelled) results appended");
        let ids: Vec<&str> = results
            .iter()
            .filter_map(|m| m.tool_call_id.as_deref())
            .collect();
        assert!(ids.contains(&"call_1"));
        assert!(ids.contains(&"call_2"));
        for r in &results {
            assert_eq!(r.text, "(cancelled)");
            assert_eq!(r.role, Role::Tool);
        }
    }

    #[test]
    fn backfill_adds_only_one_result_for_a_duplicate_call_id() {
        let mut c = Conversation::new();
        c.push(Message::assistant(
            "calling",
            vec![call("same", "write"), call("same", "write")],
        ));

        c.backfill_interrupted_tool_results();

        let results: Vec<&Message> = c
            .messages
            .iter()
            .filter(|m| m.tool_call_id.as_deref() == Some("same"))
            .collect();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].text, "(interrupted before execution)");
        assert!(results[0].is_error);
    }

    // Mirrors production
    // `cancel_preserves_completed_tool_pairs_and_backfills_incomplete`: an
    // assistant with 2 tool_calls where ONE already has a real result → backfill
    // adds EXACTLY ONE "(cancelled)" result for the missing one; the real result
    // is untouched; no duplicates.
    #[test]
    fn cancel_preserves_completed_pairs_and_backfills_incomplete() {
        let mut c = Conversation::new();
        c.push(Message::user("read then edit"));
        c.push(Message::assistant("read", vec![call("call_1", "read")]));
        c.push(Message::tool_result("call_1", "fn main() {}", false));
        c.push(Message::assistant("edit", vec![call("call_2", "edit")]));
        let before = c.messages.clone();
        assert_eq!(c.messages.len(), 4);

        c.backfill_cancelled_tool_results();

        // Exactly one result appended (for call_2); the rest unchanged.
        assert_eq!(c.messages.len(), 5);
        for (orig, now) in before.iter().zip(c.messages.iter()) {
            assert_eq!(orig.text, now.text);
            assert_eq!(orig.tool_call_id, now.tool_call_id);
        }
        // The real result for call_1 is untouched (still success / real output).
        assert_eq!(c.messages[2].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(c.messages[2].text, "fn main() {}");
        // The single backfilled result is for call_2.
        let appended = &c.messages[4];
        assert_eq!(appended.role, Role::Tool);
        assert_eq!(appended.tool_call_id.as_deref(), Some("call_2"));
        assert_eq!(appended.text, "(cancelled)");
        // No duplicate result for call_1 (only one Tool message references it).
        let call1_results = c
            .messages
            .iter()
            .filter(|m| m.tool_call_id.as_deref() == Some("call_1"))
            .count();
        assert_eq!(
            call1_results, 1,
            "no duplicate (cancelled) for the completed call"
        );
    }

    // Backfill is idempotent: once every call has a result, a second call adds
    // nothing.
    #[test]
    fn backfill_is_idempotent_when_all_paired() {
        let mut c = Conversation::new();
        c.push(Message::assistant("x", vec![call("call_1", "echo")]));
        c.backfill_cancelled_tool_results();
        let len = c.messages.len();
        assert_eq!(len, 2);
        c.backfill_cancelled_tool_results();
        assert_eq!(
            c.messages.len(),
            len,
            "no second (cancelled) for an already-paired call"
        );
    }

    // A full Conversation — system + user + assistant-with-tool_calls + tool_result
    // (with tool_call_id/is_error) + a message carrying `meta` — survives a
    // serde_json round-trip BYTE-FOR-FIELD identically (PartialEq). This is the
    // losslessness contract the OLD `MessageSnapshot` violated: it dropped
    // `tool_calls` and `tool_call_id` and stringified `Role` via Debug.
    #[test]
    fn conversation_serde_roundtrip_is_lossless() {
        let mut c = Conversation::new();
        c.push(Message::system("you are neutral"));
        c.push(Message::user("read the file then summarize"));
        // assistant message carrying TWO tool_calls (id / name / arguments).
        c.push(Message::assistant(
            "calling tools",
            vec![
                ToolCall {
                    id: "call_1".into(),
                    name: "read".into(),
                    arguments: "{\"path\":\"/x\"}".into(),
                },
                ToolCall {
                    id: "call_2".into(),
                    name: "grep".into(),
                    arguments: "{\"q\":\"foo\"}".into(),
                },
            ],
        ));
        // a tool_result with tool_call_id set and is_error=true.
        c.push(Message::tool_result("call_1", "boom", true));
        // a message carrying a non-default `meta` sidecar AND stored `reasoning`
        // (a thinking model's prior-turn thinking, which a provider adapter echoes
        // back next turn — the kernel stores it losslessly here).
        let mut with_meta = Message::assistant("done", vec![]);
        with_meta.meta = Some(MessageMeta {
            tokens: TokenUsage {
                prompt: 50,
                completion: 7,
                cached: 3,
            },
            elapsed_ms: 123,
            reasoning_elapsed_ms: 0,
            ctx_window: 1000,
            used_tokens: 50,
            utilization: 0.05,
            round: 2,
            turn_id: 1,
            request_id: 2,
            provider_response_id: Some("resp_abc".into()),
            provider_model: Some("deepseek-v4-flash".into()),
            session_id: Some("sess-1".into()),
            finish_reason: "stop".into(),
            ttft_ms: Some(42),
            output_tps: Some(56.5),
            anchor_stale: false,
        });
        with_meta.reasoning = Some("thinking…".to_string());
        c.push(with_meta);

        let json = serde_json::to_string(&c).expect("Conversation must serialize");
        let back: Conversation =
            serde_json::from_str(&json).expect("Conversation must deserialize");

        // Whole-conversation equality proves NOTHING was dropped or mangled.
        assert_eq!(
            back, c,
            "round-trip must be lossless (Conversation PartialEq)"
        );

        // Spell out the bits the OLD lossy MessageSnapshot silently dropped, so a
        // regression to a lossy projection fails LOUDLY here:
        let asst = &back.messages[2];
        assert_eq!(
            asst.tool_calls.len(),
            2,
            "tool_calls must survive the round-trip"
        );
        assert_eq!(asst.tool_calls[0].id, "call_1");
        assert_eq!(asst.tool_calls[0].name, "read");
        assert_eq!(asst.tool_calls[0].arguments, "{\"path\":\"/x\"}");
        assert_eq!(asst.tool_calls[1].id, "call_2");

        let tr = &back.messages[3];
        assert_eq!(
            tr.tool_call_id.as_deref(),
            Some("call_1"),
            "tool_call_id must survive"
        );
        assert_eq!(tr.text, "boom");
        // is_error is a REAL semantic property (a real adapter echoes it to the
        // provider). It was silently dropped before; assert it now survives.
        assert!(
            tr.is_error,
            "tool_result is_error must survive the round-trip"
        );

        assert!(back.messages[4].meta.is_some(), "meta sidecar must survive");
        assert_eq!(back.messages[4].meta.as_ref().unwrap().round, 2);

        // The stored reasoning survives the round-trip (a provider adapter echoes
        // it back next turn; the kernel only stores it). It was DROPPED before
        // `Message.reasoning` existed.
        assert_eq!(
            back.messages[4].reasoning.as_deref(),
            Some("thinking…"),
            "stored reasoning must survive the round-trip"
        );
        // A non-thinking / non-assistant message has no reasoning.
        assert_eq!(
            back.messages[1].reasoning, None,
            "user message has no reasoning"
        );
        assert_eq!(
            back.messages[2].reasoning, None,
            "assistant w/o thinking has None"
        );
    }

    // ADDITIVE serde-default: a v1-style assistant message JSON WITHOUT a
    // `reasoning` field still deserializes (serde default → None), so an older
    // snapshot written before `Message.reasoning` existed is still readable.
    #[test]
    fn message_without_reasoning_field_defaults_to_none() {
        // No "reasoning" key — exactly what a v1 kernel wrote.
        let v1 = r#"{"role":"Assistant","text":"answer","tool_calls":[],"tool_call_id":null,"is_error":false,"meta":null,"synthetic":false}"#;
        let m: Message =
            serde_json::from_str(v1).expect("v1 message (no reasoning) must deserialize");
        assert_eq!(
            m.reasoning, None,
            "missing reasoning field defaults to None"
        );
        assert_eq!(m.text, "answer");

        // And a stored Some(..) reasoning serializes + round-trips standalone.
        let mut a = Message::assistant("ans", vec![]);
        a.reasoning = Some("let me think".into());
        let json = serde_json::to_string(&a).unwrap();
        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(back.reasoning.as_deref(), Some("let me think"));
        assert_eq!(back, a, "Message with reasoning round-trips losslessly");
    }

    #[test]
    fn message_without_internal_origin_field_defaults_to_none() {
        let v1 = r#"{"role":"Assistant","text":"answer","tool_calls":[],"tool_call_id":null,"is_error":false,"meta":null,"synthetic":false}"#;
        let m: Message =
            serde_json::from_str(v1).expect("v1 message (no internal_origin) must deserialize");
        assert!(m.internal_origin.is_none());

        let mut a = Message::assistant("No verification is needed.", vec![]);
        a.internal_origin = Some("verify_cadence".into());
        let json = serde_json::to_string(&a).unwrap();
        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(back.internal_origin.as_deref(), Some("verify_cadence"));
    }

    // `Role` serializes to its STABLE variant tag — the derived enum name is the
    // wire contract now (NOT a `{:?}` Debug artifact) — and round-trips.
    #[test]
    fn role_serializes_to_stable_tag() {
        assert_eq!(
            serde_json::to_string(&Role::Assistant).unwrap(),
            "\"Assistant\""
        );
        assert_eq!(serde_json::to_string(&Role::System).unwrap(), "\"System\"");
        assert_eq!(serde_json::to_string(&Role::User).unwrap(), "\"User\"");
        assert_eq!(serde_json::to_string(&Role::Tool).unwrap(), "\"Tool\"");
        let back: Role = serde_json::from_str("\"Assistant\"").unwrap();
        assert_eq!(back, Role::Assistant);
    }

    // The versioned envelope stamps the current SNAPSHOT_VERSION and carries the
    // full lossless messages; it round-trips and `from_conversation` mirrors the
    // conversation's messages exactly.
    #[test]
    fn session_snapshot_is_versioned_and_round_trips() {
        let mut c = Conversation::new();
        c.push(Message::system("persona"));
        c.push(Message::user("hi"));

        let snap = SessionSnapshot::from_conversation(&c);
        assert_eq!(
            snap.version, SNAPSHOT_VERSION,
            "constructor stamps the current version"
        );
        assert_eq!(
            snap.messages, c.messages,
            "from_conversation carries messages losslessly"
        );

        let json = serde_json::to_string(&snap).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snap, "SessionSnapshot round-trips");

        // `new` stamps the version too.
        let snap2 = SessionSnapshot::new(c.messages.clone());
        assert_eq!(snap2.version, SNAPSHOT_VERSION);
        assert_eq!(snap2.messages, c.messages);
    }

    // ── compaction MECHANISM (kernel L0) ──────────────────────────────────

    // sacred_floor protects a leading System message PLUS up to and including the
    // FIRST NON-SYNTHETIC user message. A synthetic user message that precedes the
    // first real user is NOT the anchor — only the real prompt anchors the floor.
    #[test]
    fn sacred_floor_protects_system_and_first_real_user() {
        let mut c = Conversation::new();
        c.push(Message::system("persona"));
        c.push(Message::user("task")); // first REAL user message → index 1
        c.push(Message::assistant("ok", vec![]));
        c.push(Message::user("more"));
        // floor = system(1) + through first real user(idx 1) = count 2.
        assert_eq!(c.sacred_floor(), 2);

        // A synthetic user BEFORE the first real user must not be the anchor.
        let mut c2 = Conversation::new();
        c2.push(Message::system("persona"));
        c2.push(Message::synthetic_user("[resume note]")); // synthetic, NOT anchor
        c2.push(Message::user("real task")); // first REAL user → index 2
        c2.push(Message::assistant("ok", vec![]));
        // floor must extend through the first REAL user (index 2) → count 3.
        assert_eq!(c2.sacred_floor(), 3);

        // No system, real user first.
        let mut c3 = Conversation::new();
        c3.push(Message::user("hi"));
        c3.push(Message::assistant("ho", vec![]));
        assert_eq!(c3.sacred_floor(), 1);

        // Frozen synthetic-user prefix (memory/skills/MCP) is inside the floor.
        let mut c4 = Conversation::new();
        c4.push(Message::system("persona"));
        c4.push(Message::synthetic_user("=== MEMORY ===\n- tabs"));
        c4.push(Message::synthetic_user("=== AVAILABLE SKILLS ===\n- x"));
        c4.push(Message::user("real task"));
        assert_eq!(c4.frozen_prefix_end(), 3);
        assert_eq!(c4.sacred_floor(), 4);

        // 6 leading System blocks without real user message are 100% sacred floor protected.
        let mut c5 = Conversation::new();
        for i in 1..=6 {
            c5.push(Message::system(format!("block_{i}")));
        }
        assert_eq!(
            c5.sacred_floor(),
            6,
            "all 6 leading systems protected before user prompt"
        );
        c5.push(Message::user("first user"));
        assert_eq!(c5.sacred_floor(), 7, "extends through first user");
    }

    #[test]
    fn reconcile_system_block_in_place_and_ordered() {
        let mut c = Conversation::new();
        c.push(Message::system("Block 1: Persona"));
        c.push(Message::system("Block 2: Rules"));

        // Insert Block 5 first
        c.reconcile_system_block(
            "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE",
            Some("=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nAGENTS.md".into()),
        );
        // Insert Block 6
        c.reconcile_system_block(
            "=== SESSION BASELINE",
            Some("=== SESSION BASELINE ===\nCWD".into()),
        );
        // Now insert Block 3 (Skills) — must insert BEFORE Block 5 (order 3 < 5)
        c.reconcile_system_block(
            "=== AVAILABLE SKILLS",
            Some("=== AVAILABLE SKILLS (*.md) ===\nskills".into()),
        );
        // Now insert Block 4 (MCP) — must insert BETWEEN Block 3 and Block 5 (3 < 4 < 5)
        c.reconcile_system_block(
            "=== MCP SERVER INSTRUCTIONS",
            Some("=== MCP SERVER INSTRUCTIONS ===\nmcp".into()),
        );

        assert_eq!(c.messages.len(), 6);
        assert!(c.messages[0].text.starts_with("Block 1"));
        assert!(c.messages[1].text.starts_with("Block 2"));
        assert!(c.messages[2].text.starts_with("=== AVAILABLE SKILLS"));
        assert!(c.messages[3]
            .text
            .starts_with("=== MCP SERVER INSTRUCTIONS"));
        assert!(c.messages[4]
            .text
            .starts_with("=== AUTHORITATIVE PROJECT INSTRUCTIONS"));
        assert!(c.messages[5].text.starts_with("=== SESSION BASELINE"));

        // Hot-reload Block 5 in place:
        c.reconcile_system_block(
            "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE",
            Some(
                "=== AUTHORITATIVE PROJECT INSTRUCTIONS & KNOWLEDGE (*.md) ===\nAGENTS.md v2"
                    .into(),
            ),
        );
        assert_eq!(c.messages.len(), 6, "no growth on refresh");
        assert!(c.messages[4].text.contains("v2"));

        // Remove Block 4 (None):
        c.reconcile_system_block("=== MCP SERVER INSTRUCTIONS", None);
        assert_eq!(c.messages.len(), 5);
        assert!(c.messages[3]
            .text
            .starts_with("=== AUTHORITATIVE PROJECT INSTRUCTIONS"));
    }

    #[test]
    fn reconcile_frozen_user_block_in_place_and_ordered() {
        let mut c = Conversation::new();
        c.push(Message::system("<environment>\npersona"));
        c.push(Message::system("<system_rules>\nrules"));
        c.push(Message::user("first real user task"));

        // Insert project instructions (order 60)
        c.reconcile_frozen_user_block(
            "<project_instructions>",
            Some("<project_instructions>\nAGENTS.md".into()),
        );
        // Insert memory (order 50) — must precede project_instructions
        c.reconcile_frozen_user_block("<memory>", Some("<memory>\n- preference".into()));
        // Insert available_skills (order 30) — must precede memory
        c.reconcile_frozen_user_block(
            "<available_skills>",
            Some("<available_skills>\n- skill1".into()),
        );
        // Insert mcp_server_instructions (order 40) — must sit between skills and memory
        c.reconcile_frozen_user_block(
            "<mcp_server_instructions>",
            Some("<mcp_server_instructions>\nserver instructions".into()),
        );

        assert_eq!(c.messages.len(), 7);
        assert!(c.messages[0].text.starts_with("<environment>"));
        assert!(c.messages[1].text.starts_with("<system_rules>"));
        assert!(c.messages[2].text.starts_with("<available_skills>"));
        assert!(c.messages[3].text.starts_with("<mcp_server_instructions>"));
        assert!(c.messages[4].text.starts_with("<memory>"));
        assert!(c.messages[5].text.starts_with("<project_instructions>"));
        assert_eq!(c.messages[6].text, "first real user task");

        // sacred_floor covers systems + all synthetic users + through the first real user: 7
        assert_eq!(c.sacred_floor(), 7);

        // Hot-reload memory in place:
        c.reconcile_frozen_user_block("<memory>", Some("<memory>\n- updated preference".into()));
        assert_eq!(c.messages.len(), 7, "no growth on refresh");
        assert_eq!(c.messages[4].text, "<memory>\n- updated preference");
    }

    #[test]
    fn reconcile_frozen_user_block_inserts_after_systems_as_synthetic_user() {
        let mut c = Conversation::new();
        c.push(Message::system("persona"));
        c.push(Message::system("=== SESSION CONTEXT ==="));
        c.push(Message::user("task"));
        c.reconcile_frozen_user_block("=== MEMORY ===", Some("=== MEMORY ===\n- tabs".into()));
        assert_eq!(c.messages[2].role, Role::User);
        assert!(c.messages[2].synthetic);
        assert!(c.messages[2].text.starts_with("=== MEMORY ==="));
        assert_eq!(c.messages[3].text, "task");
        assert_eq!(c.sacred_floor(), 4);
    }

    #[test]
    fn reconcile_frozen_user_block_converts_legacy_system_and_does_not_grow() {
        let mut c = Conversation::new();
        c.push(Message::system("persona"));
        c.push(Message::system("=== MEMORY ===\nstale"));
        c.push(Message::user("task"));
        c.reconcile_frozen_user_block("=== MEMORY ===", Some("=== MEMORY ===\nfresh".into()));
        assert_eq!(c.messages.len(), 3);
        assert_eq!(c.messages[1].role, Role::User);
        assert!(c.messages[1].synthetic);
        assert_eq!(c.messages[1].text, "=== MEMORY ===\nfresh");
        assert_eq!(c.messages[2].text, "task");
    }

    #[test]
    fn apply_plan_never_drains_frozen_user_prefix() {
        let mut c = Conversation::new();
        c.push(Message::system("PERSONA-FROZEN"));
        c.push(Message::synthetic_user("=== MEMORY ===\n- tabs"));
        c.push(Message::synthetic_user("=== AVAILABLE SKILLS ===\n- x"));
        c.push(Message::user("the task"));
        c.push(Message::assistant("aaaaaaaaaa", vec![]));
        c.push(Message::tool_result("c1", "bbbbbbbbbb", false));
        c.push(Message::assistant("cccccccccc", vec![]));
        c.push(Message::user("dddddddddd"));
        let floor = c.sacred_floor();
        assert_eq!(floor, 4);
        let prefix = c.messages[..floor].to_vec();
        let plan = CompactionPlan {
            drain_from: 0,
            drain_to: c.messages.len(),
            summary: Some("SUMMARIZED".into()),
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(report.committed, "drain of post-floor history must commit");
        assert_eq!(
            &c.messages[..floor],
            &prefix[..],
            "frozen user prefix survives"
        );
    }

    // Draining a middle range with a summary: messages shrink, ONE synthetic
    // Role::User summary appears at drain_from, system[0] byte-identical, epoch +1,
    // committed.
    #[test]
    fn apply_plan_drains_and_inserts_synthetic_summary_and_bumps_epoch() {
        let mut c = Conversation::new();
        c.push(Message::system("PERSONA-FROZEN"));
        c.push(Message::user("the task"));
        c.push(Message::assistant("aaaaaaaaaa", vec![]));
        c.push(Message::tool_result("c1", "bbbbbbbbbb", false));
        c.push(Message::assistant("cccccccccc", vec![]));
        c.push(Message::user("dddddddddd"));
        let floor = c.sacred_floor(); // 2
        let sys_before = c.messages[0].clone();
        let epoch_before = c.cache_epoch;

        // Drain [2,5): the three middle messages → replace with a short summary.
        let plan = CompactionPlan {
            drain_from: 2,
            drain_to: 5,
            summary: Some("summary".into()),
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);

        assert!(report.committed, "net-smaller plan must commit");
        assert_eq!(c.cache_epoch, epoch_before + 1, "epoch bumps by exactly 1");
        assert_eq!(report.epoch_before, epoch_before);
        assert_eq!(report.epoch_after, epoch_before + 1);
        // Was 6 messages; drained 3, inserted 1 summary → 4.
        assert_eq!(c.messages.len(), 4);
        // system unchanged byte-for-byte.
        assert_eq!(c.messages[0], sys_before);
        // sacred user prompt survives.
        assert_eq!(c.messages[1].text, "the task");
        // ONE synthetic Role::User summary at drain_from.
        let s = &c.messages[2];
        assert_eq!(s.role, Role::User);
        assert!(s.synthetic, "summary must be synthetic");
        assert_eq!(s.text, "summary");
        // trailing real user message preserved.
        assert_eq!(c.messages[3].text, "dddddddddd");
        assert!(report.removed > 0);
        assert!(report.bytes_after < report.bytes_before);
    }

    // The size proxy counts TOOL-CALL bytes, not just `text`: dropping a text-light but
    // tool-call-heavy message for a short summary is a NET REDUCTION and must commit (a
    // text-only proxy would refuse it, so tool-heavy histories could never compact).
    #[test]
    fn apply_plan_size_proxy_counts_tool_call_bytes_so_tool_heavy_summary_commits() {
        let big_args = format!("{{\"data\":\"{}\"}}", "x".repeat(500));
        let mut c = Conversation::new();
        c.push(Message::system("sys"));
        c.push(Message::user("task"));
        c.push(Message::assistant(
            "", // text-light…
            vec![crate::tool::ToolCall {
                id: "c1".into(),
                name: "t".into(),
                arguments: big_args,
            }], // …tool-call-heavy
        ));
        c.push(Message::tool_result("c1", "ok", false));
        c.push(Message::user("next"));
        let floor = c.sacred_floor(); // 2 (system + first user)

        // Drain the tool-heavy assistant+result pair [2,4), replace with a 100-char
        // summary. Text-only proxy: ~0 drained text vs +100 summary → would REFUSE.
        // Counting the ~500-byte tool arguments makes it a clear net reduction.
        let plan = CompactionPlan {
            drain_from: 2,
            drain_to: 4,
            summary: Some("S".repeat(100)),
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);

        assert!(
            report.committed,
            "dropping a tool-call-heavy message for a short summary must be a net reduction (tool_call bytes counted), not refused by a text-only proxy"
        );
        assert!(report.bytes_before > report.bytes_after);
    }

    // A plan whose result is NOT smaller (summary longer than what it replaces, or
    // noop) → messages byte-identical AND cache_epoch UNCHANGED AND committed=false.
    #[test]
    fn apply_plan_refuses_net_loss_and_does_not_bump_epoch() {
        let mut c = Conversation::new();
        c.push(Message::system("sys"));
        c.push(Message::user("task"));
        c.push(Message::assistant("x", vec![])); // tiny middle
        c.push(Message::user("y"));
        let floor = c.sacred_floor();
        let before = c.messages.clone();
        let epoch_before = c.cache_epoch;

        // Summary far longer than the 1-byte "x" it replaces → NOT net smaller.
        let plan = CompactionPlan {
            drain_from: 2,
            drain_to: 3,
            summary: Some("a very long summary that is bigger".into()),
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(!report.committed, "net-loss plan must REFUSE");
        assert_eq!(c.messages, before, "messages byte-identical on refuse");
        assert_eq!(c.cache_epoch, epoch_before, "epoch UNCHANGED on refuse");

        // A noop plan also refuses and never burns an epoch.
        let report2 = c.apply_plan(CompactionPlan::noop(), floor);
        assert!(!report2.committed);
        assert_eq!(c.messages, before);
        assert_eq!(c.cache_epoch, epoch_before, "noop never bumps epoch");
    }

    // A plan with drain_from=0 (trying to remove system/first-user) → clamped to
    // sacred_floor; the protected prefix survives byte-identical.
    #[test]
    fn apply_plan_never_drains_below_sacred_floor() {
        let mut c = Conversation::new();
        c.push(Message::system("SYS-FROZEN"));
        c.push(Message::user("TASK-FROZEN"));
        c.push(Message::assistant("mmmmmmmmmm", vec![]));
        c.push(Message::tool_result("c1", "nnnnnnnnnn", false));
        c.push(Message::user("oooooooooo"));
        let floor = c.sacred_floor(); // 2
        let sys = c.messages[0].clone();
        let task = c.messages[1].clone();

        // Try to drain from 0 across the whole prefix — must be clamped to floor.
        let plan = CompactionPlan {
            drain_from: 0,
            drain_to: 4,
            summary: Some("s".into()),
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(report.committed);
        // protected prefix survives byte-identical, still at indices 0,1.
        assert_eq!(c.messages[0], sys);
        assert_eq!(c.messages[1], task);
        // summary inserted at the floor, not before it.
        assert_eq!(c.messages[2].role, Role::User);
        assert!(c.messages[2].synthetic);
        assert_eq!(c.messages[2].text, "s");
    }

    // A rewrite of a tool_result's text → that message's text changes, others
    // untouched, epoch bumps iff net smaller. (Fixture is API-valid: the assistant
    // carries the `c1` tool_call that the tool_result pairs with, so the kernel's
    // pair-validity repair is a no-op here and the in-place rewrite is what's tested.)
    #[test]
    fn apply_plan_rewrites_in_place_are_applied() {
        let mut c = Conversation::new();
        c.push(Message::system("sys"));
        c.push(Message::user("task"));
        c.push(Message::assistant("call", vec![call("c1", "read")]));
        c.push(Message::tool_result(
            "c1",
            "HUGE TOOL OUTPUT THAT IS LONG",
            false,
        ));
        c.push(Message::user("next"));
        let floor = c.sacred_floor();
        let epoch_before = c.cache_epoch;

        // Rewrite the tool_result (idx 3) in place to a short stub; no drain.
        let plan = CompactionPlan {
            rewrites: vec![(3, "[stubbed]".into())],
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(report.committed, "rewrite that shrinks bytes must commit");
        assert_eq!(c.cache_epoch, epoch_before + 1);
        assert_eq!(c.messages[3].text, "[stubbed]");
        assert_eq!(
            c.messages[3].tool_call_id.as_deref(),
            Some("c1"),
            "other fields untouched"
        );
        // siblings untouched.
        assert_eq!(c.messages[2].text, "call");
        assert_eq!(c.messages[4].text, "next");
        assert_eq!(c.messages.len(), 5, "rewrite does not change count");

        // An out-of-range rewrite index is skipped (never panics) and, alone, is a
        // no-op → refuse.
        let mut c2 = c.clone();
        let epoch2 = c2.cache_epoch;
        let report2 = c2.apply_plan(
            CompactionPlan {
                rewrites: vec![(999, "x".into())],
                ..CompactionPlan::default()
            },
            c2.sacred_floor(),
        );
        assert!(
            !report2.committed,
            "out-of-range rewrite that changes nothing must refuse"
        );
        assert_eq!(c2.cache_epoch, epoch2);
    }

    // Snapshot serde round-trip preserves cache_epoch and synthetic; and a v1-style
    // JSON WITHOUT those fields still deserializes via serde default → epoch 0,
    // synthetic false.
    #[test]
    fn snapshot_round_trips_cache_epoch_and_synthetic() {
        let mut c = Conversation::new();
        c.cache_epoch = 3;
        c.push(Message::system("sys"));
        c.push(Message::user("task"));
        c.push(Message::synthetic_user("[cold summary]"));

        let snap = SessionSnapshot::from_conversation(&c);
        assert_eq!(snap.cache_epoch, 3, "from_conversation copies cache_epoch");
        let json = serde_json::to_string(&snap).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cache_epoch, 3, "cache_epoch survives round-trip");
        assert!(back.messages[2].synthetic, "synthetic survives round-trip");
        assert!(!back.messages[0].synthetic);

        // A v1-style JSON with NO cache_epoch / synthetic fields still loads
        // (serde default → epoch 0, synthetic false).
        let v1 = r#"{"version":1,"messages":[{"role":"User","text":"hi","tool_calls":[],"tool_call_id":null,"is_error":false,"meta":null}]}"#;
        let loaded: SessionSnapshot =
            serde_json::from_str(v1).expect("v1 snapshot must still deserialize");
        assert_eq!(loaded.cache_epoch, 0, "missing cache_epoch defaults to 0");
        assert!(
            !loaded.messages[0].synthetic,
            "missing synthetic defaults to false"
        );

        // `new` defaults epoch 0.
        let snap2 = SessionSnapshot::new(vec![Message::user("x")]);
        assert_eq!(snap2.cache_epoch, 0);
    }

    // ── BLOCKER 1 — pair-validity (orphan scrub + dangling repair) ───────────

    /// Returns Err(reason) if `msgs` is NOT API-pair-valid: every assistant
    /// `tool_call.id` must have exactly one following `tool_result` carrying that
    /// `tool_call_id`, and every `tool_result`'s `tool_call_id` must have a
    /// PRECEDING assistant `tool_call`.
    fn check_pair_valid(msgs: &[Message]) -> Result<(), String> {
        // Every assistant tool_call → exactly one FOLLOWING result with that id.
        for (i, m) in msgs.iter().enumerate() {
            if m.role == Role::Assistant {
                for tc in &m.tool_calls {
                    let following = msgs[i + 1..]
                        .iter()
                        .filter(|r| r.tool_call_id.as_deref() == Some(tc.id.as_str()))
                        .count();
                    if following != 1 {
                        return Err(format!(
                            "tool_call {} has {} following results (want exactly 1)",
                            tc.id, following
                        ));
                    }
                }
            }
        }
        // Every tool_result → a PRECEDING assistant tool_call with that id.
        for (i, m) in msgs.iter().enumerate() {
            if m.role == Role::Tool {
                let id = m.tool_call_id.as_deref().unwrap_or("");
                let preceded = msgs[..i].iter().any(|a| {
                    a.role == Role::Assistant && a.tool_calls.iter().any(|tc| tc.id == id)
                });
                if !preceded {
                    return Err(format!(
                        "tool_result {id} is an ORPHAN (no preceding tool_call)"
                    ));
                }
            }
        }
        Ok(())
    }

    // A history with interleaved tool_call/tool_result pairs: for EVERY keep_recent,
    // SummarizeOldest's plan applied via apply_plan must leave PAIR-VALID messages —
    // no orphan tool_result (pair split by the drain) and no dangling tool_call.
    // (This is the probe the reviewer used against the real bug, made permanent.)
    #[tokio::test]
    async fn apply_plan_never_leaves_orphan_or_dangling_for_any_keep_recent() {
        use crate::testkit::SummarizeOldestStrategy;
        let base: Vec<Message> = vec![
            Message::system("PERSONA"),
            Message::user("the task"),
            Message::assistant("call one", vec![call("c1", "echo")]),
            Message::tool_result("c1", "result one is fairly long here", false),
            Message::user("an interleaved user note"),
            Message::assistant("call two", vec![call("c2", "echo")]),
            Message::tool_result("c2", "result two is also fairly long", false),
            Message::assistant("call three", vec![call("c3", "echo")]),
            Message::tool_result("c3", "result three padding padding", false),
            Message::assistant("final answer with some length to it", vec![]),
        ];
        let len = base.len();
        for keep_recent in 0..=len {
            let mut c = Conversation {
                messages: base.clone(),
                cache_epoch: 0,
                compaction_baseline_tokens: None,
            };
            let floor = c.sacred_floor();
            let view = CompactionView {
                messages: &c.messages,
                trigger: CompactTrigger::Manual { focus: None },
                ctx_window: 1000,
                used_tokens: 0,
                utilization: 0.0,
                sacred_floor: floor,
                at_turn_boundary: true,
                now_ms: 0,
                compact_threshold: None,
                allow_tier15_fallback: true,
                compaction_baseline_tokens: None,
                ..CompactionView::default()
            };
            let plan = SummarizeOldestStrategy { keep_recent }.plan(&view).await;
            c.apply_plan(plan, floor);
            check_pair_valid(&c.messages).unwrap_or_else(|e| {
                panic!(
                    "keep_recent={keep_recent} produced an INVALID pairing: {e}\n{:#?}",
                    c.messages
                )
            });
        }
    }

    // repair_pairing in isolation: it DROPS an orphan tool_result and BACKFILLS a
    // dangling tool_call (inserting the stub right AFTER its assistant call).
    #[test]
    fn repair_pairing_drops_orphan_and_backfills_dangling_in_order() {
        // Orphan: a tool_result whose call was removed. Dangling: an assistant call
        // with no result.
        let mut msgs = vec![
            Message::system("sys"),
            Message::user("task"),
            Message::tool_result("orphan", "leftover result", false), // ORPHAN
            Message::assistant("calling", vec![call("dang", "echo")]), // DANGLING
            Message::user("trailing"),
        ];
        Conversation::repair_pairing(&mut msgs);
        check_pair_valid(&msgs).expect("must be pair-valid after repair");
        // Orphan gone.
        assert!(
            !msgs
                .iter()
                .any(|m| m.tool_call_id.as_deref() == Some("orphan")),
            "orphan tool_result must be dropped"
        );
        // Dangling backfilled with a (cancelled) result RIGHT AFTER its call.
        let dang_call_idx = msgs
            .iter()
            .position(|m| m.tool_calls.iter().any(|tc| tc.id == "dang"))
            .unwrap();
        let after = &msgs[dang_call_idx + 1];
        assert_eq!(after.role, Role::Tool);
        assert_eq!(after.tool_call_id.as_deref(), Some("dang"));
        assert_eq!(after.text, "(cancelled)");
        assert!(after.is_error);
    }

    // repair_pairing is a NO-OP on an already-valid history (the orphan scrub /
    // dangling repair must not perturb well-formed pairs — claim 22/23 safety).
    #[test]
    fn repair_pairing_is_noop_on_valid_history() {
        let valid = vec![
            Message::system("sys"),
            Message::user("task"),
            Message::assistant("call", vec![call("c1", "echo")]),
            Message::tool_result("c1", "out", false),
            Message::assistant("done", vec![]),
        ];
        let mut msgs = valid.clone();
        Conversation::repair_pairing(&mut msgs);
        assert_eq!(
            msgs, valid,
            "repair_pairing must be a no-op on an already-valid history"
        );
    }

    #[test]
    fn repair_pairing_enforces_immediate_order_and_drops_duplicates() {
        let mut msgs = vec![
            Message::tool_result("reuse", "too early", false),
            Message::assistant("call", vec![call("reuse", "echo"), call("other", "echo")]),
            Message::user("interleaved"),
            Message::tool_result("reuse", "too late", false),
            Message::assistant("call again", vec![call("reuse", "echo")]),
            Message::tool_result("reuse", "current", false),
            Message::tool_result("reuse", "duplicate", false),
        ];

        Conversation::repair_pairing(&mut msgs);

        assert_eq!(msgs[0].role, Role::Assistant);
        assert_eq!(msgs[1].tool_call_id.as_deref(), Some("reuse"));
        assert_eq!(msgs[1].text, "(cancelled)");
        assert_eq!(msgs[2].tool_call_id.as_deref(), Some("other"));
        assert_eq!(msgs[2].text, "(cancelled)");
        assert_eq!(msgs[3].role, Role::User);
        assert_eq!(msgs[4].role, Role::Assistant);
        assert_eq!(msgs[5].tool_call_id.as_deref(), Some("reuse"));
        assert_eq!(msgs[5].text, "current");
        assert_eq!(
            msgs.len(),
            6,
            "early, late, and duplicate results are dropped"
        );
    }

    // ── BLOCKER 2 — rewrites respect the sacred floor ────────────────────────

    // A rewrite targeting an index in the protected prefix (system idx 0 and the
    // first real user idx 1) is IGNORED; an in-range rewrite still applies.
    #[test]
    fn apply_plan_rewrite_cannot_touch_sacred_prefix() {
        let mut c = Conversation::new();
        c.push(Message::system("SYSTEM-PERSONA"));
        c.push(Message::user("THE-REAL-TASK"));
        c.push(Message::assistant(
            "middle that is long enough to shrink",
            vec![],
        ));
        c.push(Message::user("tail"));
        let floor = c.sacred_floor(); // 2
        let sys_before = c.messages[0].clone();
        let user_before = c.messages[1].clone();
        let epoch_before = c.cache_epoch;

        // Rewrites at idx 0 (system) and idx 1 (first real user) MUST be ignored;
        // the in-range rewrite at idx 2 (shrinking the middle) applies → commit.
        let plan = CompactionPlan {
            rewrites: vec![
                (0, "HACKED".into()),
                (1, "HACKED".into()),
                (2, "short".into()),
            ],
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(
            report.committed,
            "the in-range shrinking rewrite must commit"
        );
        assert_eq!(c.cache_epoch, epoch_before + 1);
        // Sacred prefix BYTE-IDENTICAL (rewrites ignored).
        assert_eq!(c.messages[0], sys_before, "system must be byte-identical");
        assert_eq!(
            c.messages[1], user_before,
            "first real user must be byte-identical"
        );
        // The in-range rewrite applied.
        assert_eq!(c.messages[2].text, "short");
    }

    // ── BUG 1 — rewrite-index space combines drain + summary + rewrite ───────

    // The load-bearing combining case: a plan that DRAINS a middle range, inserts a
    // SUMMARY, AND rewrites a message ORIGINALLY AFTER drain_to. Rewrite indices are
    // ORIGINAL `self.messages` indices, so `apply_plan` must TRANSLATE them
    // (accounting for the removed range + the summary-insert shift). Assert:
    //   * the rewrite targeting an ORIGINAL index after drain_to hits the CORRECT
    //     surviving message (not an off-by-N neighbor),
    //   * a rewrite targeting a DRAINED index is silently skipped,
    //   * a rewrite targeting the sacred prefix is skipped.
    #[test]
    fn apply_plan_rewrite_index_translates_with_drain_and_summary() {
        let mut c = Conversation::new();
        c.push(Message::system("SYS-FROZEN")); // 0 sacred
        c.push(Message::user("THE-TASK")); // 1 sacred (first real user) → floor 2
                                           // Drained pair (idx 2,3): assistant call c1 + its result, both inside [2,4).
        c.push(Message::assistant(
            "drain me A long enough",
            vec![call("c1", "echo")],
        )); // 2
        c.push(Message::tool_result("c1", "drain me B also long", false)); // 3
                                                                           // Surviving pair AFTER drain_to (idx 4,5): assistant call c2 + its result.
        c.push(Message::assistant(
            "SURVIVOR keep me",
            vec![call("c2", "echo")],
        )); // 4
        c.push(Message::tool_result(
            "c2",
            "ORIGINAL TOOL OUTPUT THAT IS LONG ENOUGH",
            false,
        )); // 5 ← rewrite target
        c.push(Message::user("TAIL keep me")); // 6
        let floor = c.sacred_floor(); // 2
        let sys_before = c.messages[0].clone();
        let task_before = c.messages[1].clone();
        let survivor_before = c.messages[4].clone();
        let tail_before = c.messages[6].clone();
        let epoch_before = c.cache_epoch;

        // Drain [2,4); insert a summary at floor; rewrites in ORIGINAL index space:
        //   (5, …)        → surviving tool result AFTER drain_to → must apply, translated.
        //   (3, "SKIPPED")→ inside the drained range → must be skipped.
        //   (0, "HACKED") → sacred prefix → must be skipped.
        let plan = CompactionPlan {
            drain_from: 2,
            drain_to: 4,
            summary: Some("s".into()),
            rewrites: vec![
                (5, "[stub]".into()),
                (3, "SHOULD-BE-SKIPPED-DRAINED".into()),
                (0, "HACKED".into()),
            ],
            ..CompactionPlan::default()
        };
        let report = c.apply_plan(plan, floor);
        assert!(report.committed, "net-smaller combining plan must commit");
        assert_eq!(c.cache_epoch, epoch_before + 1);

        // Post-compaction layout:
        //   [0]=SYS [1]=TASK [2]=summary(synthetic) [3]=SURVIVOR(orig4)
        //   [4]=tool result(orig5, REWRITTEN) [5]=TAIL(orig6)
        // 7 original - 2 drained + 1 summary = 6.
        assert_eq!(
            c.messages.len(),
            6,
            "7 original - 2 drained + 1 summary = 6"
        );
        // Sacred prefix byte-identical (the (0,..) rewrite was skipped).
        assert_eq!(
            c.messages[0], sys_before,
            "system byte-identical, sacred rewrite skipped"
        );
        assert_eq!(c.messages[1], task_before, "task byte-identical");
        // Summary inserted at the floor.
        assert!(c.messages[2].synthetic && c.messages[2].text == "s");
        // SURVIVOR (orig 4) is unchanged — it was NOT the rewrite target.
        assert_eq!(
            c.messages[3], survivor_before,
            "survivor assistant untouched"
        );
        // The CORRECT surviving message (orig 5 → candidate 4) got the rewrite,
        // NOT an off-by-N neighbor.
        assert_eq!(
            c.messages[4].text, "[stub]",
            "rewrite hit the translated index"
        );
        assert_eq!(
            c.messages[4].tool_call_id.as_deref(),
            Some("c2"),
            "and it is the right message"
        );
        // The drained-index rewrite never resurfaced anywhere.
        assert!(
            !c.messages
                .iter()
                .any(|m| m.text == "SHOULD-BE-SKIPPED-DRAINED"),
            "a rewrite of a drained index must be silently skipped"
        );
        // No message got HACKED.
        assert!(
            !c.messages.iter().any(|m| m.text == "HACKED"),
            "sacred-prefix rewrite skipped"
        );
        // Tail preserved.
        assert_eq!(c.messages[5], tail_before, "trailing user preserved");
    }

    // NoCompaction (the neutral default strategy) returns a noop plan.
    #[tokio::test]
    async fn no_compaction_plans_noop() {
        let msgs = vec![Message::system("s"), Message::user("u")];
        let view = CompactionView {
            messages: &msgs,
            trigger: CompactTrigger::Auto { utilization: 0.9 },
            ctx_window: 1000,
            used_tokens: 900,
            utilization: 0.9,
            sacred_floor: 2,
            at_turn_boundary: true,
            now_ms: 0,
            compact_threshold: Some(0.88),
            allow_tier15_fallback: true,
            compaction_baseline_tokens: None,
            ..CompactionView::default()
        };
        let plan = NoCompaction.plan(&view).await;
        assert!(plan.is_noop(), "NoCompaction must return a noop plan");
        assert_eq!(plan, CompactionPlan::noop());
    }

    #[test]
    fn anchored_context_tokens_adds_trailing_and_falls_back_after_newer_anchor() {
        let mut c = Conversation::new();
        assert!(c.anchored_context_tokens(true, 0).is_none());

        c.push(Message::system("sys"));
        c.push(Message::user("run checks"));
        let mut a1 = Message::assistant("calling read", vec![call("c1", "read")]);
        a1.meta = Some(MessageMeta {
            ctx_window: 262_000,
            used_tokens: 180_000,
            ..Default::default()
        });
        c.push(a1);
        let tool_msg = Message::tool_result("c1", &"X".repeat(40_000), false);
        let expected_trailing = tool_msg.estimate_tokens_conservative_for_wire(true);
        c.push(tool_msg);

        let (win, total) = c
            .anchored_context_tokens(true, 0)
            .expect("has assistant meta");
        assert_eq!(win, 262_000);
        assert_eq!(total, 180_000 + expected_trailing);

        // 若之后出现了更新的压缩锚点（实测 meta 在锚点之前），回退到当前全量消息的非保守字节估算，不再累加压缩前基线。
        c.push(Message::synthetic_user(
            "<!-- jeikcode:anchor v1 -->\n## 1. Original User Messages\n- run checks".to_string(),
        ));
        let expected_full: u32 = c
            .messages
            .iter()
            .map(|m| m.estimate_tokens_for_wire(true))
            .fold(0u32, u32::saturating_add);
        let (win2, total2) = c
            .anchored_context_tokens(true, 0)
            .expect("still finds meta");
        assert_eq!(win2, 262_000);
        assert_eq!(total2, expected_full);
        assert!(total2 < 180_000);
    }

    #[test]
    fn anchored_context_tokens_uses_prompt_plus_completion_anchor() {
        // Provider-measured anchor = the response's context occupancy (prompt + completion).
        // `used_tokens` is prompt-only; using it would drop the last reply (the 1-2K gap).
        let mut c = Conversation::new();
        c.push(Message::system("sys"));
        c.push(Message::user("q"));
        let mut a1 = Message::assistant("answer", vec![]);
        a1.meta = Some(MessageMeta {
            ctx_window: 1_000_000,
            used_tokens: 100_000,
            tokens: TokenUsage {
                prompt: 100_000,
                completion: 2_500,
                cached: 0,
            },
            ..Default::default()
        });
        c.push(a1);
        let (win, total) = c.anchored_context_tokens(true, 12_000).expect("has meta");
        assert_eq!(win, 1_000_000);
        assert_eq!(
            total, 102_500,
            "anchor must be prompt + completion, not used_tokens"
        );
    }

    #[test]
    fn anchored_context_tokens_falls_back_when_meta_is_stale() {
        // After compaction the surviving assistant meta is a scaled estimate (anchor_stale).
        // It must not anchor the watermark: fall back to the whole-history estimate plus tool defs.
        let mut c = Conversation::new();
        c.push(Message::system("sys"));
        c.push(Message::user("q"));
        let mut a1 = Message::assistant("answer", vec![]);
        a1.meta = Some(MessageMeta {
            ctx_window: 1_000_000,
            used_tokens: 500_000,
            tokens: TokenUsage {
                prompt: 500_000,
                completion: 2_000,
                cached: 0,
            },
            anchor_stale: true,
            ..Default::default()
        });
        c.push(a1);
        let mut diag = Message::user("display only diagnostic");
        diag.internal_origin = Some(TURN_DIAGNOSTIC_ORIGIN.into());
        c.push(diag);

        let expected_full: u32 = c
            .messages
            .iter()
            .filter(|m| m.is_wire_forwarded())
            .map(|m| m.estimate_tokens_for_wire(true))
            .fold(0u32, u32::saturating_add);
        let tool_defs_est = 12_000;
        let (win, total) = c
            .anchored_context_tokens(true, tool_defs_est)
            .expect("still finds meta");
        assert_eq!(win, 1_000_000);
        assert_eq!(total, expected_full + tool_defs_est);
        assert!(total < 500_000, "stale anchor must not leak into the total");
    }
}

#[cfg(test)]
mod post_compaction_estimate_tests {
    use super::estimate_post_compaction_prompt_tokens;

    #[test]
    fn preserves_fixed_non_history_overhead() {
        // measured 100k, tool-defs fixed 20k, history estimates before/after 80k/20k:
        // k = (100k - 20k) / 80k = 1.0 => 20k fixed + 20k history = 40k.
        assert_eq!(
            estimate_post_compaction_prompt_tokens(
                100_000, 80_000, 20_000, 20_000, 400_000, 80_000
            ),
            40_000
        );
    }

    #[test]
    fn scales_history_by_observed_estimator_ratio() {
        // History estimator was 25% low before compaction (measured 100k vs est 80k,
        // no tool defs): the same bias is projected onto the post-compaction history.
        assert_eq!(
            estimate_post_compaction_prompt_tokens(100_000, 80_000, 10_000, 0, 400_000, 80_000),
            12_500
        );
    }

    #[test]
    fn estimator_bias_is_not_absorbed_into_fixed_overhead() {
        // Live epoch-22 numbers: measured 907,406, history before 763k / after 193.5k,
        // tool defs 12,948. The old subtraction formula reported 337.8K; explicit fixed
        // overhead + ratio-calibrated history lands at ~239.8K.
        let est = estimate_post_compaction_prompt_tokens(
            907_406, 763_000, 193_500, 12_948, 3_926_749, 775_494,
        );
        assert!((239_000..=240_500).contains(&est), "got {est}");
    }

    #[test]
    fn clamps_extreme_estimator_ratio() {
        // Wildly underestimated history: k clamps to 1.25 => 12k + 1.25 * 90k.
        let low = estimate_post_compaction_prompt_tokens(
            900_000, 90_000, 90_000, 12_000, 400_000, 80_000,
        );
        assert_eq!(low, 12_000 + 112_500);
        // Wildly overestimated history: k clamps to 0.8 => 12k + 0.8 * 50k.
        let high = estimate_post_compaction_prompt_tokens(
            90_000, 500_000, 50_000, 12_000, 400_000, 80_000,
        );
        assert_eq!(high, 12_000 + 40_000);
    }

    #[test]
    fn falls_back_to_byte_ratio_without_anchor() {
        assert_eq!(
            estimate_post_compaction_prompt_tokens(0, 0, 0, 0, 40_000, 20_000),
            5_000
        );
    }
}
