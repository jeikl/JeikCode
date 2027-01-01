//! In-turn provider hot-swap seam.
//!
//! The kernel owns one `Arc<dyn LlmProvider>` for an Agent's lifetime. A normal
//! `/model` switch rebuilds the Agent, which terminates the in-flight turn. The
//! "runtime model switch" setting instead needs to keep the SAME conversation
//! and swap only the provider used by the NEXT model request, exactly like a
//! steer fold. `SwappableProvider` is that seam: `swap_pending` stores the
//! candidate, and `chat_stream` applies it at the next round boundary.
//!
//! The swap is purely a transport/attribution concern; the conversation and the
//! kernel message stream are untouched, so no timing/label metadata reaches the
//! model context.

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use async_trait::async_trait;
use futures::stream::BoxStream;
use jeikcode_kernel::message::Message;
use jeikcode_kernel::provider::{
    ChatOptions, LlmProvider, PinnedProviderSnapshot, ToolSignatureBypassMode,
};
use jeikcode_kernel::stream::{ProviderError, StreamEvent};
use jeikcode_kernel::tool::ToolDef;

use crate::runtime::CodingRuntimeEvent;

/// One queued provider candidate. `requested_at_ms` is stamped when the user
/// asked for the switch; `applied_at_ms` when the next model request starts.
struct PendingSwap {
    provider: Arc<dyn LlmProvider>,
    provider_name: String,
    model: String,
    chat_options: Option<ChatOptions>,
    thinking_budget: Option<u32>,
    requested_at_ms: u64,
    on_applied: Option<Box<dyn FnOnce() + Send>>,
}

pub struct SwappableProvider {
    inner: RwLock<Arc<dyn LlmProvider>>,
    /// Leaked model strings: the `LlmProvider::model_name(&self) -> &str`
    /// contract cannot borrow through a lock. A swap is a rare user action, so
    /// leaking one tiny `model` id per switch is bounded and safe.
    model_name: RwLock<&'static str>,
    /// 与当前生效或已入队切换保持同步的请求参数，确保运行中热切换时新轮次同时取得新参数。
    chat_options: RwLock<Option<ChatOptions>>,
    /// 空闲 `/model` 重装时留存的旧大窗口跨模型快照（同一模型调小窗口不写入）。
    previous_downshift: RwLock<Option<PinnedProviderSnapshot>>,
    pending: Mutex<Option<PendingSwap>>,
    session_id: OnceLock<String>,
    event_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<CodingRuntimeEvent>>>,
}

/// Monotonic-ish wall clock; this seam is observability, not scheduling.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn leak_model(model: &str) -> &'static str {
    Box::leak(model.to_string().into_boxed_str())
}

impl SwappableProvider {
    pub fn new(provider: Arc<dyn LlmProvider>, model: &str) -> Self {
        Self {
            inner: RwLock::new(provider),
            model_name: RwLock::new(leak_model(model)),
            chat_options: RwLock::new(None),
            previous_downshift: RwLock::new(None),
            pending: Mutex::new(None),
            session_id: OnceLock::new(),
            event_tx: Mutex::new(None),
        }
    }

    /// 创建绑定初始请求选项的热切换槽位，使 `RunningAgent` 始终按当前生效模型获取参数。
    pub fn new_with_options(
        provider: Arc<dyn LlmProvider>,
        model: &str,
        options: Option<ChatOptions>,
    ) -> Self {
        Self {
            inner: RwLock::new(provider),
            model_name: RwLock::new(leak_model(model)),
            chat_options: RwLock::new(options),
            previous_downshift: RwLock::new(None),
            pending: Mutex::new(None),
            session_id: OnceLock::new(),
            event_tx: Mutex::new(None),
        }
    }

    /// Install the runtime event channel after the owner loop has created it.
    pub fn set_event_sender(&self, tx: tokio::sync::mpsc::UnboundedSender<CodingRuntimeEvent>) {
        *self
            .event_tx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(tx);
    }

    /// Queue a provider for the next `chat_stream` (next kernel round).
    /// Returns the request timestamp for the ops log.
    pub fn swap_pending(
        &self,
        provider: Arc<dyn LlmProvider>,
        provider_name: impl Into<String>,
        model: impl Into<String>,
    ) -> u64 {
        self.swap_pending_with_options_and_hook(provider, provider_name, model, None, None)
    }

    /// 排队登记下一轮切换的目标 provider，并附带切换真正生效时才触发的归属回调。
    pub fn swap_pending_with_hook(
        &self,
        provider: Arc<dyn LlmProvider>,
        provider_name: impl Into<String>,
        model: impl Into<String>,
        on_applied: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        self.swap_pending_with_options_and_hook(provider, provider_name, model, None, on_applied)
    }

    /// 排队登记下一轮切换的目标 provider、新模型 `ChatOptions` 与生效回调，确保参数与模型同步切换。
    pub fn swap_pending_with_options_and_hook(
        &self,
        provider: Arc<dyn LlmProvider>,
        provider_name: impl Into<String>,
        model: impl Into<String>,
        chat_options: Option<ChatOptions>,
        on_applied: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        self.swap_pending_with_meta_and_hook(
            provider,
            provider_name,
            model,
            chat_options,
            None,
            on_applied,
        )
    }

    /// 排队登记下一轮切换的目标 provider、新模型参数与生效回调（含 `thinking_budget` 元数据）。
    pub fn swap_pending_with_meta_and_hook(
        &self,
        provider: Arc<dyn LlmProvider>,
        provider_name: impl Into<String>,
        model: impl Into<String>,
        chat_options: Option<ChatOptions>,
        thinking_budget: Option<u32>,
        on_applied: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        let requested_at_ms = now_ms();
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(PendingSwap {
            provider,
            provider_name: provider_name.into(),
            model: model.into(),
            chat_options,
            thinking_budget,
            requested_at_ms,
            on_applied,
        });
        requested_at_ms
    }

    /// Replace immediately (normal idle `/model` reassembly). Clears any queued
    /// swap so a stale pending candidate cannot overwrite the explicit choice.
    pub fn replace_now(&self, provider: Arc<dyn LlmProvider>, model: &str) {
        self.replace_now_with_options(provider, model, None);
    }

    /// 立即替换当前生效 provider 与其 `ChatOptions` 并清空排队候选。
    pub fn replace_now_with_options(
        &self,
        provider: Arc<dyn LlmProvider>,
        model: &str,
        chat_options: Option<ChatOptions>,
    ) {
        if let Some(sid) = self.session_id.get() {
            provider.bind_session_id(sid);
        }
        let prev_snap = self.pinned_snapshot();
        let new_scope = provider.provider_scope();
        let new_window = provider.context_window();
        let save_downshift = new_window > 0
            && prev_snap.context_window > new_window
            && (prev_snap.provider_scope != new_scope || prev_snap.model_name != model);
        *self
            .previous_downshift
            .write()
            .unwrap_or_else(|error| error.into_inner()) = save_downshift.then_some(prev_snap);
        *self
            .inner
            .write()
            .unwrap_or_else(|error| error.into_inner()) = provider;
        *self
            .model_name
            .write()
            .unwrap_or_else(|error| error.into_inner()) = leak_model(model);
        *self
            .chat_options
            .write()
            .unwrap_or_else(|error| error.into_inner()) = chat_options;
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    /// 清空尚未消费的热切换候选；仅清理 `pending`，不影响当前生效连接 `self.inner`。
    pub fn clear_pending(&self) {
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    fn current(&self) -> Arc<dyn LlmProvider> {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// 优先返回已排队待下一轮生效的目标 provider；用于发包前的 `provider_scope` 与预算过滤对齐。
    fn effective(&self) -> Arc<dyn LlmProvider> {
        if let Some(swap) = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            return swap.provider.clone();
        }
        self.current()
    }

    /// Apply the queued candidate (if any) and announce the exact boundary.
    fn apply_pending(&self) {
        let swap = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            pending.take()
        };
        let Some(swap) = swap else { return };
        if let Some(sid) = self.session_id.get() {
            swap.provider.bind_session_id(sid);
        }
        let prev_snap = self.pinned_snapshot();
        let new_scope = swap.provider.provider_scope();
        let new_window = swap.provider.context_window();
        let save_downshift = new_window > 0
            && prev_snap.context_window > new_window
            && (prev_snap.provider_scope != new_scope || prev_snap.model_name != swap.model);
        *self
            .previous_downshift
            .write()
            .unwrap_or_else(|error| error.into_inner()) = save_downshift.then_some(prev_snap);
        *self
            .inner
            .write()
            .unwrap_or_else(|error| error.into_inner()) = swap.provider;
        *self
            .model_name
            .write()
            .unwrap_or_else(|error| error.into_inner()) = leak_model(&swap.model);
        let reasoning_effort = swap
            .chat_options
            .as_ref()
            .and_then(|opts| opts.reasoning_effort.as_ref())
            .map(|effort| effort.as_str().to_string());
        let context_window = (new_window > 0).then_some(new_window);
        let max_tokens = swap.chat_options.as_ref().and_then(|opts| opts.max_tokens);
        let thinking_budget = swap.thinking_budget;
        *self
            .chat_options
            .write()
            .unwrap_or_else(|error| error.into_inner()) = swap.chat_options;
        if let Some(on_applied) = swap.on_applied {
            on_applied();
        }
        let applied_at = now_ms();
        let tx = self
            .event_tx
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(tx) = tx {
            let _ = tx.send(CodingRuntimeEvent::ModelSwitched {
                provider: swap.provider_name,
                model: swap.model,
                reasoning_effort,
                context_window,
                max_tokens,
                thinking_budget,
                requested_at: swap.requested_at_ms,
                applied_at,
            });
        }
    }
}

#[async_trait]
impl LlmProvider for SwappableProvider {
    fn model_name(&self) -> &str {
        let model: &'static str = *self
            .model_name
            .read()
            .unwrap_or_else(|error| error.into_inner());
        model
    }

    fn context_window(&self) -> u32 {
        self.effective().context_window()
    }

    fn excludes_reasoning_history(&self) -> bool {
        self.effective().excludes_reasoning_history()
    }

    fn requires_assistant_reasoning_field(&self) -> bool {
        self.effective().requires_assistant_reasoning_field()
    }

    fn effective_chat_options(&self) -> Option<ChatOptions> {
        if let Some(swap) = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            if let Some(options) = &swap.chat_options {
                return Some(options.clone());
            }
        }
        self.chat_options
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn provider_scope(&self) -> String {
        self.effective().provider_scope()
    }

    fn supports_vision(&self) -> bool {
        self.effective().supports_vision()
    }

    fn supports_tool_signature_bypass_retry(&self) -> bool {
        self.effective().supports_tool_signature_bypass_retry()
    }

    fn set_tool_signature_bypass_mode(&self, mode: ToolSignatureBypassMode) {
        self.effective().set_tool_signature_bypass_mode(mode);
    }

    fn tool_signature_bypass_mode(&self) -> ToolSignatureBypassMode {
        self.effective().tool_signature_bypass_mode()
    }

    fn bind_session_id(&self, session_id: &str) {
        // A rebuild re-binds on the same parts; only the first id is canonical,
        // but the current inner provider must still receive it every time.
        let _ = self.session_id.set(session_id.to_string());
        self.current().bind_session_id(session_id);
    }

    async fn chat_stream(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
        // THE boundary: a pending switch takes effect for THIS request only.
        self.apply_pending();
        let provider = self.current();
        provider.chat_stream(messages, tools, options).await
    }

    async fn chat_stream_pinned(
        &self,
        messages: &[Message],
        tools: &[ToolDef],
        options: &ChatOptions,
    ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
        // 严格只克隆当前已生效连接，绝不读取或消费 `self.pending` 切模型队列。
        let provider = self.current();
        provider.chat_stream_pinned(messages, tools, options).await
    }

    fn effective_model_name(&self) -> String {
        if let Some(swap) = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            return swap.model.clone();
        }
        self.model_name().to_string()
    }

    fn downshift_snapshot(&self, target_window: u32) -> Option<PinnedProviderSnapshot> {
        if target_window == 0 {
            return None;
        }
        // 热切换尚未应用时，直接比较当前 `current()` 与排队中的 `pending`。
        let pending_info = {
            self.pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
                .map(|swap| (swap.provider.provider_scope(), swap.model.clone()))
        };
        if let Some((next_scope, next_model)) = pending_info {
            let current_snap = self.pinned_snapshot();
            if current_snap.context_window > target_window
                && (current_snap.provider_scope != next_scope
                    || current_snap.model_name != next_model)
            {
                return Some(current_snap);
            }
            return None;
        }
        // 空闲 `/model` 重装场景：返回 `replace_now_with_options` 保存的旧跨模型快照。
        self.previous_downshift
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .filter(|snap| snap.context_window > target_window)
    }

    fn clear_downshift_snapshot(&self) {
        *self
            .previous_downshift
            .write()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    fn pinned_snapshot(&self) -> PinnedProviderSnapshot {
        // 一次性读取当前生效模型、窗口、请求选项与作用域，绝不触碰 `self.pending`。
        let current = self.current();
        let model_name = self.model_name().to_string();
        let chat_options = self
            .chat_options
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        PinnedProviderSnapshot {
            context_window: current.context_window(),
            provider_scope: current.provider_scope(),
            excludes_reasoning_history: current.excludes_reasoning_history(),
            requires_assistant_reasoning_field: current.requires_assistant_reasoning_field(),
            provider: Some(current),
            model_name,
            chat_options,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct NamedProvider {
        name: &'static str,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl LlmProvider for NamedProvider {
        fn model_name(&self) -> &str {
            self.name
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[ToolDef],
            _options: &ChatOptions,
        ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(futures::stream::empty().boxed())
        }
    }

    #[tokio::test]
    async fn pending_switch_applies_at_the_next_chat_stream_only() {
        let first_calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::new(AtomicUsize::new(0));
        let wrapper = SwappableProvider::new(
            Arc::new(NamedProvider {
                name: "model-a",
                calls: first_calls.clone(),
            }),
            "model-a",
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        wrapper.set_event_sender(tx);

        let requested_at = wrapper.swap_pending(
            Arc::new(NamedProvider {
                name: "model-b",
                calls: second_calls.clone(),
            }),
            "provider-b",
            "model-b",
        );
        assert!(requested_at > 0);
        // The OLD provider is still current until the next request boundary.
        assert_eq!(wrapper.model_name(), "model-a");
        assert_eq!(first_calls.load(Ordering::Relaxed), 0);

        let _ = wrapper
            .chat_stream(&[], &[], &ChatOptions::default())
            .await
            .expect("stream");
        assert_eq!(first_calls.load(Ordering::Relaxed), 0);
        assert_eq!(second_calls.load(Ordering::Relaxed), 1);
        assert_eq!(wrapper.model_name(), "model-b");
        assert!(matches!(
            rx.try_recv(),
            Ok(CodingRuntimeEvent::ModelSwitched {
                provider,
                model,
                requested_at: seen_requested,
                ..
            }) if provider == "provider-b" && model == "model-b" && seen_requested == requested_at
        ));

        // A second request uses the already-swapped provider without another event.
        let _ = wrapper
            .chat_stream(&[], &[], &ChatOptions::default())
            .await
            .expect("stream");
        assert_eq!(second_calls.load(Ordering::Relaxed), 2);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn pending_switch_updates_chat_options_and_hook_at_next_round() {
        use std::sync::atomic::AtomicBool;

        let first_calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::new(AtomicUsize::new(0));
        let vision = Arc::new(AtomicBool::new(false));
        let vision_on_swap = Arc::clone(&vision);

        let initial_opts = ChatOptions {
            max_tokens: Some(4096),
            reasoning_effort: Some(jeikcode_kernel::provider::ReasoningEffort::Low),
            ..Default::default()
        };
        let next_opts = ChatOptions {
            max_tokens: Some(32768),
            reasoning_effort: Some(jeikcode_kernel::provider::ReasoningEffort::High),
            ..Default::default()
        };
        let wrapper = SwappableProvider::new_with_options(
            Arc::new(NamedProvider {
                name: "model-a",
                calls: first_calls,
            }),
            "model-a",
            Some(initial_opts),
        );
        assert_eq!(
            wrapper.effective_chat_options().and_then(|o| o.max_tokens),
            Some(4096)
        );

        let _ = wrapper.swap_pending_with_options_and_hook(
            Arc::new(NamedProvider {
                name: "model-b",
                calls: second_calls.clone(),
            }),
            "provider-b",
            "model-b",
            Some(next_opts),
            Some(Box::new(move || {
                vision_on_swap.store(true, Ordering::Release);
            })),
        );

        assert_eq!(wrapper.model_name(), "model-a");
        assert!(!vision.load(Ordering::Acquire));
        assert_eq!(
            wrapper.effective_chat_options().and_then(|o| o.max_tokens),
            Some(32768)
        );

        let _ = wrapper
            .chat_stream(&[], &[], &ChatOptions::default())
            .await
            .expect("stream");
        assert_eq!(second_calls.load(Ordering::Relaxed), 1);
        assert_eq!(wrapper.model_name(), "model-b");
        assert!(vision.load(Ordering::Acquire));
        assert_eq!(
            wrapper.effective_chat_options().and_then(|o| o.max_tokens),
            Some(32768)
        );
    }

    struct WindowedProvider {
        name: &'static str,
        scope: &'static str,
        window: u32,
    }

    #[async_trait]
    impl LlmProvider for WindowedProvider {
        fn model_name(&self) -> &str {
            self.name
        }

        fn provider_scope(&self) -> String {
            self.scope.to_string()
        }

        fn context_window(&self) -> u32 {
            self.window
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _tools: &[ToolDef],
            _options: &ChatOptions,
        ) -> Result<BoxStream<'static, StreamEvent>, ProviderError> {
            Ok(futures::stream::empty().boxed())
        }
    }

    #[test]
    fn downshift_snapshot_only_activates_for_cross_model_shrink() {
        let wrapper = SwappableProvider::new(
            Arc::new(WindowedProvider {
                name: "big-model",
                scope: "scope-a",
                window: 1_000_000,
            }),
            "big-model",
        );

        // 1. 同一模型手动把窗口从 1M 改成 256K：严禁越界走旧 1M，返回 None。
        let _ = wrapper.swap_pending(
            Arc::new(WindowedProvider {
                name: "big-model",
                scope: "scope-a",
                window: 256_000,
            }),
            "provider-a",
            "big-model",
        );
        assert!(wrapper.downshift_snapshot(256_000).is_none());

        // 2. 热切到另一款 256K 模型：保留旧 1M 快照，effective_model_name 指向新模型。
        let _ = wrapper.swap_pending(
            Arc::new(WindowedProvider {
                name: "small-model",
                scope: "scope-b",
                window: 256_000,
            }),
            "provider-b",
            "small-model",
        );
        let snap = wrapper
            .downshift_snapshot(256_000)
            .expect("cross-model downshift snapshot");
        assert_eq!(snap.model_name, "big-model");
        assert_eq!(snap.context_window, 1_000_000);
        assert_eq!(wrapper.effective_model_name(), "small-model");

        // 3. 空闲重装 replace_now 跨模型降窗同样留存旧快照，clear 后清除。
        wrapper.replace_now(
            Arc::new(WindowedProvider {
                name: "tiny-model",
                scope: "scope-c",
                window: 128_000,
            }),
            "tiny-model",
        );
        let idle_snap = wrapper
            .downshift_snapshot(128_000)
            .expect("idle cross-model downshift snapshot");
        assert_eq!(idle_snap.model_name, "big-model");
        wrapper.clear_downshift_snapshot();
        assert!(wrapper.downshift_snapshot(128_000).is_none());
    }

    #[tokio::test]
    async fn clear_pending_drops_candidate_without_touching_current_provider() {
        let calls_a = Arc::new(AtomicUsize::new(0));
        let calls_b = Arc::new(AtomicUsize::new(0));
        let hook_dropped = Arc::new(AtomicUsize::new(0));
        struct DropFlag(Arc<AtomicUsize>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let flag = DropFlag(Arc::clone(&hook_dropped));
        let wrapper = SwappableProvider::new(
            Arc::new(NamedProvider {
                name: "model-a",
                calls: Arc::clone(&calls_a),
            }),
            "model-a",
        );
        let _ = wrapper.swap_pending_with_hook(
            Arc::new(NamedProvider {
                name: "model-b",
                calls: Arc::clone(&calls_b),
            }),
            "provider-b",
            "model-b",
            Some(Box::new(move || {
                let _ = &flag;
            })),
        );

        wrapper.clear_pending();
        assert_eq!(hook_dropped.load(Ordering::Relaxed), 1);
        assert_eq!(wrapper.model_name(), "model-a");
        let _ = wrapper
            .chat_stream_pinned(&[], &[], &ChatOptions::default())
            .await
            .unwrap();
        assert_eq!(calls_a.load(Ordering::Relaxed), 1);
        assert_eq!(calls_b.load(Ordering::Relaxed), 0);
    }
}
