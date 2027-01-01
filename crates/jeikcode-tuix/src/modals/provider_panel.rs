// crates/jeikcode-tuix/src/modals/provider_panel.rs
//
// `/provider` full-panel manager, in the style of `/plugin` (PluginManager).
// Three tabs — Accounts, Models, and Endpoints — with in-panel forms; the
// main input box is hidden. See docs/plans/2026-07-28-provider-panel-ui-design.md.

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use jeikcode_capabilities::provider::ModelCapabilities;
use jeikcode_config::config::provider::{
    default_reasoning_effort_for, default_reasoning_levels_for, ModelProfileConfig,
    ProviderAccountConfig,
};
use jeikcode_config::config::provider_catalog::{self, ProtocolDescriptor};
use jeikcode_config::config::provider_preset::UpstreamModel;
use jeikcode_config::config::{provider_preset, Config};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::mpsc::Sender as WakeSender;

use super::select_picker::{SearchableSelect, SelectOption};
use super::upstream_models::{self, UpstreamListSpec};

use super::{tab_chip, Modal, ModalAction};
use crate::event_loop::{
    build_status, set_default_provider_and_reload, update_config_and_reload, Buffer,
    ConfigReloadSelection, LoopCtx,
};
use crate::render::{MenuKind, MenuPayload, Renderer, UiLine};
use crate::state::UiState;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Accounts,
    Models,
}

/// 将协议标识格式化为简短显示名，便于在端点选择器与模型列表中紧凑区分。
fn protocol_short_label(id: &str) -> &'static str {
    match provider_preset::ProviderType::from_alias(id) {
        Some(provider_preset::ProviderType::OpenAi) => "Chat Completions",
        Some(provider_preset::ProviderType::Responses) => "Responses",
        Some(provider_preset::ProviderType::Anthropic) => "Anthropic",
        Some(provider_preset::ProviderType::Gemini) => "Gemini",
        None => protocol_label_for(id),
    }
}

/// 表单中的单条端点草稿，记录自动改写前的值以支持协议来回无损切换。
#[derive(Clone, Debug, PartialEq, Eq)]
struct EndpointDraft {
    /// 已有端点的持久化 ID；新建行或旧账号兼容回退行为 `None`。
    endpoint_id: Option<String>,
    protocol_idx: usize,
    base_url: String,
    full_url: bool,
    /// `(original_url, auto_rewritten_gemini_url)`：切离 Gemini 且用户未手改时还原。
    auto_gemini_origin: Option<(String, String)>,
}

impl EndpointDraft {
    fn new(protocol_id: &str, base_url: impl Into<String>, full_url: bool) -> Self {
        Self {
            endpoint_id: None,
            protocol_idx: protocol_idx(
                provider_catalog::resolve_protocol(protocol_id)
                    .map(|p| p.id)
                    .unwrap_or(protocol_id),
            ),
            base_url: base_url.into(),
            full_url,
            auto_gemini_origin: None,
        }
    }

    fn from_existing(
        endpoint_id: String,
        protocol_id: &str,
        base_url: String,
        full_url: bool,
    ) -> Self {
        Self {
            endpoint_id: Some(endpoint_id),
            protocol_idx: protocol_idx(
                provider_catalog::resolve_protocol(protocol_id)
                    .map(|p| p.id)
                    .unwrap_or(protocol_id),
            ),
            base_url,
            full_url,
            auto_gemini_origin: None,
        }
    }

    fn from_provider_defaults(provider: &provider_catalog::ProviderDescriptor) -> Vec<Self> {
        if !provider.default_endpoints.is_empty() {
            return provider
                .default_endpoints
                .iter()
                .map(|ep| Self::new(ep.protocol.config_protocol(), ep.base_url, false))
                .collect();
        }
        vec![Self::new(
            provider.default_protocol.config_protocol(),
            provider.default_base_url.unwrap_or_default(),
            false,
        )]
    }

    fn protocol(&self) -> &'static ProtocolDescriptor {
        &provider_catalog::PROTOCOLS[self.protocol_idx]
    }

    fn clear_auto_origin(&mut self) {
        self.auto_gemini_origin = None;
    }

    fn push_url_char(&mut self, c: char) {
        self.base_url.push(c);
        self.clear_auto_origin();
    }

    fn push_url_str(&mut self, s: &str) {
        self.base_url.push_str(s);
        self.clear_auto_origin();
    }

    fn pop_url_char(&mut self) {
        self.base_url.pop();
        self.clear_auto_origin();
    }

    fn toggle_full_url(&mut self) {
        self.full_url = !self.full_url;
        self.clear_auto_origin();
    }

    fn effective_url(&self) -> String {
        let trimmed = self.base_url.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if !self.full_url && self.protocol().provider_type == provider_preset::ProviderType::Gemini
        {
            provider_preset::normalize_gemini_base_url(trimmed)
        } else {
            trimmed.to_string()
        }
    }

    fn cycle_protocol(
        &mut self,
        forward: bool,
        provider: Option<&provider_catalog::ProviderDescriptor>,
        saved_protocol_urls: Option<&HashMap<String, String>>,
    ) {
        let old_protocol = self.protocol();
        let next_idx = protocol_idx(cycle_protocol_id(old_protocol.id, forward));
        let next_protocol = &provider_catalog::PROTOCOLS[next_idx];
        let trimmed = self.base_url.trim().to_string();
        self.protocol_idx = next_idx;

        // 勾选自定义完整 URL 时，切换协议绝不自动改写或整条替换地址。
        if self.full_url {
            self.clear_auto_origin();
            return;
        }

        // 1. 账号已保存该协议端点时，整条 URL 切换到已配置地址。
        if let Some(saved_url) = saved_protocol_urls
            .and_then(|map| map.get(next_protocol.id))
            .map(String::as_str)
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            self.base_url = saved_url.to_string();
            self.clear_auto_origin();
            return;
        }

        // 2. 提供商目录预设声明了该协议端点时，整条 URL 切换到预设地址。
        if let Some(target_url) = provider
            .and_then(|desc| {
                desc.default_endpoints
                    .iter()
                    .find(|ep| ep.protocol == next_protocol.provider_type)
                    .map(|ep| ep.base_url.trim())
            })
            .filter(|url| !url.is_empty())
        {
            self.base_url = target_url.to_string();
            self.clear_auto_origin();
            return;
        }

        // 3. 未保存过该协议且无预设端点时，保留局部修补（如 Gemini `/v1` → `/v1beta`）与无损还原。
        if next_protocol.provider_type == provider_preset::ProviderType::Gemini {
            if !trimmed.is_empty() {
                let rewritten = provider_preset::normalize_gemini_base_url(&trimmed);
                if rewritten != trimmed {
                    self.auto_gemini_origin = Some((trimmed, rewritten.clone()));
                    self.base_url = rewritten;
                } else {
                    self.clear_auto_origin();
                }
            } else {
                self.clear_auto_origin();
            }
        } else if let Some((orig, rewritten)) = self.auto_gemini_origin.take() {
            if trimmed == rewritten {
                self.base_url = orig;
            }
        }
    }
}

/// 账号下可供模型绑定的真实端点选项。
#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelEndpointChoice {
    /// 持久化端点 ID；未落盘的协议推导选项使用 `__proto__:<protocol>`。
    id: String,
    protocol: String,
    base_url: String,
    /// 为 true 时表示该选项由目录预设或协议列表动态补齐，仅在保存且偏离账号默认值时物化。
    virtual_choice: bool,
}

impl ModelEndpointChoice {
    fn display_label(&self) -> String {
        let proto = protocol_short_label(&self.protocol);
        if self.base_url.trim().is_empty() {
            proto.to_string()
        } else {
            format!("{} · {proto}", self.base_url.trim())
        }
    }
}

/// 并发拉取多端点上游模型后按模型 ID 合并的候选条目。
#[derive(Clone, Debug)]
struct MergedUpstreamModel {
    model: UpstreamModel,
    /// `(endpoint_id, protocol, base_url, recommended)`。
    routes: Vec<(String, String, String, bool)>,
}

/// Which provider add/edit form field has focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FormField {
    Name,
    Provider,
    ApiKey,
    EndpointUrl(usize),
    EndpointFullUrl(usize),
    EndpointProtocol(usize),
    Save,
}

/// 纵向（`Up`/`Down`/`Tab`/`Shift+Tab`）导航的大配置项列表：每个端点只占一行。
fn major_endpoint_fields(count: usize) -> Vec<FormField> {
    (0..count).map(FormField::EndpointUrl).collect()
}

/// 横向（`Left`/`Right`）在同一端点行内切换子项：`Base URL` ↔ `自定义` ↔ `协议`。
fn move_endpoint_column(focus: FormField, forward: bool) -> Option<FormField> {
    match focus {
        FormField::EndpointUrl(idx) => Some(if forward {
            FormField::EndpointFullUrl(idx)
        } else {
            FormField::EndpointProtocol(idx)
        }),
        FormField::EndpointFullUrl(idx) => Some(if forward {
            FormField::EndpointProtocol(idx)
        } else {
            FormField::EndpointUrl(idx)
        }),
        FormField::EndpointProtocol(idx) => Some(if forward {
            FormField::EndpointUrl(idx)
        } else {
            FormField::EndpointFullUrl(idx)
        }),
        _ => None,
    }
}

fn normalize_major_focus(focus: FormField) -> FormField {
    match focused_endpoint_index(focus) {
        Some(idx) => FormField::EndpointUrl(idx),
        None => focus,
    }
}

fn append_endpoint_draft(endpoints: &mut Vec<EndpointDraft>) -> usize {
    let protocol_id = endpoints
        .last()
        .map(|ep| ep.protocol().id)
        .unwrap_or("chat-completions");
    endpoints.push(EndpointDraft::new(protocol_id, "", false));
    endpoints.len() - 1
}

fn remove_endpoint_draft(endpoints: &mut Vec<EndpointDraft>, idx: usize) -> Option<usize> {
    if endpoints.len() <= 1 || idx >= endpoints.len() {
        return None;
    }
    endpoints.remove(idx);
    Some(idx.min(endpoints.len() - 1))
}

fn focused_endpoint_index(focus: FormField) -> Option<usize> {
    match focus {
        FormField::EndpointUrl(idx)
        | FormField::EndpointFullUrl(idx)
        | FormField::EndpointProtocol(idx) => Some(idx),
        _ => None,
    }
}

/// Add a provider (name + preset + credential + multi-endpoint list). Models are
/// added separately on the 模型 tab, so this form has no model field.
#[derive(Clone)]
struct AddForm {
    name: String,
    /// 为 true 时表示当前名称由预设自动填入（或为空），切换提供商时可自动更新；
    /// 用户手动输入自定义名称后置为 false，切换提供商不再覆盖。
    name_auto_filled: bool,
    providers: Vec<provider_catalog::ProviderDescriptor>,
    provider_idx: usize,
    endpoints: Vec<EndpointDraft>,
    api_key: String,
    focus: FormField,
}

/// Protocol choices come from the shared catalog, not from vendor presets.
fn protocol_idx(id: &str) -> usize {
    provider_catalog::PROTOCOLS
        .iter()
        .position(|protocol| protocol.id == id)
        .unwrap_or(0)
}

fn cycle_protocol_id(current: &str, forward: bool) -> &'static str {
    let protocols = provider_catalog::PROTOCOLS;
    let i = protocol_idx(current);
    let next = if forward {
        (i + 1) % protocols.len()
    } else {
        (i + protocols.len() - 1) % protocols.len()
    };
    protocols[next].id
}

fn protocol_label_for(id: &str) -> &'static str {
    provider_catalog::protocol(id)
        .map(|protocol| protocol.display_name)
        .unwrap_or("OpenAI Chat Completions")
}

impl AddForm {
    /// A fully-custom provider, protocol defaulting to OpenAI-compatible.
    fn new() -> Self {
        let providers = provider_catalog::all_providers();
        let provider_idx = providers
            .iter()
            .position(|provider| provider.id == "custom")
            .unwrap_or(0);
        let endpoints = EndpointDraft::from_provider_defaults(&providers[provider_idx]);
        Self {
            name: String::new(),
            name_auto_filled: true,
            providers,
            provider_idx,
            endpoints,
            api_key: String::new(),
            focus: FormField::Provider,
        }
    }

    fn provider(&self) -> provider_catalog::ProviderDescriptor {
        self.providers[self.provider_idx]
    }

    #[cfg(test)]
    fn cycle_provider(&mut self, forward: bool, config: &Config) {
        if self.providers.is_empty() {
            return;
        }
        let next_idx = if forward {
            (self.provider_idx + 1) % self.providers.len()
        } else {
            (self.provider_idx + self.providers.len() - 1) % self.providers.len()
        };
        let next_id = self.providers[next_idx].id;
        self.select_provider_by_id(next_id, config);
    }

    fn select_provider_by_id(&mut self, id: &str, config: &Config) -> bool {
        let Some(idx) = self.providers.iter().position(|provider| provider.id == id) else {
            return false;
        };
        let changed = idx != self.provider_idx;
        let next_provider = self.providers[idx];
        self.provider_idx = idx;
        // 仅当用户尚未手动输入自定义名称时自动预填提供商名称；重名自动追加 `-n`。
        if self.name.trim().is_empty() || self.name_auto_filled {
            if next_provider.id == "custom" {
                self.name.clear();
                self.name_auto_filled = true;
            } else {
                let base = sanitize_account_name(next_provider.id);
                self.name = if base.is_empty() {
                    String::new()
                } else {
                    config.unique_account_id(&base, None)
                };
                self.name_auto_filled = true;
            }
        }
        if !next_provider.default_endpoints.is_empty() {
            self.endpoints = EndpointDraft::from_provider_defaults(&next_provider);
        } else if next_provider.default_base_url.is_some()
            || self.endpoints.is_empty()
            || self
                .endpoints
                .iter()
                .all(|ep| ep.base_url.trim().is_empty())
        {
            self.endpoints = EndpointDraft::from_provider_defaults(&next_provider);
        }
        if !self.fields().contains(&self.focus) {
            self.focus = FormField::Provider;
        }
        changed
    }

    fn fields(&self) -> Vec<FormField> {
        let mut fields = vec![FormField::Provider, FormField::Name];
        fields.extend(major_endpoint_fields(self.endpoints.len()));
        fields.push(FormField::ApiKey);
        fields.push(FormField::Save);
        fields
    }

    /// 将所有非空端点草稿按顺序转换为 `ProviderSetupEndpoint`。
    fn setup_endpoints(
        &self,
        account_id: &str,
    ) -> Vec<jeikcode_coding::provider_setup::ProviderSetupEndpoint> {
        let mut endpoints = Vec::new();
        for (index, draft) in self.endpoints.iter().enumerate() {
            let base_url = draft.effective_url();
            if base_url.is_empty() {
                continue;
            }
            let protocol = draft.protocol().id.to_string();
            let id = if index == 0 {
                format!("{account_id}-default")
            } else {
                format!("{account_id}-endpoint-{}", index + 1)
            };
            endpoints.push(jeikcode_coding::provider_setup::ProviderSetupEndpoint {
                id,
                account: account_id.to_string(),
                protocol,
                base_url,
                display_name: None,
                full_url: draft.full_url,
            });
        }
        endpoints
    }

    fn advance_focus(&mut self, forward: bool) {
        let fields = self.fields();
        let current = normalize_major_focus(self.focus);
        let cur = fields.iter().position(|f| *f == current).unwrap_or(0);
        let next = if forward {
            (cur + 1) % fields.len()
        } else {
            (cur + fields.len() - 1) % fields.len()
        };
        self.focus = fields[next];
    }

    fn cycle_endpoint_protocol(&mut self, idx: usize, forward: bool) {
        let provider = self.provider();
        if let Some(ep) = self.endpoints.get_mut(idx) {
            ep.cycle_protocol(forward, Some(&provider), None);
        }
    }
}

/// Sanitize a user-typed account name into a TOML-key-safe id: keep
/// alphanumerics / `-` / `_` / `.`, collapse everything else to `-`, trim stray
/// dashes. Empty result ⇒ caller falls back to the preset id.
fn sanitize_account_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Edit an existing provider's credential and multi-endpoint list. `api_key`
/// blank keeps the current secret; existing endpoints preserve their ids.
#[derive(Clone)]
struct EditForm {
    id: String,
    name: String,
    is_legacy: bool,
    provider_id: String,
    /// An unconfigured preset row has no persisted account yet.
    materialize_provider: Option<String>,
    vendor_locked: bool,
    protocol_locked: bool,
    api_key: String,
    endpoints: Vec<EndpointDraft>,
    original_endpoint_ids: Vec<String>,
    /// 账号已保存的各协议对应完整 URL，切换协议时优先整条切换而非局部修补尾部。
    saved_protocol_urls: HashMap<String, String>,
    focus: FormField,
}

impl EditForm {
    fn provider_descriptor(&self) -> Option<provider_catalog::ProviderDescriptor> {
        provider_catalog::provider(&self.provider_id)
    }

    fn fields(&self) -> Vec<FormField> {
        let mut v = vec![FormField::Name];
        v.extend(major_endpoint_fields(self.endpoints.len()));
        if !self.vendor_locked {
            v.push(FormField::ApiKey);
        }
        v.push(FormField::Save);
        v
    }

    fn advance_focus(&mut self, forward: bool) {
        let fields = self.fields();
        let current = normalize_major_focus(self.focus);
        let cur = fields.iter().position(|f| *f == current).unwrap_or(0);
        let next = if forward {
            (cur + 1) % fields.len()
        } else {
            (cur + fields.len() - 1) % fields.len()
        };
        self.focus = fields[next];
    }

    fn cycle_endpoint_protocol(&mut self, idx: usize, forward: bool) {
        if self.vendor_locked || self.protocol_locked {
            return;
        }
        let provider = self.provider_descriptor();
        if let Some(ep) = self.endpoints.get_mut(idx) {
            ep.cycle_protocol(forward, provider.as_ref(), Some(&self.saved_protocol_urls));
        }
    }
}

/// Which model-form field has focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ModelField {
    Account,
    Endpoint,
    ApiKey,
    Model,
    Window,
    MaxTokens,
    /// Interactive: does this model accept image input?
    SupportsVision,
    /// Interactive: is this a reasoning model?
    ReasoningModel,
    /// Interactive: echo reasoning history? (shown when `reasoning_model` is on).
    ReasoningHistory,
    /// Interactive: thinking effort level (shown when `reasoning_model` is on).
    ReasoningEffort,
    MakeDefault,
}

/// Pick the real effort level to preselect when the config leaves
/// `reasoning_effort` unset (shown next to an "auto-recommended" note).
fn recommended_reasoning_effort(model: &str, levels: Option<&[String]>) -> String {
    let lower = model.trim().to_ascii_lowercase();
    for level in ["max", "xhigh", "high", "medium", "low", "minimal", "off"] {
        if lower.ends_with(&format!("-{level}"))
            || lower.ends_with(&format!(":{level}"))
            || lower.ends_with(&format!("({level})"))
        {
            return level.to_string();
        }
    }
    if let Some(effort) = default_reasoning_effort_for(model) {
        return effort;
    }
    let candidates: Vec<String> = levels
        .filter(|levels| !levels.is_empty())
        .map(|levels| levels.to_vec())
        .unwrap_or_else(|| default_reasoning_levels_for(model));
    for preferred in ["high", "medium", "low", "minimal", "xhigh", "max", "off"] {
        if candidates
            .iter()
            .any(|level| level.eq_ignore_ascii_case(preferred))
        {
            return preferred.to_string();
        }
    }
    "high".to_string()
}

/// Reasoning models default to include reasoning history. The user can
/// still override this in the model form.
fn recommended_reasoning_history(reasoning_model: bool) -> bool {
    reasoning_model
}

/// True iff adding a model to `account_id` should prompt for the provider's
/// api_key: an account that has no explicit api_key yet. Filled once, stored
/// on the account.
fn account_needs_key(config: &Config, account_id: &str) -> bool {
    match config.provider_accounts.get(account_id) {
        Some(a) => a.api_key.as_deref().unwrap_or("").trim().is_empty(),
        // Not yet configured (a preset-vendor quick-add) — needs a key iff the
        // preset is keyed (account_id == preset id).
        None => !matches!(
            provider_preset::preset_or_compatible(account_id).auth_kind,
            provider_preset::AuthKind::None
        ),
    }
}

fn capability_number_label(raw: &str, recommended: Option<u32>, editing: bool) -> String {
    let clean = raw.trim();
    if clean.is_empty() {
        return recommended
            .map(|value| value.to_string())
            .unwrap_or_else(|| {
                crate::i18n::t(crate::i18n::Msg::ProviderPanelModelPlaceholder).into_owned()
            });
    }
    let Some(recommended) = recommended else {
        return clean.to_string();
    };
    if editing && clean != recommended.to_string() {
        format!(
            "{clean}  {} {recommended}",
            crate::i18n::t(crate::i18n::Msg::ProviderPanelRecommended)
        )
    } else {
        clean.to_string()
    }
}

fn checkbox_glyph(checked: bool) -> &'static str {
    if checked {
        "[✓]"
    } else {
        "[ ]"
    }
}

fn capability_bool_label(current: bool, recommended: Option<bool>, editing: bool) -> String {
    let current_label = checkbox_glyph(current);
    let Some(recommended) = recommended else {
        return current_label.to_string();
    };
    if editing && current != recommended {
        let recommended_label = checkbox_glyph(recommended);
        format!(
            "{current_label}  {} {recommended_label}",
            crate::i18n::t(crate::i18n::Msg::ProviderPanelRecommended)
        )
    } else {
        current_label.to_string()
    }
}

/// Add a model to an EXISTING provider (the 模型 tab's `a`). Optionally editing an
/// existing model in place (`edit_id` set → provider is fixed, id preserved).
#[derive(Clone)]
struct ModelForm {
    account_ids: Vec<String>,
    /// Parallel to `account_ids`: whether that provider still needs an api_key.
    needs_key: Vec<bool>,
    account_idx: usize,
    /// 该提供商下真实可用的端点列表（无显式端点时为单条账号级兼容回退）。
    endpoints: Vec<ModelEndpointChoice>,
    endpoint_idx: usize,
    /// Manual endpoint selection takes precedence over recommendations for the current model.
    endpoint_touched: bool,
    /// 上一次自动匹配过推荐端点的模型 ID；模型名变更时重新允许自动切换推荐端点。
    last_routed_model: String,
    api_key: String,
    model: String,
    window: String,
    max_tokens: String,
    window_touched: bool,
    max_tokens_touched: bool,
    vision_touched: bool,
    reasoning_touched: bool,
    reasoning_history_touched: bool,
    reasoning_effort_touched: bool,
    /// Whether the model accepts image inputs (written as TOML `image_input`).
    supports_vision: bool,
    /// Reserved modality metadata. Hidden in the TUI form until runtime
    /// adaptation lands, but preserved across edits so existing configs stay intact.
    supports_video: Option<bool>,
    supports_audio: Option<bool>,
    supports_rich_media: Option<bool>,
    /// Whether the model is a reasoning model (written as TOML `reasoning_model`).
    reasoning_model: bool,
    /// Whether to echo reasoning in history (`reasoning_history = include|exclude`).
    reasoning_history: bool,
    /// Chosen reasoning effort ("" / untouched = auto-recommended).
    reasoning_effort: String,
    /// Existing configured `reasoning_levels` (edit mode); takes precedence over
    /// capability recommendations and the full standard fallback.
    reasoning_levels: Option<Vec<String>>,
    make_default: bool,
    focus: ModelField,
    /// When set, this is an edit of an existing model id (provider locked).
    edit_id: Option<String>,
    /// Candidate models fetched across all endpoints of the provider.
    candidates: Vec<String>,
    candidate_models: Vec<UpstreamModel>,
    /// 合并后的每个模型对应的候选端点路由 `(endpoint_id, protocol, base_url, recommended)`。
    candidate_routes: HashMap<String, Vec<(String, String, String, bool)>>,
    candidate_idx: usize,
    fetch_status: Option<String>,
    last_spec: Option<UpstreamListSpec>,
    capabilities: Option<ModelCapabilities>,
    capability_memo: HashMap<String, ModelCapabilities>,
    /// In-flight multi-endpoint `GET /models` result. Shared so `Clone` is cheap.
    fetch_rx: Arc<Mutex<Option<mpsc::Receiver<Result<Vec<MergedUpstreamModel>, String>>>>>,
}

impl ModelForm {
    fn new_add(config: &Config, preferred: Option<&str>) -> Option<Self> {
        Self::new_add_with_endpoint(config, preferred, None)
    }

    fn new_add_with_endpoint(
        config: &Config,
        preferred: Option<&str>,
        preferred_endpoint: Option<&str>,
    ) -> Option<Self> {
        let account_ids = ProviderPanel::account_ids(config);
        if account_ids.is_empty() {
            return None;
        }
        // 优先预选当前会话模型所属提供商及端点；否则退回列表首位及其默认端点。
        let account_idx = preferred
            .and_then(|p| account_ids.iter().position(|a| a == p))
            .unwrap_or(0);
        let needs_key = account_ids
            .iter()
            .map(|id| account_needs_key(config, id))
            .collect();
        let initial_endpoints = endpoint_choices(config, &account_ids[account_idx]);
        let initial_endpoint_idx = preferred_endpoint
            .and_then(|ep_id| {
                initial_endpoints
                    .iter()
                    .position(|choice| choice.id == ep_id)
            })
            .unwrap_or_else(|| {
                default_endpoint_index(config, &account_ids[account_idx], &initial_endpoints)
            });
        let mut form = Self {
            account_ids,
            needs_key,
            account_idx,
            endpoints: initial_endpoints,
            endpoint_idx: initial_endpoint_idx,
            endpoint_touched: false,
            last_routed_model: String::new(),
            api_key: String::new(),
            model: String::new(),
            window: String::new(),
            max_tokens: String::new(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: false,
            reasoning_effort_touched: false,
            // Opt-in: default off so pure-text models never send base64 by
            // accident. User Space-toggles on for multimodal gateways.
            supports_vision: false,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: false,
            reasoning_history: false,
            reasoning_effort: String::new(),
            reasoning_levels: None,
            make_default: true,
            focus: ModelField::Account,
            edit_id: None,
            candidates: Vec::new(),
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            candidate_idx: 0,
            fetch_status: None,
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        form.focus_for_add();
        Some(form)
    }

    fn new_edit(config: &Config, id: &str) -> Option<Self> {
        let m = config.logical_models().get(id).cloned()?;
        // Resolved accept value so the form shows the effective default when
        // the profile left `supports_vision` unset.
        let supports_vision = config
            .resolve_model(Some(id))
            .map(|r| r.accepts_images())
            .unwrap_or_else(|_| m.supports_vision.unwrap_or(false));
        let reasoning_model = config
            .resolve_model(Some(id))
            .map(|r| r.is_reasoning_model())
            .unwrap_or_else(|_| m.reasoning_model.unwrap_or(false));
        let endpoints = endpoint_choices(config, &m.account);
        let endpoint_idx = m
            .endpoint
            .as_deref()
            .and_then(|endpoint| endpoints.iter().position(|choice| choice.id == endpoint))
            .unwrap_or_else(|| default_endpoint_index(config, &m.account, &endpoints));
        Some(Self {
            account_ids: vec![m.account.clone()],
            needs_key: vec![false],
            account_idx: 0,
            endpoints,
            endpoint_idx,
            // 编辑已有模型时保留原绑定端点，直到用户切换到别的模型或手动切换端点。
            endpoint_touched: true,
            last_routed_model: m.model.clone(),
            api_key: String::new(),
            model: m.model.clone(),
            window: m
                .context_window
                .map(|value| value.to_string())
                .unwrap_or_default(),
            max_tokens: m
                .max_tokens
                .map(|value| value.to_string())
                .unwrap_or_default(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: m.reasoning_history.is_some(),
            reasoning_effort_touched: m.reasoning_effort.is_some(),
            supports_vision,
            supports_video: m.supports_video,
            supports_audio: m.supports_audio,
            supports_rich_media: m.supports_rich_media,
            reasoning_model,
            reasoning_history: m.reasoning_history.as_deref() == Some("include"),
            reasoning_effort: m.reasoning_effort.clone().unwrap_or_default(),
            reasoning_levels: m.reasoning_levels.clone(),
            make_default: config.effective_model_selection().as_deref() == Some(id),
            focus: ModelField::Model,
            edit_id: Some(id.to_string()),
            candidates: Vec::new(),
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            candidate_idx: 0,
            fetch_status: None,
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        })
    }

    fn filtered_candidates(&self) -> Vec<&str> {
        let query = self.model.trim().to_lowercase();
        if query.is_empty() {
            self.candidates.iter().map(|s| s.as_str()).collect()
        } else {
            self.candidates
                .iter()
                .filter(|s| s.to_lowercase().contains(&query))
                .map(|s| s.as_str())
                .collect()
        }
    }

    /// Slice of the filtered catalog to draw, plus the absolute start index and
    /// the unclipped match count. Keeps a 10-row window centered on the highlight.
    fn visible_candidates(&self) -> (usize, Vec<&str>, usize) {
        const WINDOW: usize = 10;
        let all = self.filtered_candidates();
        let total = all.len();
        if total == 0 {
            return (0, Vec::new(), 0);
        }
        let idx = self.candidate_idx.min(total - 1);
        let start = if total <= WINDOW {
            0
        } else {
            idx.saturating_sub(WINDOW / 2).min(total - WINDOW)
        };
        let end = (start + WINDOW).min(total);
        (start, all[start..end].to_vec(), total)
    }

    /// Land on the model id field unless this account still needs a key.
    fn focus_for_add(&mut self) {
        if self.edit_id.is_some() {
            self.focus = ModelField::Model;
            return;
        }
        if self.account_needs_key() && self.api_key.trim().is_empty() {
            self.focus = ModelField::ApiKey;
        } else {
            self.focus = ModelField::Model;
        }
    }

    fn clamp_candidate_idx(&mut self) {
        let n = self.filtered_candidates().len();
        if n == 0 {
            self.candidate_idx = 0;
        } else if self.candidate_idx >= n {
            self.candidate_idx = n - 1;
        }
    }

    fn accept_highlighted_candidate(&mut self) -> bool {
        let candidates = self.filtered_candidates();
        if candidates.is_empty() {
            return false;
        }
        let chosen = candidates[self.candidate_idx.min(candidates.len() - 1)];
        let changed = self.model.trim() != chosen;
        if changed {
            self.model = chosen.to_string();
        }
        // Always resolve recommendations — even when the typed id equals the
        // highlighted row — so Enter/Tab on the model field prefills the
        // WebUI-parity capability fields.
        self.query_capabilities_for_current_model(false);
        changed
    }

    fn recommended_reasoning_effort(&self) -> String {
        recommended_reasoning_effort(
            &self.model,
            self.capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.reasoning_levels.as_deref()),
        )
    }

    fn effective_reasoning_effort(&self) -> String {
        let value = self.reasoning_effort.trim();
        if value.is_empty() || !self.reasoning_effort_touched {
            self.recommended_reasoning_effort()
        } else {
            value.to_string()
        }
    }

    /// Levels shown/cycled for the current model: configured list first, then
    /// the model capability recommendation, and only then the full fallback.
    fn available_reasoning_levels(&self) -> Vec<String> {
        if let Some(configured) = self
            .reasoning_levels
            .as_ref()
            .filter(|levels| !levels.is_empty())
        {
            return configured.clone();
        }
        if let Some(recommended) = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.reasoning_levels.as_ref())
            .filter(|levels| !levels.is_empty())
        {
            return recommended.clone();
        }
        default_reasoning_levels_for(&self.model)
    }

    fn cycle_reasoning_effort(&mut self, forward: bool) {
        let levels = self.available_reasoning_levels();
        if levels.is_empty() {
            return;
        }
        let effective = self.effective_reasoning_effort();
        let idx = levels
            .iter()
            .position(|level| level.eq_ignore_ascii_case(&effective))
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % levels.len()
        } else {
            (idx + levels.len() - 1) % levels.len()
        };
        self.reasoning_effort = levels[next].clone();
        self.reasoning_effort_touched = true;
    }

    fn capability_key(&self) -> String {
        let (provider_id, protocol, base_url) = self
            .last_spec
            .as_ref()
            .map(|spec| {
                (
                    spec.provider_id.as_str(),
                    spec.protocol.as_str(),
                    spec.base_url.as_str(),
                )
            })
            .unwrap_or(("", "", ""));
        format!(
            "{}\n{provider_id}\n{protocol}\n{base_url}\n{}",
            self.account_id(),
            self.model.trim()
        )
    }

    fn query_capabilities_for_current_model(&mut self, force: bool) {
        let model = self.model.trim();
        if model.is_empty() {
            self.capabilities = None;
            return;
        }
        let key = self.capability_key();
        if !force {
            if let Some(cached) = self.capability_memo.get(&key) {
                self.capabilities = Some(cached.clone());
                if self.edit_id.is_none() {
                    self.apply_capability_recommendations();
                }
                return;
            }
        }
        let vendor = self
            .candidate_models
            .iter()
            .find(|candidate| candidate.id == model);
        let (provider_id, base_url) = self
            .last_spec
            .as_ref()
            .map(|spec| (spec.provider_id.as_str(), spec.base_url.as_str()))
            .unwrap_or(("", ""));
        let capabilities = jeikcode_capabilities::provider::resolve_model_capabilities_for_provider(
            provider_id,
            base_url,
            model,
            vendor,
        );
        self.capability_memo.insert(key, capabilities.clone());
        self.capabilities = Some(capabilities);
        if self.edit_id.is_none() {
            self.apply_capability_recommendations();
        }
    }

    fn select_recommended_endpoint(&mut self, config: &Config) {
        let model = self.model.trim();
        if model.is_empty() || self.endpoints.is_empty() {
            return;
        }
        // 选中了不同模型时重新匹配其推荐端点；同模型内尊重用户手动左右切换的结果。
        if model != self.last_routed_model {
            self.endpoint_touched = false;
            self.last_routed_model = model.to_string();
        }
        if self.endpoint_touched {
            return;
        }

        // 1. 优先使用并发拉取合并结果中标记了 `recommended = true` 的端点。
        if let Some(routes) = self.candidate_routes.get(model) {
            if let Some((rec_id, rec_proto, rec_url, _)) =
                routes.iter().find(|(_, _, _, recommended)| *recommended)
            {
                let rec_url_trimmed = rec_url.trim_end_matches('/');
                if let Some(idx) = self.endpoints.iter().position(|ep| {
                    (!rec_id.is_empty() && ep.id == *rec_id)
                        || (ep.protocol == *rec_proto
                            && ep.base_url.trim_end_matches('/') == rec_url_trimmed)
                }) {
                    self.endpoint_idx = idx;
                    self.last_spec = upstream_spec_for_account(
                        config,
                        self.account_id(),
                        self.selected_endpoint(),
                        &self.api_key,
                    );
                    return;
                }
            }
        }

        // 2. 回退到能力目录中的 `recommended_model_route`（精确匹配协议+URL，否则匹配唯一同协议端点）。
        let provider_id = self
            .last_spec
            .as_ref()
            .map(|spec| spec.provider_id.clone())
            .or_else(|| {
                config
                    .logical_accounts()
                    .get(self.account_id())
                    .map(|account| account.provider.clone())
            })
            .unwrap_or_else(|| "custom".to_string());
        let matched_idx = self
            .endpoints
            .iter()
            .enumerate()
            .find_map(|(idx, ep)| {
                let route = jeikcode_capabilities::provider::recommended_model_route(
                    &provider_id,
                    &ep.base_url,
                    model,
                )?;
                let exact = ep.protocol == route.protocol
                    && ep.base_url.trim_end_matches('/') == route.base_url.trim_end_matches('/');
                exact.then_some(idx)
            })
            .or_else(|| {
                let fallback_base = self
                    .endpoints
                    .get(self.endpoint_idx)
                    .map(|ep| ep.base_url.as_str())
                    .unwrap_or("");
                let route = jeikcode_capabilities::provider::recommended_model_route(
                    &provider_id,
                    fallback_base,
                    model,
                )?;
                let mut matching = self
                    .endpoints
                    .iter()
                    .enumerate()
                    .filter(|(_, ep)| ep.protocol == route.protocol)
                    .map(|(idx, _)| idx);
                let first = matching.next()?;
                matching.next().is_none().then_some(first)
            });

        if let Some(idx) = matched_idx {
            self.endpoint_idx = idx;
            self.last_spec = upstream_spec_for_account(
                config,
                self.account_id(),
                self.selected_endpoint(),
                &self.api_key,
            );
        }
    }

    fn apply_capability_recommendations(&mut self) {
        let Some(capabilities) = self.capabilities.clone() else {
            return;
        };
        if !self.window_touched {
            if let Some(context) = capabilities.context_window {
                self.window = context.to_string();
            }
        }
        if !self.max_tokens_touched {
            if let Some(max_tokens) = capabilities.max_output_tokens {
                self.max_tokens = max_tokens.to_string();
            }
        }
        if !self.vision_touched {
            if let Some(vision) = capabilities.supports_vision {
                self.supports_vision = vision;
            }
        }
        if self.supports_video.is_none() {
            self.supports_video = capabilities.supports_video;
        }
        if self.supports_audio.is_none() {
            self.supports_audio = capabilities.supports_audio;
        }
        if self.supports_rich_media.is_none() {
            self.supports_rich_media = capabilities.supports_rich_media;
        }
        if !self.reasoning_touched {
            if let Some(reasoning) = capabilities.reasoning_model {
                self.reasoning_model = reasoning;
            }
        }
        if !self.reasoning_effort_touched && !self.model.trim().is_empty() {
            self.reasoning_effort = self.recommended_reasoning_effort();
        }
        if !self.fields().contains(&self.focus) {
            self.focus = ModelField::ReasoningModel;
        }
    }

    fn apply_fetch_result(&mut self) -> bool {
        let received = {
            let mut guard = match self.fetch_rx.lock() {
                Ok(g) => g,
                Err(_) => return false,
            };
            let Some(rx) = guard.as_mut() else {
                return false;
            };
            match rx.try_recv() {
                Ok(v) => {
                    *guard = None;
                    Some(v)
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    *guard = None;
                    Some(Err("disconnected".into()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            }
        };
        let Some(result) = received else {
            return false;
        };
        match result {
            Ok(models) if !models.is_empty() => {
                self.fetch_status = Some(
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamLoaded {
                        n: models.len(),
                    })
                    .into_owned(),
                );
                self.candidates = models.iter().map(|entry| entry.model.id.clone()).collect();
                self.candidate_routes = models
                    .iter()
                    .map(|entry| (entry.model.id.clone(), entry.routes.clone()))
                    .collect();
                self.candidate_models = models.into_iter().map(|entry| entry.model).collect();
                self.candidate_idx = 0;
                self.capability_memo.clear();
                self.capabilities = None;
                self.query_capabilities_for_current_model(true);
            }
            Ok(_) => {
                self.candidates.clear();
                self.candidate_models.clear();
                self.candidate_routes.clear();
                self.capability_memo.clear();
                self.capabilities = None;
                self.fetch_status =
                    Some(crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamEmpty).into_owned());
            }
            Err(e) => {
                self.candidates.clear();
                self.candidate_models.clear();
                self.candidate_routes.clear();
                self.capability_memo.clear();
                self.capabilities = None;
                self.fetch_status = Some(
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamFailed { error: &e })
                        .into_owned(),
                );
            }
        }
        true
    }

    fn start_fetch(&mut self, config: &Config, wake_tx: WakeSender<()>) {
        let mut specs: Vec<(String, UpstreamListSpec)> = self
            .endpoints
            .iter()
            .filter(|choice| !choice.virtual_choice)
            .filter_map(|choice| {
                let endpoint_id = (!choice.id.is_empty()).then_some(choice.id.as_str());
                let spec = upstream_spec_for_account(
                    config,
                    self.account_id(),
                    endpoint_id,
                    &self.api_key,
                )?;
                Some((choice.id.clone(), spec))
            })
            .collect();
        if specs.is_empty() {
            if let Some(spec) = upstream_spec_for_account(
                config,
                self.account_id(),
                self.selected_endpoint(),
                &self.api_key,
            ) {
                specs.push((
                    self.selected_endpoint().unwrap_or_default().to_string(),
                    spec,
                ));
            }
        }
        let Some((_, primary_spec)) = specs.first().cloned() else {
            self.candidates.clear();
            self.candidate_models.clear();
            self.candidate_routes.clear();
            self.capability_memo.clear();
            self.capabilities = None;
            self.last_spec = None;
            self.fetch_status =
                Some(crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamNoUrl).into_owned());
            if let Ok(mut g) = self.fetch_rx.lock() {
                *g = None;
            }
            return;
        };
        let active_spec = upstream_spec_for_account(
            config,
            self.account_id(),
            self.selected_endpoint(),
            &self.api_key,
        )
        .unwrap_or(primary_spec);
        self.fetch_status =
            Some(crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamLoading).into_owned());
        self.candidates.clear();
        self.candidate_models.clear();
        self.candidate_routes.clear();
        self.capability_memo.clear();
        self.capabilities = None;
        self.last_spec = Some(active_spec);
        self.candidate_idx = 0;
        let (tx, rx) = mpsc::channel();
        if let Ok(mut g) = self.fetch_rx.lock() {
            *g = Some(rx);
        }
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let mut tasks = Vec::with_capacity(specs.len());
                    for (endpoint_id, spec) in specs {
                        tasks.push(tokio::spawn(async move {
                            let protocol = spec.protocol.clone();
                            let base_url = spec.base_url.clone();
                            let res = upstream_models::fetch_upstream_models(spec).await;
                            (endpoint_id, protocol, base_url, res)
                        }));
                    }
                    let mut succeeded = Vec::new();
                    let mut first_error = None;
                    for task in tasks {
                        match task.await {
                            Ok((endpoint_id, protocol, base_url, Ok(models))) => {
                                succeeded.push((endpoint_id, protocol, base_url, models));
                            }
                            Ok((_, _, _, Err(err))) => {
                                if first_error.is_none() {
                                    first_error = Some(err);
                                }
                            }
                            Err(err) => {
                                if first_error.is_none() {
                                    first_error = Some(err.to_string());
                                }
                            }
                        }
                    }
                    let result = if succeeded.is_empty() {
                        Err(first_error.unwrap_or_else(|| "fetch failed".into()))
                    } else {
                        Ok(merge_upstream_model_candidates(succeeded))
                    };
                    let _ = tx.send(result);
                    let _ = wake_tx.try_send(());
                });
            }
            Err(_) => {
                self.fetch_status = Some(
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamFailed {
                        error: "no runtime",
                    })
                    .into_owned(),
                );
                if let Ok(mut g) = self.fetch_rx.lock() {
                    *g = None;
                }
            }
        }
    }

    fn fetch_in_flight(&self) -> bool {
        self.fetch_rx.lock().ok().is_some_and(|g| g.is_some())
    }

    fn start_fetch_if_idle(&mut self, config: &Config, wake_tx: WakeSender<()>) {
        if self.fetch_in_flight() || !self.candidates.is_empty() {
            return;
        }
        self.start_fetch(config, wake_tx);
    }

    fn account_id(&self) -> &str {
        &self.account_ids[self.account_idx]
    }

    fn selected_endpoint(&self) -> Option<&str> {
        self.endpoints
            .get(self.endpoint_idx)
            .filter(|choice| !choice.virtual_choice && !choice.id.is_empty())
            .map(|choice| choice.id.as_str())
    }

    fn selected_endpoint_choice(&self) -> Option<&ModelEndpointChoice> {
        self.endpoints.get(self.endpoint_idx)
    }

    fn select_endpoint_by_id(&mut self, id: &str) -> bool {
        if let Some(idx) = self.endpoints.iter().position(|choice| choice.id == id) {
            let changed = idx != self.endpoint_idx;
            self.endpoint_idx = idx;
            return changed;
        }
        false
    }

    fn cycle_endpoint(&mut self, forward: bool, config: &Config) -> bool {
        if self.endpoints.len() <= 1 {
            return false;
        }
        let len = self.endpoints.len();
        self.endpoint_idx = if forward {
            (self.endpoint_idx + 1) % len
        } else {
            (self.endpoint_idx + len - 1) % len
        };
        self.endpoint_touched = true;
        self.last_spec = upstream_spec_for_account(
            config,
            self.account_id(),
            self.selected_endpoint(),
            &self.api_key,
        );
        true
    }

    fn endpoint_label(&self) -> String {
        self.endpoints
            .get(self.endpoint_idx)
            .map(ModelEndpointChoice::display_label)
            .unwrap_or_else(|| "—".to_string())
    }

    /// Whether the currently-selected provider still needs an api_key.
    fn account_needs_key(&self) -> bool {
        self.needs_key
            .get(self.account_idx)
            .copied()
            .unwrap_or(false)
    }

    fn fields(&self) -> Vec<ModelField> {
        let mut v = Vec::new();
        if self.edit_id.is_none() {
            v.push(ModelField::Account);
            v.push(ModelField::Endpoint);
            if self.account_needs_key() {
                v.push(ModelField::ApiKey);
            }
        } else {
            v.push(ModelField::Endpoint);
        }
        v.push(ModelField::Model);
        v.push(ModelField::Window);
        v.push(ModelField::MaxTokens);
        v.push(ModelField::SupportsVision);
        v.push(ModelField::ReasoningModel);
        if self.reasoning_model {
            v.push(ModelField::ReasoningHistory);
            v.push(ModelField::ReasoningEffort);
        }
        v.push(ModelField::MakeDefault);
        v
    }

    fn advance_focus(&mut self, forward: bool) {
        let fields = self.fields();
        let cur = fields.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if forward {
            (cur + 1) % fields.len()
        } else {
            (cur + fields.len() - 1) % fields.len()
        };
        self.focus = fields[next];
    }

    fn cycle_account(&mut self, forward: bool, config: &Config) -> bool {
        if self.account_ids.len() <= 1 {
            return false;
        }
        let len = self.account_ids.len();
        let next_idx = if forward {
            (self.account_idx + 1) % len
        } else {
            (self.account_idx + len - 1) % len
        };
        let next_id = self.account_ids[next_idx].clone();
        self.select_account_by_id(&next_id, config)
    }

    fn select_account_by_id(&mut self, id: &str, config: &Config) -> bool {
        let Some(idx) = self.account_ids.iter().position(|account| account == id) else {
            return false;
        };
        let changed = idx != self.account_idx;
        self.account_idx = idx;
        if changed {
            self.endpoints = endpoint_choices(config, id);
            self.endpoint_idx = default_endpoint_index(config, id, &self.endpoints);
            self.endpoint_touched = false;
            self.last_routed_model.clear();
            self.api_key.clear();
            self.candidates.clear();
            self.candidate_models.clear();
            self.candidate_routes.clear();
            self.candidate_idx = 0;
            self.fetch_status = None;
            self.capabilities = None;
            self.capability_memo.clear();
            self.supports_video = None;
            self.supports_audio = None;
            self.supports_rich_media = None;
            // 切换提供商时重置未手动改动的参数，等待新提供商推荐结果回填。
            if !self.window_touched {
                self.window.clear();
            }
            if !self.max_tokens_touched {
                self.max_tokens.clear();
            }
            if !self.vision_touched {
                self.supports_vision = false;
            }
            if !self.reasoning_touched {
                self.reasoning_model = false;
            }
            if !self.reasoning_history_touched {
                self.reasoning_history = false;
            }
            if !self.reasoning_effort_touched {
                self.reasoning_effort.clear();
            }
            self.last_spec =
                upstream_spec_for_account(config, id, self.selected_endpoint(), &self.api_key);
        }
        // The ApiKey field appears/disappears with the provider.
        if !self.fields().contains(&self.focus) {
            self.focus = ModelField::Account;
        }
        changed
    }
}

enum SelectTarget {
    AddProvider {
        form: AddForm,
        opened_from_list: bool,
    },
    ModelAccount {
        form: ModelForm,
    },
    ModelEndpoint {
        form: ModelForm,
    },
}

enum Mode {
    List,
    Add(AddForm),
    EditAccount(EditForm),
    Model(ModelForm),
    Select {
        picker: SearchableSelect,
        target: Box<SelectTarget>,
    },
}

fn provider_select_options(
    providers: &[provider_catalog::ProviderDescriptor],
) -> Vec<SelectOption> {
    providers
        .iter()
        .map(|provider| {
            let proto = provider.default_protocol.config_protocol();
            // 多端点提供商不展示单一默认协议名，仅保留端点数避免误导。
            let desc = if provider.default_endpoints.is_empty() {
                String::new()
            } else {
                provider.default_endpoints.len().to_string()
            };
            let mut terms = vec![provider.id.to_string(), proto.to_string()];
            if let Some(env) = provider.api_key_env {
                terms.push(env.to_string());
            }
            if let Some(url) = provider.default_base_url {
                terms.push(url.to_string());
            }
            for endpoint in provider.default_endpoints {
                terms.push(endpoint.protocol.config_protocol().to_string());
                terms.push(endpoint.base_url.to_string());
            }
            SelectOption {
                key: provider.id.to_string(),
                title: if provider.id == "custom" {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider).into_owned()
                } else {
                    provider.display_name.to_string()
                },
                desc,
                search_text: terms.join(" "),
            }
        })
        .collect()
}

fn account_select_options(config: &Config, account_ids: &[String]) -> Vec<SelectOption> {
    let accounts = config.logical_accounts();
    account_ids
        .iter()
        .map(|id| {
            let account = accounts.get(id);
            let vendor = account
                .map(|entry| entry.provider.clone())
                .unwrap_or_default();
            let mut terms = vec![id.clone(), vendor.clone()];
            if let Some(entry) = account {
                if let Some(protocol) = &entry.protocol {
                    terms.push(protocol.clone());
                }
                if let Some(url) = &entry.base_url {
                    terms.push(url.clone());
                }
            }
            SelectOption {
                key: id.clone(),
                title: id.clone(),
                desc: vendor,
                search_text: terms.join(" "),
            }
        })
        .collect()
}

fn endpoint_select_options(endpoints: &[ModelEndpointChoice]) -> Vec<SelectOption> {
    endpoints
        .iter()
        .map(|entry| {
            let proto = protocol_short_label(&entry.protocol);
            let title = entry.display_label();
            let search_text = format!(
                "{} {} {} {}",
                entry.id, entry.protocol, proto, entry.base_url
            );
            SelectOption {
                key: entry.id.clone(),
                title,
                desc: String::new(),
                search_text,
            }
        })
        .collect()
}

/// 按模型 ID 合并来自多个端点的上游模型列表，优先保留标记了推荐路由的条目。
fn merge_upstream_model_candidates(
    results: Vec<(String, String, String, Vec<UpstreamModel>)>,
) -> Vec<MergedUpstreamModel> {
    let mut merged: Vec<MergedUpstreamModel> = Vec::new();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    for (endpoint_id, protocol, base_url, models) in results {
        for model in models {
            let id = model.id.trim().to_string();
            if id.is_empty() {
                continue;
            }
            let route = (
                endpoint_id.clone(),
                protocol.clone(),
                base_url.clone(),
                model.recommended_endpoint == Some(true),
            );
            if let Some(&idx) = index_by_id.get(&id) {
                let existing = &mut merged[idx];
                if !existing
                    .routes
                    .iter()
                    .any(|entry| entry.0 == route.0 && entry.1 == route.1 && entry.2 == route.2)
                {
                    existing.routes.push(route);
                }
                if existing.model.context_window.is_none() {
                    existing.model.context_window = model.context_window;
                }
                if existing.model.max_output_tokens.is_none() {
                    existing.model.max_output_tokens = model.max_output_tokens;
                }
                if existing.model.input_modalities.is_none() {
                    existing.model.input_modalities = model.input_modalities;
                }
                if existing.model.output_modalities.is_none() {
                    existing.model.output_modalities = model.output_modalities;
                }
                if existing.model.reasoning_levels.is_none() {
                    existing.model.reasoning_levels = model.reasoning_levels;
                }
                if existing.model.reasoning_model.is_none() {
                    existing.model.reasoning_model = model.reasoning_model;
                }
                if existing.model.supported_endpoints.is_none() {
                    existing.model.supported_endpoints = model.supported_endpoints;
                }
                if model.recommended_endpoint == Some(true) {
                    existing.model.recommended_endpoint = Some(true);
                }
            } else {
                index_by_id.insert(id.clone(), merged.len());
                merged.push(MergedUpstreamModel {
                    model: UpstreamModel { id, ..model },
                    routes: vec![route],
                });
            }
        }
    }
    merged
}

fn open_add_account_mode() -> Mode {
    let form = AddForm::new();
    if form.providers.len() > 1 {
        let current = Some(form.provider().id.to_string());
        let items = provider_select_options(&form.providers);
        let picker = SearchableSelect::new(
            crate::i18n::t(crate::i18n::Msg::ProviderPanelPickProviderTitle),
            items,
            current,
            String::new(),
        );
        Mode::Select {
            picker,
            target: Box::new(SelectTarget::AddProvider {
                form,
                opened_from_list: true,
            }),
        }
    } else {
        Mode::Add(form)
    }
}

pub struct ProviderPanel {
    tab: Tab,
    selected: usize,
    mode: Mode,
    /// Search/filter query for the list (the plugin-style search box).
    query: String,
    /// When set (via drilling into an account with ↵), the Models tab shows only
    /// this account's models. Cleared by Tab / Esc.
    account_filter: Option<String>,
    /// The row armed by the first Ctrl+D. A second Ctrl+D deletes only when the
    /// same logical row is still selected; every other list action disarms it.
    pending_delete: Option<(String, bool)>,
    /// 从 `/models` 直接进入模型编辑/添加时，按 Esc 或保存后直接返回 `/models`。
    close_on_model_exit: bool,
}

/// Rows the List layout pushes before the first account/model row: the tab bar,
/// a blank, the reserved plugin search box (index 2), and a blank separator.
/// The selection offset MUST equal the number of these header pushes — keep this
/// in lockstep with the `items.push(...)` calls at the top of the List arm in
/// [`ProviderPanel::draw`].
const LIST_HEADER_ROWS: usize = 4;

/// Virtual last row on the 账号 tab: "+ 添加自定义 provider". Not a real id, so it
/// never collides with an account; selecting it opens the add-account form.
const ADD_PROVIDER_ROW: &str = "\u{1}add-provider";
const ADD_MODEL_ROW: &str = "\u{1}add-model";

/// 返回某个提供商下真实可用的端点列表；有显式端点时不再混入空的“默认”占位项，
/// 仅在旧账号没有任何显式端点时回退为单条账号级 URL。
fn endpoint_choices(config: &Config, account_id: &str) -> Vec<ModelEndpointChoice> {
    let default_id = config
        .provider_accounts
        .get(account_id)
        .and_then(|account| account.default_endpoint.as_deref());
    let mut named: Vec<_> = config
        .provider_endpoints
        .iter()
        .filter(|(_, endpoint)| {
            endpoint.account == account_id && !endpoint.base_url.trim().is_empty()
        })
        .map(|(id, endpoint)| ModelEndpointChoice {
            id: id.clone(),
            protocol: endpoint.protocol.clone(),
            base_url: endpoint.base_url.trim().to_string(),
            virtual_choice: false,
        })
        .collect();
    named.sort_by(|a, b| {
        let a_default = default_id == Some(a.id.as_str());
        let b_default = default_id == Some(b.id.as_str());
        b_default.cmp(&a_default).then_with(|| a.id.cmp(&b.id))
    });
    if named.len() > 1 {
        return named;
    }
    if let Some(account) = config.logical_accounts().get(account_id) {
        let fallback_url = named
            .first()
            .map(|ep| ep.base_url.clone())
            .or_else(|| {
                account
                    .base_url
                    .clone()
                    .filter(|url| !url.trim().is_empty())
            })
            .or_else(|| {
                provider_preset::preset_or_compatible(&account.provider)
                    .default_base_url
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let base_protocol = named
            .first()
            .map(|ep| ep.protocol.clone())
            .or_else(|| account.protocol.clone())
            .or_else(|| {
                provider_catalog::resolve_protocol(&account.provider).map(|p| p.id.to_string())
            })
            .or_else(|| {
                provider_catalog::provider(&account.provider)
                    .map(|p| p.default_protocol.config_protocol().to_string())
            })
            .unwrap_or_else(|| "chat-completions".to_string());
        let base_full_url = named
            .first()
            .and_then(|ep| config.provider_endpoints.get(&ep.id))
            .and_then(|ep| ep.compat.full_url)
            .unwrap_or_else(|| account.compat.full_url.unwrap_or(false));
        let mut choices: Vec<ModelEndpointChoice> = if !named.is_empty() {
            named
        } else if !fallback_url.is_empty() {
            vec![ModelEndpointChoice {
                id: format!("__proto__:{base_protocol}"),
                protocol: base_protocol.clone(),
                base_url: fallback_url.clone(),
                virtual_choice: true,
            }]
        } else {
            Vec::new()
        };
        let has_protocol = |list: &[ModelEndpointChoice], proto_id: &str| {
            list.iter().any(|ep| {
                provider_catalog::resolve_protocol(&ep.protocol)
                    .map(|p| p.id)
                    .unwrap_or(ep.protocol.as_str())
                    == proto_id
            })
        };
        // 单端点或未显式落盘 `provider_endpoints` 时，自动补齐目录预设地址或全协议推导地址，
        // 让 `/models` 添加/编辑模型时始终支持 `←`/`→` 切换类型并自动联动 URL。
        // 若当前已勾选自定义完整 URL（`full_url = true`），则不做整条替换或局部改写。
        let catalog = provider_catalog::provider(&account.provider);
        if !base_full_url {
            if let Some(desc) = &catalog {
                for preset_ep in desc.default_endpoints {
                    let proto_id = preset_ep.protocol.config_protocol();
                    if !has_protocol(&choices, proto_id) {
                        choices.push(ModelEndpointChoice {
                            id: format!("__proto__:{proto_id}"),
                            protocol: proto_id.to_string(),
                            base_url: preset_ep.base_url.trim().to_string(),
                            virtual_choice: true,
                        });
                    }
                }
            }
        }
        if !fallback_url.is_empty() {
            let base_draft = EndpointDraft::new(&base_protocol, fallback_url, base_full_url);
            let count = provider_catalog::PROTOCOLS.len();
            for step in 1..count {
                let target_idx = (base_draft.protocol_idx + step) % count;
                let proto_id = provider_catalog::PROTOCOLS[target_idx].id;
                if has_protocol(&choices, proto_id) {
                    continue;
                }
                let mut probe = base_draft.clone();
                for _ in 0..step {
                    probe.cycle_protocol(true, catalog.as_ref(), None);
                }
                choices.push(ModelEndpointChoice {
                    id: format!("__proto__:{proto_id}"),
                    protocol: proto_id.to_string(),
                    base_url: probe.base_url.trim().to_string(),
                    virtual_choice: true,
                });
            }
        }
        return choices;
    }
    named
}

fn default_endpoint_index(
    config: &Config,
    account_id: &str,
    endpoints: &[ModelEndpointChoice],
) -> usize {
    config
        .provider_accounts
        .get(account_id)
        .and_then(|account| account.default_endpoint.as_deref())
        .and_then(|default_id| endpoints.iter().position(|choice| choice.id == default_id))
        .unwrap_or(0)
}

fn resolve_or_materialize_model_endpoint(
    persisted: &mut Config,
    account_id: &str,
    choice: Option<&ModelEndpointChoice>,
) -> Option<String> {
    let choice = choice?;
    if !choice.virtual_choice {
        return (!choice.id.is_empty()).then(|| choice.id.clone());
    }
    let clean_url = choice.base_url.trim();
    if clean_url.is_empty() {
        return None;
    }
    let proto_id = provider_catalog::resolve_protocol(&choice.protocol)
        .map(|p| p.id)
        .unwrap_or(choice.protocol.as_str());
    let default_ep = persisted.resolve_account_endpoint(account_id, None).ok();
    let matches_default = default_ep.as_ref().is_some_and(|ep| {
        let def_proto = provider_catalog::resolve_protocol(&ep.protocol)
            .map(|p| p.id)
            .unwrap_or(ep.protocol.as_str());
        def_proto == proto_id && ep.base_url.as_deref().map(str::trim) == Some(clean_url)
    });
    if matches_default {
        return persisted
            .provider_accounts
            .get(account_id)
            .and_then(|acc| acc.default_endpoint.clone());
    }
    if let Some((existing_id, _)) = persisted.provider_endpoints.iter().find(|(_, ep)| {
        let ep_proto = provider_catalog::resolve_protocol(&ep.protocol)
            .map(|p| p.id)
            .unwrap_or(ep.protocol.as_str());
        ep.account == account_id && ep_proto == proto_id && ep.base_url.trim() == clean_url
    }) {
        return Some(existing_id.clone());
    }
    let base = format!("{account_id}-{proto_id}");
    let new_id = persisted.unique_endpoint_id(&base, None);
    persisted.provider_endpoints.insert(
        new_id.clone(),
        jeikcode_config::config::provider::ProviderEndpointConfig {
            account: account_id.to_string(),
            protocol: proto_id.to_string(),
            base_url: clean_url.to_string(),
            display_name: None,
            user_agent: None,
            skip_tls_verify: false,
            compat: Default::default(),
        },
    );
    Some(new_id)
}

#[cfg(test)]
fn endpoint_label(config: &Config, endpoint_id: &str) -> String {
    config
        .provider_endpoints
        .get(endpoint_id)
        .map(|endpoint| endpoint.base_url.clone())
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| endpoint_id.to_string())
}

fn upstream_spec_for_account(
    config: &Config,
    account_id: &str,
    endpoint_id: Option<&str>,
    form_api_key: &str,
) -> Option<UpstreamListSpec> {
    let endpoint = config
        .resolve_account_endpoint(account_id, endpoint_id)
        .ok()?;
    let base_url = endpoint.base_url?;
    if base_url.trim().is_empty() {
        return None;
    }
    let mut api_key = form_api_key.trim().to_string();
    if api_key.is_empty() {
        api_key = config
            .resolve_account_api_key(account_id)
            .unwrap_or_default();
    }
    Some(UpstreamListSpec {
        protocol: endpoint.protocol,
        base_url,
        api_key,
        skip_tls_verify: endpoint.skip_tls_verify,
        provider_id: config
            .logical_accounts()
            .get(account_id)
            .map(|account| account.provider.clone())
            .unwrap_or_else(|| "custom".to_string()),
    })
}

fn is_add_shortcut(code: &KeyCode, mods: KeyModifiers) -> bool {
    crate::input::key_action::is_ctrl_letter(*code, mods, 'a')
}

/// 删除当前端点行：使用 `Ctrl+D`，避免 `Ctrl+-` / `Ctrl++` 与终端缩放冲突。
fn is_delete_endpoint_shortcut(code: KeyCode, mods: KeyModifiers) -> bool {
    crate::input::key_action::is_ctrl_letter(code, mods, 'd')
}

impl ProviderPanel {
    /// Apply a single-line paste to the field currently being edited.
    ///
    /// Provider form values are all single-line. Normalize terminal line
    /// endings and use only the first pasted line so an accidental trailing
    /// newline cannot leak into an account id, URL, key, or model name.
    fn apply_paste_text(&mut self, text: &str) {
        let clean = text.trim().split(['\r', '\n']).next().unwrap_or("").trim();
        match &mut self.mode {
            Mode::Add(form) => match form.focus {
                FormField::ApiKey => form.api_key.push_str(clean),
                FormField::EndpointUrl(idx) => {
                    if let Some(ep) = form.endpoints.get_mut(idx) {
                        ep.push_url_str(clean);
                    }
                }
                FormField::Name => {
                    if !clean.is_empty() {
                        if form.name_auto_filled {
                            form.name.clear();
                        }
                        form.name.push_str(clean);
                        form.name_auto_filled = false;
                    }
                }
                FormField::Provider
                | FormField::EndpointFullUrl(_)
                | FormField::EndpointProtocol(_)
                | FormField::Save => {}
            },
            Mode::EditAccount(form) => match form.focus {
                FormField::Name => {
                    if !clean.is_empty() {
                        form.name.push_str(clean);
                    }
                }
                FormField::ApiKey => form.api_key.push_str(clean),
                FormField::EndpointUrl(idx) => {
                    if let Some(ep) = form.endpoints.get_mut(idx) {
                        ep.push_url_str(clean);
                    }
                }
                FormField::Provider
                | FormField::EndpointFullUrl(_)
                | FormField::EndpointProtocol(_)
                | FormField::Save => {}
            },
            Mode::Model(form) => match form.focus {
                ModelField::ApiKey => form.api_key.push_str(clean),
                ModelField::Model => {
                    form.model.push_str(clean);
                    form.candidate_idx = 0;
                    form.clamp_candidate_idx();
                }
                ModelField::Window => {
                    form.window
                        .extend(clean.chars().filter(char::is_ascii_digit));
                    form.window_touched = true;
                }
                ModelField::MaxTokens => {
                    form.max_tokens
                        .extend(clean.chars().filter(char::is_ascii_digit));
                    form.max_tokens_touched = true;
                }
                ModelField::Account
                | ModelField::Endpoint
                | ModelField::MakeDefault
                | ModelField::SupportsVision
                | ModelField::ReasoningModel
                | ModelField::ReasoningHistory
                | ModelField::ReasoningEffort => {}
            },
            Mode::Select { picker, .. } => {
                picker.push_str(clean);
            }
            Mode::List => {
                self.query.push_str(clean);
                self.selected = 0;
                self.pending_delete = None;
            }
        }
    }

    pub fn open() -> Self {
        Self {
            tab: Tab::Accounts,
            selected: 0,
            mode: Mode::List,
            query: String::new(),
            account_filter: None,
            pending_delete: None,
            close_on_model_exit: false,
        }
    }

    /// Open directly into adding a model, defaulting to the current session
    /// model's provider and endpoint when available.
    pub fn open_add_model(
        &mut self,
        config: &jeikcode_config::Config,
        preferred_account: Option<&str>,
        preferred_endpoint: Option<&str>,
        wake_tx: WakeSender<()>,
    ) {
        self.tab = Tab::Models;
        if let Some(mut form) =
            ModelForm::new_add_with_endpoint(config, preferred_account, preferred_endpoint)
        {
            form.start_fetch(config, wake_tx);
            self.mode = Mode::Model(form);
        }
    }

    /// 从 `/models` 独立打开新增模型表单，退出时直接回到 `/models`。
    pub fn open_add_model_standalone(
        &mut self,
        config: &jeikcode_config::Config,
        preferred_account: Option<&str>,
        preferred_endpoint: Option<&str>,
        wake_tx: WakeSender<()>,
    ) -> bool {
        self.close_on_model_exit = true;
        self.tab = Tab::Models;
        if let Some(mut form) =
            ModelForm::new_add_with_endpoint(config, preferred_account, preferred_endpoint)
        {
            form.start_fetch(config, wake_tx);
            self.mode = Mode::Model(form);
            true
        } else {
            false
        }
    }

    /// 从 `/models` 独立打开编辑模型表单，退出时直接回到 `/models`。
    pub fn open_edit_model_standalone(
        &mut self,
        config: &jeikcode_config::Config,
        model_id: &str,
        wake_tx: WakeSender<()>,
    ) -> bool {
        self.close_on_model_exit = true;
        self.tab = Tab::Models;
        if let Some(mut form) = ModelForm::new_edit(config, model_id) {
            form.start_fetch(config, wake_tx);
            self.mode = Mode::Model(form);
            true
        } else {
            false
        }
    }

    /// 供 `/models` 确认弹窗直接删除单个模型并清理活跃度记录。
    pub(crate) fn delete_model_by_id(
        ctx: &mut LoopCtx,
        id: &str,
        renderer: &mut dyn Renderer,
    ) -> bool {
        let deleted = Self::open().commit_delete(id, false, ctx, renderer);
        if deleted {
            jeikcode_daemon::remove_provider_activity_model(id);
        }
        deleted
    }

    /// The 账号 tab list: configured accounts first (new-schema + folded
    /// CodingPlan, sorted by model-count DESC), then every unconfigured preset
    /// VENDOR (deepseek/openai/… — name only) so the user can pick one and add a
    /// model to it. Pure-legacy `[providers.*]` are excluded (they show flattened
    /// on the 模型 tab); the custom-endpoint presets are reached via the trailing
    /// "＋ 添加自定义 provider" row instead.
    fn account_ids(config: &Config) -> Vec<String> {
        let accounts = config.logical_accounts();
        let models = config.logical_models();
        let mut with_count: Vec<(String, usize)> = accounts
            .keys()
            .filter(|id| config.provider_accounts.contains_key(*id))
            .map(|id| {
                let count = models.values().filter(|m| &m.account == id).count();
                (id.clone(), count)
            })
            .collect();
        with_count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        with_count.into_iter().map(|(id, _)| id).collect()
    }

    /// Human-facing account label. Stable account ids remain the selection and
    /// persistence keys; only preset-shaped accounts inherit the preset's
    /// display name so custom account ids are never relabelled as their wire
    /// provider.
    fn account_label(config: &Config, id: &str) -> String {
        let Some(account) = config.provider_accounts.get(id) else {
            return id.to_string();
        };
        if let Some(display_name) = account
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return display_name.to_string();
        }
        if account.provider != id {
            return id.to_string();
        }
        provider_catalog::provider(&account.provider)
            .map(|provider| {
                if provider.id == "custom" {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider).into_owned()
                } else {
                    provider.display_name.to_string()
                }
            })
            .or_else(|| {
                provider_preset::legacy_preset(&account.provider)
                    .map(|preset| preset.display_name.to_string())
            })
            .unwrap_or_else(|| id.to_string())
    }

    /// Model selection ids grouped by account (matches the /model order).
    fn model_ids(config: &Config) -> Vec<String> {
        let models = config.logical_models();
        let mut ids: Vec<String> = models.keys().cloned().collect();
        ids.sort_by(|a, b| {
            let key = |id: &String| {
                models
                    .get(id)
                    .map(|m| (m.account.clone(), m.model.clone()))
                    .unwrap_or_else(|| (id.clone(), String::new()))
            };
            key(a).cmp(&key(b))
        });
        ids
    }

    /// Ids for the current tab, filtered by the search query (matched against
    /// the id, vendor/preset, and model name).
    fn filtered_ids(&self, config: &Config) -> Vec<String> {
        let mut all = match self.tab {
            Tab::Accounts => Self::account_ids(config),
            Tab::Models => Self::model_ids(config),
        };
        let models = config.logical_models();
        // Drill-in: on the Models tab, restrict to a single provider when the
        // user entered via Enter on a provider row (Tab / Esc clears it).
        if self.tab == Tab::Models {
            if let Some(acct) = &self.account_filter {
                all.retain(|id| models.get(id).is_some_and(|m| &m.account == acct));
            }
        }
        if self.query.trim().is_empty() {
            return all;
        }
        let q = self.query.to_lowercase();
        let accounts = config.logical_accounts();
        all.into_iter()
            .filter(|id| {
                if id.to_lowercase().contains(&q) {
                    return true;
                }
                match self.tab {
                    Tab::Accounts => accounts
                        .get(id)
                        .is_some_and(|a| a.provider.to_lowercase().contains(&q)),
                    Tab::Models => models.get(id).is_some_and(|m| {
                        m.model.to_lowercase().contains(&q) || m.account.to_lowercase().contains(&q)
                    }),
                }
            })
            .collect()
    }

    /// Switch to `tab`, resetting the selection and clearing both filters (the
    /// search query and the account drill-in) so the destination shows its full
    /// list.
    fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.selected = 0;
        self.query.clear();
        self.account_filter = None;
        self.pending_delete = None;
    }

    /// Keep the panel open after creating an account and drill directly into
    /// that account's model list.
    fn show_models_for_account(&mut self, account_id: &str) {
        self.tab = Tab::Models;
        self.selected = 0;
        self.mode = Mode::List;
        self.query.clear();
        self.account_filter = Some(account_id.to_string());
        self.pending_delete = None;
    }

    /// Arm a row on the first Ctrl+D and confirm it on the second. Returning
    /// true means the caller should perform the destructive operation.
    fn confirm_double_delete(&mut self, id: &str, is_account: bool) -> bool {
        let target = (id.to_string(), is_account);
        if self.pending_delete.as_ref() == Some(&target) {
            self.pending_delete = None;
            true
        } else {
            self.pending_delete = Some(target);
            false
        }
    }

    /// Selectable row count, including the trailing add row on both tabs.
    fn current_len(&self, config: &Config) -> usize {
        self.filtered_ids(config).len() + 1
    }

    fn selected_id(&self, config: &Config) -> Option<String> {
        let ids = self.filtered_ids(config);
        match self.tab {
            Tab::Accounts => {
                if self.selected == 0 {
                    return Some(ADD_PROVIDER_ROW.to_string());
                }
                ids.get(self.selected - 1).cloned()
            }
            Tab::Models => {
                if self.selected == ids.len() {
                    return Some(ADD_MODEL_ROW.to_string());
                }
                ids.get(self.selected).cloned()
            }
        }
    }

    fn begin_add_for_current_tab(&mut self, config: &Config, wake_tx: WakeSender<()>) {
        self.pending_delete = None;
        self.mode = match self.tab {
            Tab::Accounts => open_add_account_mode(),
            Tab::Models => ModelForm::new_add(config, self.account_filter.as_deref())
                .map(|mut form| {
                    form.start_fetch(config, wake_tx);
                    Mode::Model(form)
                })
                .unwrap_or_else(open_add_account_mode),
        };
    }

    /// Persist a new provider and all of its endpoint drafts through the shared setup service.
    fn save_add(
        &self,
        form: &AddForm,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Option<String> {
        let base_id = sanitize_account_name(form.name.trim());
        let endpoints = form.setup_endpoints(&base_id);
        if base_id.is_empty() || endpoints.is_empty() {
            return None;
        }
        let primary_protocol = endpoints[0].protocol.clone();
        let api_key = form.api_key.trim().to_string();
        let request = jeikcode_coding::provider_setup::ProviderSetupRequest {
            account: jeikcode_coding::provider_setup::ProviderSetupAccount {
                id: base_id.clone(),
                provider: Some(form.provider().id.to_string()),
                protocol: Some(primary_protocol),
                api_key: (!api_key.is_empty()).then(|| api_key.clone()),
                base_url: None,
                skip_tls_verify: None,
            },
            endpoints,
            models: Vec::new(),
            set_default: false,
        };
        update_config_and_reload(
            ctx,
            renderer,
            ConfigReloadSelection::KeepCurrent,
            move |persisted| {
                let (next, result) =
                    jeikcode_coding::provider_setup::apply_provider_setup(persisted, &request)
                        .map_err(anyhow::Error::msg)?;
                *persisted = next;
                Ok(result.account_id)
            },
            |account_id| {
                crate::i18n::t(crate::i18n::Msg::ProviderAdded { name: account_id }).into_owned()
            },
        )
    }

    /// Build an edit form pre-filled with the provider's credential and all endpoints.
    fn open_edit(config: &Config, id: &str) -> EditForm {
        let is_legacy =
            !config.provider_accounts.contains_key(id) && config.providers.contains_key(id);
        let configured_account = config.provider_accounts.get(id);
        let virtual_preset = false;
        let provider_id = if is_legacy {
            config
                .providers
                .get(id)
                .map(|p| p.provider_type.clone())
                .unwrap_or_default()
        } else {
            configured_account
                .map(|a| a.provider.clone())
                .unwrap_or_else(|| id.to_string())
        };
        let default_ep_id = configured_account.and_then(|a| a.default_endpoint.as_deref());
        let mut existing_endpoints: Vec<(
            String,
            jeikcode_config::config::provider::ProviderEndpointConfig,
        )> = if is_legacy {
            Vec::new()
        } else {
            config
                .provider_endpoints
                .iter()
                .filter(|(_, ep)| ep.account == id)
                .map(|(ep_id, ep)| (ep_id.clone(), ep.clone()))
                .collect()
        };
        existing_endpoints.sort_by(|a, b| {
            let a_def = default_ep_id == Some(a.0.as_str());
            let b_def = default_ep_id == Some(b.0.as_str());
            b_def.cmp(&a_def).then_with(|| a.0.cmp(&b.0))
        });

        let original_endpoint_ids: Vec<String> = existing_endpoints
            .iter()
            .map(|(ep_id, _)| ep_id.clone())
            .collect();
        let mut saved_protocol_urls: HashMap<String, String> = HashMap::new();
        for (_, ep) in &existing_endpoints {
            let url = ep.base_url.trim();
            if url.is_empty() {
                continue;
            }
            let proto_id = provider_catalog::resolve_protocol(&ep.protocol)
                .map(|p| p.id)
                .unwrap_or(ep.protocol.as_str());
            saved_protocol_urls
                .entry(proto_id.to_string())
                .or_insert_with(|| url.to_string());
        }
        let endpoints = if !existing_endpoints.is_empty() {
            existing_endpoints
                .into_iter()
                .map(|(ep_id, ep)| {
                    EndpointDraft::from_existing(
                        ep_id,
                        &ep.protocol,
                        ep.base_url,
                        ep.compat.full_url.unwrap_or(false),
                    )
                })
                .collect()
        } else {
            let base_url = if is_legacy {
                config
                    .providers
                    .get(id)
                    .and_then(|p| p.base_url.clone())
                    .or_else(|| {
                        provider_preset::preset_or_compatible(&provider_id)
                            .default_base_url
                            .map(str::to_string)
                    })
                    .unwrap_or_default()
            } else {
                config
                    .resolve_account_endpoint(id, None)
                    .ok()
                    .and_then(|endpoint| endpoint.base_url)
                    .or_else(|| configured_account.and_then(|a| a.base_url.clone()))
                    .or_else(|| {
                        provider_preset::preset_or_compatible(&provider_id)
                            .default_base_url
                            .map(str::to_string)
                    })
                    .unwrap_or_default()
            };
            let protocol_id = if is_legacy {
                provider_catalog::resolve_protocol(&provider_id)
                    .map(|protocol| protocol.id)
                    .unwrap_or("chat-completions")
            } else {
                config
                    .resolve_account_endpoint(id, None)
                    .ok()
                    .map(|endpoint| endpoint.protocol)
                    .and_then(|protocol| {
                        provider_catalog::resolve_protocol(&protocol).map(|protocol| protocol.id)
                    })
                    .unwrap_or_else(|| {
                        provider_catalog::provider(&provider_id)
                            .map(|provider| provider.default_protocol.config_protocol())
                            .unwrap_or("chat-completions")
                    })
            };
            vec![EndpointDraft::new(protocol_id, base_url, false)]
        };

        let vendor_locked = false;
        EditForm {
            id: id.to_string(),
            name: id.to_string(),
            is_legacy,
            provider_id: provider_id.clone(),
            materialize_provider: virtual_preset.then_some(provider_id),
            vendor_locked,
            protocol_locked: virtual_preset,
            api_key: String::new(),
            endpoints,
            original_endpoint_ids,
            saved_protocol_urls,
            focus: FormField::Name,
        }
    }

    /// Apply a provider edit in place (blank API key keeps the current secret; endpoints synced; supports rename).
    fn save_edit(&self, form: &EditForm, ctx: &mut LoopCtx, renderer: &mut dyn Renderer) -> bool {
        let mut form = form.clone();
        let target_id = sanitize_account_name(&form.name);
        if target_id.is_empty() {
            return false;
        }
        let has_url = form
            .endpoints
            .iter()
            .any(|ep| !ep.effective_url().is_empty());
        if !has_url {
            return false;
        }
        let old_id = form.id.clone();
        let display_id = target_id.clone();
        let committed = update_config_and_reload(
            ctx,
            renderer,
            ConfigReloadSelection::KeepCurrent,
            move |persisted| {
                if form.materialize_provider.is_none()
                    && !persisted.provider_accounts.contains_key(&form.id)
                    && !persisted.providers.contains_key(&form.id)
                {
                    anyhow::bail!("provider account {:?} changed; reopen /provider", form.id);
                }
                if form.is_legacy && persisted.providers.contains_key(&form.id) {
                    persisted
                        .upgrade_legacy_provider(&form.id)
                        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                    form.is_legacy = false;
                }
                Self::apply_account_edit(&form, persisted)
            },
            |_| {
                crate::i18n::t(crate::i18n::Msg::ProviderUpdated { name: &display_id }).into_owned()
            },
        )
        .is_some();
        if committed && target_id != old_id {
            jeikcode_daemon::rename_provider_activity_account(&old_id, &target_id);
        }
        committed
    }

    fn apply_account_edit(form: &EditForm, desired: &mut Config) -> anyhow::Result<()> {
        let api_key = form.api_key.trim();
        let target_id = sanitize_account_name(&form.name);
        if target_id.is_empty() {
            anyhow::bail!("provider name is required");
        }
        let normalized_rows: Vec<(Option<String>, String, String, bool)> = form
            .endpoints
            .iter()
            .filter_map(|ep| {
                let url = ep.effective_url();
                (!url.is_empty()).then(|| {
                    (
                        ep.endpoint_id.clone(),
                        ep.protocol().id.to_string(),
                        url,
                        ep.full_url,
                    )
                })
            })
            .collect();
        if normalized_rows.is_empty() {
            anyhow::bail!("at least one endpoint base_url is required");
        }

        if target_id != form.id
            && (desired.provider_accounts.contains_key(&target_id)
                || desired.providers.contains_key(&target_id))
        {
            anyhow::bail!("provider account `{target_id}` already exists");
        }

        if form.is_legacy {
            if let Some(mut p) = desired.providers.remove(&form.id) {
                let (_, protocol, base_url, _) = &normalized_rows[0];
                if !form.vendor_locked && !form.protocol_locked {
                    p.provider_type = protocol.clone();
                }
                if !api_key.is_empty() {
                    p.api_key = Some(api_key.to_string());
                }
                p.base_url = Some(base_url.clone());
                desired.providers.insert(target_id, p);
            }
            return Ok(());
        }

        if desired.provider_accounts.contains_key(&form.id) {
            if target_id != form.id {
                let account = desired.provider_accounts.remove(&form.id).unwrap();
                desired.provider_accounts.insert(target_id.clone(), account);
                for model in desired.models.values_mut() {
                    if model.account == form.id {
                        model.account = target_id.clone();
                    }
                }
                for endpoint in desired.provider_endpoints.values_mut() {
                    if endpoint.account == form.id {
                        endpoint.account = target_id.clone();
                    }
                }
            }
            let provider = desired
                .provider_accounts
                .get(&target_id)
                .map(|account| account.provider.clone())
                .unwrap_or_default();
            let previous_default_ep = desired
                .provider_accounts
                .get(&target_id)
                .and_then(|account| account.default_endpoint.clone());
            let previous_base_url = desired
                .provider_accounts
                .get(&target_id)
                .and_then(|account| account.base_url.clone());
            if !api_key.is_empty() {
                if let Some(account) = desired.provider_accounts.get_mut(&target_id) {
                    account.api_key = Some(api_key.to_string());
                }
            }

            let should_materialize_endpoints = !form.original_endpoint_ids.is_empty()
                || normalized_rows.len() > 1
                || normalized_rows.iter().any(|(_, _, _, full_url)| *full_url);

            if !should_materialize_endpoints {
                let (_, protocol, base_url, _) = &normalized_rows[0];
                desired.set_account_default_protocol(&target_id, protocol);
                let default = provider_catalog::provider(&provider)
                    .and_then(|provider| provider.default_base_url)
                    .or_else(|| {
                        provider_preset::legacy_preset(&provider).and_then(|p| p.default_base_url)
                    });
                let normalized_override =
                    (Some(base_url.as_str()) != default).then(|| base_url.clone());
                if normalized_override != previous_base_url {
                    desired.set_account_default_base_url(&target_id, normalized_override);
                }
                return Ok(());
            }

            let retained_ids: std::collections::HashSet<String> = normalized_rows
                .iter()
                .filter_map(|(ep_id, _, _, _)| ep_id.clone())
                .collect();
            for removed_id in &form.original_endpoint_ids {
                if retained_ids.contains(removed_id) {
                    continue;
                }
                if desired
                    .models
                    .values()
                    .any(|model| model.endpoint.as_deref() == Some(removed_id.as_str()))
                {
                    anyhow::bail!("endpoint `{removed_id}` is still referenced by a model");
                }
            }
            for removed_id in &form.original_endpoint_ids {
                if !retained_ids.contains(removed_id) {
                    desired.provider_endpoints.remove(removed_id);
                }
            }

            let mut saved_ids = Vec::with_capacity(normalized_rows.len());
            for (index, (ep_id, protocol, base_url, full_url)) in
                normalized_rows.into_iter().enumerate()
            {
                let id = match ep_id {
                    Some(existing_id) => {
                        if let Some(ep) = desired.provider_endpoints.get_mut(&existing_id) {
                            ep.protocol = protocol;
                            ep.base_url = base_url;
                            ep.compat.full_url = full_url.then_some(true);
                        } else {
                            desired.provider_endpoints.insert(
                                existing_id.clone(),
                                jeikcode_config::config::provider::ProviderEndpointConfig {
                                    account: target_id.clone(),
                                    protocol,
                                    base_url,
                                    display_name: None,
                                    user_agent: None,
                                    skip_tls_verify: false,
                                    compat:
                                        jeikcode_config::config::provider::ProviderCompatOptions {
                                            full_url: full_url.then_some(true),
                                            ..Default::default()
                                        },
                                },
                            );
                        }
                        existing_id
                    }
                    None => {
                        let base = if index == 0 {
                            format!("{}-default", target_id)
                        } else {
                            format!("{}-endpoint-{}", target_id, index + 1)
                        };
                        let new_id = desired.unique_endpoint_id(&base, None);
                        desired.provider_endpoints.insert(
                            new_id.clone(),
                            jeikcode_config::config::provider::ProviderEndpointConfig {
                                account: target_id.clone(),
                                protocol,
                                base_url,
                                display_name: None,
                                user_agent: None,
                                skip_tls_verify: false,
                                compat: jeikcode_config::config::provider::ProviderCompatOptions {
                                    full_url: full_url.then_some(true),
                                    ..Default::default()
                                },
                            },
                        );
                        new_id
                    }
                };
                saved_ids.push(id);
            }

            let next_default_id = previous_default_ep
                .filter(|id| saved_ids.iter().any(|saved| saved == id))
                .or_else(|| saved_ids.first().cloned());
            if let Some(account) = desired.provider_accounts.get_mut(&target_id) {
                account.default_endpoint = next_default_id.clone();
            }
            if let Some(default_id) = next_default_id {
                if let Some(ep) = desired.provider_endpoints.get(&default_id) {
                    let proto = ep.protocol.clone();
                    let url = ep.base_url.clone();
                    desired.set_account_default_protocol(&target_id, &proto);
                    desired.set_account_default_base_url(&target_id, Some(url));
                }
            }
        } else if let Some(original_provider) = &form.materialize_provider {
            let provider = original_provider.clone();
            let (_, protocol, base_url, _) = &normalized_rows[0];
            let provider_default =
                provider_preset::preset_or_compatible(&provider).default_base_url;
            desired.provider_accounts.insert(
                target_id,
                ProviderAccountConfig {
                    provider,
                    protocol: Some(protocol.clone()),
                    display_name: None,
                    api_key: (!api_key.is_empty()).then(|| api_key.to_string()),
                    base_url: (!base_url.is_empty() && Some(base_url.as_str()) != provider_default)
                        .then(|| base_url.clone()),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
        }
        Ok(())
    }

    fn is_virtual_account_row(config: &Config, id: &str) -> bool {
        !config.provider_accounts.contains_key(id) && !config.providers.contains_key(id)
    }

    /// Add a model to an existing account, or edit an existing model's wire name
    /// + window in place (preserving its other fields), then save.
    fn save_model(&self, form: &ModelForm, ctx: &mut LoopCtx, renderer: &mut dyn Renderer) -> bool {
        let account_id = form.account_id().to_string();
        let model_name = form.model.trim().to_string();
        if model_name.is_empty() {
            return false;
        }
        let requested_window = if form.window_touched {
            form.window
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|window| *window > 0)
        } else {
            None
        };
        let requested_max_tokens = form
            .max_tokens
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|max_tokens| *max_tokens > 0);
        let max_tokens_touched = form.max_tokens_touched;
        let reasoning_effort_choice = form.effective_reasoning_effort();
        let reasoning_history_touched = form.reasoning_history_touched;
        let reasoning_history_value = form.reasoning_history;
        let recommended_reasoning_levels = form
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.reasoning_levels.clone())
            .filter(|levels| !levels.is_empty());
        let edit_id = form.edit_id.clone();
        let selected_endpoint_choice = form.selected_endpoint_choice().cloned();
        let needs_key = form.edit_id.is_none() && form.account_needs_key();
        let api_key = form.api_key.trim().to_string();
        let make_default = form.make_default;
        // Persist the form's image-input choice (TOML `image_input`) so paste/send
        // gates never re-guess after save.
        let supports_vision = form.supports_vision;
        let supports_video = form.supports_video;
        let supports_audio = form.supports_audio;
        let supports_rich_media = form.supports_rich_media;
        let reasoning_model = form.reasoning_model;
        // VL tip: when image input is on, runtime skips VL and sends base64 to
        // this model. Capture whether a VL preprocessor is already configured so
        // the success notice can tell the user how to switch back.
        let vl_configured = ctx
            .config
            .vision_preprocessor_provider
            .as_deref()
            .is_some_and(|k| !k.is_empty() && ctx.config.resolve_model(Some(k)).is_ok());
        let was_virtual_account = Self::is_virtual_account_row(&ctx.config, &account_id);
        let selection = if make_default {
            ConfigReloadSelection::FollowPersisted
        } else {
            ConfigReloadSelection::KeepCurrent
        };
        update_config_and_reload(
            ctx,
            renderer,
            selection,
            move |persisted| {
                if edit_id.is_none()
                    && !persisted.provider_accounts.contains_key(&account_id)
                    && !persisted.providers.contains_key(&account_id)
                {
                    if !was_virtual_account {
                        anyhow::bail!("provider account {account_id:?} changed; reopen /provider");
                    }
                    let preset = provider_preset::preset_or_compatible(&account_id);
                    persisted.provider_accounts.insert(
                        account_id.clone(),
                        ProviderAccountConfig {
                            provider: account_id.clone(),
                            protocol: None,
                            display_name: None,
                            api_key: None,
                            base_url: preset.default_base_url.map(str::to_string),
                            user_agent: None,
                            skip_tls_verify: false,
                            enterprise_url: None,
                            ephemeral: false,
                            compat: Default::default(),
                            ..Default::default()
                        },
                    );
                }

                let preset_id = persisted
                    .logical_accounts()
                    .get(&account_id)
                    .map(|account| account.provider.clone())
                    .unwrap_or_else(|| account_id.clone());
                let wire = provider_preset::preset_or_compatible(&preset_id)
                    .provider_type
                    .wire();
                let context_window = requested_window.unwrap_or_else(|| {
                    jeikcode_config::config::provider::default_context_window_for(wire)
                });

                let recommended_history = recommended_reasoning_history(reasoning_model);
                let history_include = if reasoning_history_touched {
                    reasoning_history_value
                } else {
                    recommended_history
                };
                let history_value = if history_include {
                    "include"
                } else {
                    "exclude"
                };
                let selected_endpoint = resolve_or_materialize_model_endpoint(
                    persisted,
                    &account_id,
                    selected_endpoint_choice.as_ref(),
                );
                let selection_id = if let Some(id) = &edit_id {
                    // Edit in place — new-schema model or legacy provider.
                    let grok = model_name.to_ascii_lowercase().contains("grok");
                    let gemini =
                        jeikcode_capabilities::provider::model_supports_thinking(&model_name);
                    let signed_thinking = grok || gemini;
                    if let Some(model) = persisted.models.get_mut(id) {
                        model.model = model_name.clone();
                        model.endpoint = selected_endpoint.clone();
                        if form.window_touched {
                            model.context_window = requested_window;
                        }
                        if max_tokens_touched {
                            model.max_tokens = requested_max_tokens;
                        }
                        model.supports_vision = Some(supports_vision);
                        model.reasoning_model = Some(signed_thinking || reasoning_model);
                        if !(signed_thinking || reasoning_model) {
                            model.reasoning_effort = None;
                            model.reasoning_history = None;
                        }
                        if signed_thinking || reasoning_model {
                            if model.reasoning_levels.as_ref().is_none_or(|l| l.is_empty()) {
                                model.reasoning_levels = recommended_reasoning_levels.clone();
                            }
                            model.reasoning_effort = Some(reasoning_effort_choice.clone());
                            model.reasoning_history = Some(history_value.to_string());
                        }
                    } else if let Some(provider) = persisted.providers.get_mut(id) {
                        provider.model = model_name.clone();
                        if form.window_touched {
                            provider.context_window = context_window;
                        }
                        if max_tokens_touched {
                            provider.max_tokens = requested_max_tokens;
                        }
                        provider.supports_vision = Some(supports_vision);
                        provider.reasoning_model = Some(signed_thinking || reasoning_model);
                        if !(signed_thinking || reasoning_model) {
                            provider.reasoning_effort = None;
                            provider.reasoning_history = None;
                        }
                        if signed_thinking || reasoning_model {
                            if provider
                                .reasoning_levels
                                .as_ref()
                                .is_none_or(|l| l.is_empty())
                            {
                                provider.reasoning_levels = recommended_reasoning_levels.clone();
                            }
                            provider.reasoning_effort = Some(reasoning_effort_choice.clone());
                            provider.reasoning_history = Some(history_value.to_string());
                        }
                    } else {
                        anyhow::bail!("model {id:?} changed; reopen /provider");
                    }
                    id.clone()
                } else {
                    // Make the selection-id key unique so a slash in the model
                    // name (or a repeat add) never silently overwrites a
                    // different model profile.
                    let base = format!("{account_id}/{model_name}");
                    let model_id = persisted.unique_selection_id(&base, None);
                    let grok = model_name.to_ascii_lowercase().contains("grok");
                    let gemini =
                        jeikcode_capabilities::provider::model_supports_thinking(&model_name);
                    let signed_thinking = grok || gemini;
                    let persist_reasoning = signed_thinking || reasoning_model;
                    persisted.models.insert(
                        model_id.clone(),
                        ModelProfileConfig {
                            account: account_id.clone(),
                            endpoint: selected_endpoint.clone(),
                            model: model_name.clone(),
                            display_name: None,
                            system_prompt: None,
                            context_window: requested_window,
                            max_tokens: requested_max_tokens,
                            capable_model: None,
                            thinking_type: None,
                            thinking_keep: None,
                            reasoning_history: persist_reasoning.then(|| history_value.to_string()),
                            reasoning_effort: persist_reasoning
                                .then(|| reasoning_effort_choice.clone()),
                            reasoning_levels: if persist_reasoning {
                                recommended_reasoning_levels.clone()
                            } else {
                                None
                            },
                            thinking_enabled: None,
                            thinking_budget: None,
                            compat: Default::default(),
                            pricing: None,
                            supports_vision: Some(supports_vision),
                            supports_video,
                            supports_audio,
                            supports_rich_media,
                            reasoning_model: Some(signed_thinking || reasoning_model),
                        },
                    );
                    model_id
                };

                // Deferred provider api_key entered here fills the account once
                // — all its models share it.
                if needs_key && !api_key.is_empty() {
                    if let Some(account) = persisted.provider_accounts.get_mut(&account_id) {
                        account.api_key = Some(api_key);
                    }
                }
                if make_default {
                    persisted.default_model = Some(selection_id.clone());
                }
                Ok(selection_id)
            },
            move |selection_id| {
                let mut notice = crate::i18n::t(crate::i18n::Msg::ProviderPanelModelSaved {
                    model: selection_id,
                })
                .into_owned();
                if supports_vision && vl_configured {
                    notice.push(' ');
                    notice.push_str(&crate::i18n::t(
                        crate::i18n::Msg::ProviderPanelImageDirectWhileVlSet,
                    ));
                }
                notice
            },
        )
        .is_some()
    }

    /// Delete the account (and its models) or a single model, then save.
    fn commit_delete(
        &self,
        id: &str,
        is_account: bool,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> bool {
        let active_selection = ctx.config.effective_model_selection();
        let deletes_active = if is_account {
            active_selection.as_deref().is_some_and(|selection| {
                ctx.config
                    .resolve_model(Some(selection))
                    .is_ok_and(|resolved| resolved.account_id == id)
            })
        } else {
            active_selection.as_deref() == Some(id)
        };
        let id = id.to_string();
        let selection = if deletes_active {
            ConfigReloadSelection::FollowPersisted
        } else {
            ConfigReloadSelection::KeepCurrent
        };
        let message_id = id.clone();
        update_config_and_reload(
            ctx,
            renderer,
            selection,
            move |persisted| {
                if is_account {
                    persisted.provider_accounts.remove(&id);
                    persisted.providers.remove(&id);
                    persisted.models.retain(|_, model| model.account != id);
                    persisted
                        .provider_endpoints
                        .retain(|_, endpoint| endpoint.account != id);
                } else {
                    persisted.models.remove(&id);
                    persisted.providers.remove(&id);
                }
                // Clear a now-dangling default (both the canonical
                // `default_model` and legacy `default_provider`).
                if persisted
                    .default_model
                    .as_deref()
                    .is_some_and(|default| persisted.resolve_model(Some(default)).is_err())
                {
                    persisted.default_model = None;
                }
                if persisted
                    .resolve_model(Some(&persisted.default_provider))
                    .is_err()
                {
                    persisted.default_provider.clear();
                }
                Ok(())
            },
            |_| {
                crate::i18n::t(crate::i18n::Msg::ProviderDeleted { name: &message_id }).into_owned()
            },
        )
        .is_some()
    }
}

impl Modal for ProviderPanel {
    fn handle_key(
        &mut self,
        code: KeyCode,
        mods: KeyModifiers,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        // ── Searchable select sub-view (OpenCode-style type-to-filter) ──
        if matches!(self.mode, Mode::Select { .. }) {
            let mut transition: Option<Mode> = None;
            if let Mode::Select { picker, target } = &mut self.mode {
                match code {
                    KeyCode::Esc => {
                        let owned = std::mem::replace(
                            target.as_mut(),
                            SelectTarget::AddProvider {
                                form: AddForm::new(),
                                opened_from_list: true,
                            },
                        );
                        transition = Some(match owned {
                            SelectTarget::AddProvider {
                                opened_from_list: true,
                                ..
                            } => Mode::List,
                            SelectTarget::AddProvider {
                                form,
                                opened_from_list: false,
                            } => Mode::Add(form),
                            SelectTarget::ModelAccount { form }
                            | SelectTarget::ModelEndpoint { form } => Mode::Model(form),
                        });
                    }
                    KeyCode::Up => picker.move_delta(-1),
                    KeyCode::Down => picker.move_delta(1),
                    KeyCode::PageUp => picker.move_page(-10),
                    KeyCode::PageDown => picker.move_page(10),
                    KeyCode::Home => picker.move_home(),
                    KeyCode::End => picker.move_end(),
                    KeyCode::Backspace => picker.pop_char(),
                    KeyCode::Char(c)
                        if crate::input::key_action::typable_char(code, mods) == Some(c) =>
                    {
                        picker.push_char(c);
                    }
                    KeyCode::Enter => {
                        if let Some(chosen_key) =
                            picker.selected_option().map(|option| option.key.clone())
                        {
                            let owned = std::mem::replace(
                                target.as_mut(),
                                SelectTarget::AddProvider {
                                    form: AddForm::new(),
                                    opened_from_list: true,
                                },
                            );
                            transition = Some(match owned {
                                SelectTarget::AddProvider {
                                    mut form,
                                    opened_from_list: _,
                                } => {
                                    form.select_provider_by_id(&chosen_key, &ctx.config);
                                    form.focus = FormField::Provider;
                                    Mode::Add(form)
                                }
                                SelectTarget::ModelAccount { mut form } => {
                                    if form.select_account_by_id(&chosen_key, &ctx.config) {
                                        form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                                    }
                                    Mode::Model(form)
                                }
                                SelectTarget::ModelEndpoint { mut form } => {
                                    form.endpoint_touched = true;
                                    form.select_endpoint_by_id(&chosen_key);
                                    form.last_spec = upstream_spec_for_account(
                                        &ctx.config,
                                        form.account_id(),
                                        form.selected_endpoint(),
                                        &form.api_key,
                                    );
                                    Mode::Model(form)
                                }
                            });
                        }
                    }
                    _ => {}
                }
            }
            if let Some(next_mode) = transition {
                self.mode = next_mode;
            }
            self.draw(buf, state, ctx, renderer);
            return Ok(ModalAction::Continue);
        }

        // ── Add form (multi-endpoint) ──
        if let Mode::Add(form) = &mut self.mode {
            let mut open_provider_picker: Option<String> = None;
            match code {
                KeyCode::Esc => {
                    self.mode = Mode::List;
                }
                code if crate::input::key_action::is_ctrl_letter(code, mods, 's') => {
                    let form = form.clone();
                    if let Some(account_id) = self.save_add(&form, ctx, renderer) {
                        self.show_models_for_account(&account_id);
                    } else {
                        self.mode = Mode::Add(form);
                    }
                }
                code if crate::input::key_action::is_ctrl_letter(code, mods, 'n') => {
                    let idx = append_endpoint_draft(&mut form.endpoints);
                    form.focus = FormField::EndpointUrl(idx);
                }
                code if is_delete_endpoint_shortcut(code, mods) => {
                    if let Some(idx) = focused_endpoint_index(form.focus) {
                        if let Some(next_idx) = remove_endpoint_draft(&mut form.endpoints, idx) {
                            form.focus = FormField::EndpointUrl(next_idx);
                        }
                    }
                }
                KeyCode::Tab => form.advance_focus(true),
                KeyCode::BackTab => form.advance_focus(false),
                KeyCode::Down => {
                    if let FormField::EndpointProtocol(idx) = form.focus {
                        form.cycle_endpoint_protocol(idx, true);
                    } else {
                        form.advance_focus(true);
                    }
                }
                KeyCode::Up => {
                    if let FormField::EndpointProtocol(idx) = form.focus {
                        form.cycle_endpoint_protocol(idx, false);
                    } else {
                        form.advance_focus(false);
                    }
                }
                KeyCode::Left => {
                    if let Some(next) = move_endpoint_column(form.focus, false) {
                        form.focus = next;
                    }
                }
                KeyCode::Right => {
                    if let Some(next) = move_endpoint_column(form.focus, true) {
                        form.focus = next;
                    }
                }
                KeyCode::Char(' ') => match form.focus {
                    FormField::Provider if form.providers.len() > 1 => {
                        open_provider_picker = Some(String::new());
                    }
                    FormField::EndpointFullUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.toggle_full_url();
                        }
                    }
                    FormField::EndpointProtocol(idx) => {
                        form.cycle_endpoint_protocol(idx, true);
                    }
                    FormField::Save => {
                        let form = form.clone();
                        if let Some(account_id) = self.save_add(&form, ctx, renderer) {
                            self.show_models_for_account(&account_id);
                        } else {
                            self.mode = Mode::Add(form);
                        }
                    }
                    FormField::Name => {
                        if form.name_auto_filled {
                            form.name.clear();
                        }
                        form.name.push(' ');
                        form.name_auto_filled = false;
                    }
                    FormField::ApiKey => form.api_key.push(' '),
                    FormField::EndpointUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.push_url_char(' ');
                        }
                    }
                    FormField::Provider => {}
                },
                KeyCode::Char(c) if form.focus == FormField::Provider => {
                    if form.providers.len() > 1
                        && crate::input::key_action::typable_char(code, mods) == Some(c)
                    {
                        open_provider_picker = Some(c.to_string());
                    }
                }
                KeyCode::Char(c)
                    if crate::input::key_action::typable_char(code, mods) == Some(c) =>
                {
                    match form.focus {
                        FormField::Name => {
                            if form.name_auto_filled {
                                form.name.clear();
                            }
                            form.name.push(c);
                            form.name_auto_filled = false;
                        }
                        FormField::ApiKey => form.api_key.push(c),
                        FormField::EndpointUrl(idx) => {
                            if let Some(ep) = form.endpoints.get_mut(idx) {
                                ep.push_url_char(c);
                            }
                        }
                        _ => {}
                    }
                }
                KeyCode::Backspace => match form.focus {
                    FormField::Name => {
                        form.name.pop();
                        if form.name.trim().is_empty() {
                            form.name_auto_filled = true;
                        } else {
                            form.name_auto_filled = false;
                        }
                    }
                    FormField::ApiKey => {
                        form.api_key.pop();
                    }
                    FormField::EndpointUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.pop_url_char();
                        }
                    }
                    _ => {}
                },
                KeyCode::Enter => match form.focus {
                    FormField::Provider if form.providers.len() > 1 => {
                        open_provider_picker = Some(String::new());
                    }
                    FormField::Save => {
                        let form = form.clone();
                        if let Some(account_id) = self.save_add(&form, ctx, renderer) {
                            self.show_models_for_account(&account_id);
                        } else {
                            self.mode = Mode::Add(form);
                        }
                    }
                    FormField::EndpointFullUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.toggle_full_url();
                        }
                    }
                    FormField::EndpointProtocol(_) => {
                        form.advance_focus(true);
                    }
                    _ => {
                        form.advance_focus(true);
                    }
                },
                _ => {}
            }
            if let Some(initial_query) = open_provider_picker {
                if let Mode::Add(form) = std::mem::replace(&mut self.mode, Mode::List) {
                    let current = Some(form.provider().id.to_string());
                    let items = provider_select_options(&form.providers);
                    let picker = SearchableSelect::new(
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelPickProviderTitle),
                        items,
                        current,
                        initial_query,
                    );
                    self.mode = Mode::Select {
                        picker,
                        target: Box::new(SelectTarget::AddProvider {
                            form,
                            opened_from_list: false,
                        }),
                    };
                }
            }
            self.draw(buf, state, ctx, renderer);
            return Ok(ModalAction::Continue);
        }

        // ── Edit provider (multi-endpoint) ──
        if let Mode::EditAccount(form) = &mut self.mode {
            match code {
                KeyCode::Esc => {
                    if self.close_on_model_exit {
                        return Ok(ModalAction::Close);
                    }
                    self.mode = Mode::List;
                }
                code if crate::input::key_action::is_ctrl_letter(code, mods, 's') => {
                    let form = form.clone();
                    if self.save_edit(&form, ctx, renderer) {
                        return Ok(ModalAction::Close);
                    }
                    self.mode = Mode::EditAccount(form);
                }
                code if crate::input::key_action::is_ctrl_letter(code, mods, 'n') => {
                    let idx = append_endpoint_draft(&mut form.endpoints);
                    form.focus = FormField::EndpointUrl(idx);
                }
                code if is_delete_endpoint_shortcut(code, mods) => {
                    if let Some(idx) = focused_endpoint_index(form.focus) {
                        if let Some(next_idx) = remove_endpoint_draft(&mut form.endpoints, idx) {
                            form.focus = FormField::EndpointUrl(next_idx);
                        }
                    }
                }
                KeyCode::Tab => form.advance_focus(true),
                KeyCode::BackTab => form.advance_focus(false),
                KeyCode::Down => {
                    if let FormField::EndpointProtocol(idx) = form.focus {
                        form.cycle_endpoint_protocol(idx, true);
                    } else {
                        form.advance_focus(true);
                    }
                }
                KeyCode::Up => {
                    if let FormField::EndpointProtocol(idx) = form.focus {
                        form.cycle_endpoint_protocol(idx, false);
                    } else {
                        form.advance_focus(false);
                    }
                }
                KeyCode::Left => {
                    if let Some(next) = move_endpoint_column(form.focus, false) {
                        form.focus = next;
                    }
                }
                KeyCode::Right => {
                    if let Some(next) = move_endpoint_column(form.focus, true) {
                        form.focus = next;
                    }
                }
                KeyCode::Char(' ') => match form.focus {
                    FormField::Name => form.name.push(' '),
                    FormField::EndpointFullUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.toggle_full_url();
                        }
                    }
                    FormField::EndpointProtocol(idx) => {
                        form.cycle_endpoint_protocol(idx, true);
                    }
                    FormField::Save => {
                        let form = form.clone();
                        if self.save_edit(&form, ctx, renderer) {
                            return Ok(ModalAction::Close);
                        }
                        self.mode = Mode::EditAccount(form);
                    }
                    FormField::ApiKey => form.api_key.push(' '),
                    FormField::EndpointUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.push_url_char(' ');
                        }
                    }
                    _ => {}
                },
                KeyCode::Char(c)
                    if crate::input::key_action::typable_char(code, mods) == Some(c) =>
                {
                    match form.focus {
                        FormField::Name => form.name.push(c),
                        FormField::ApiKey => form.api_key.push(c),
                        FormField::EndpointUrl(idx) => {
                            if let Some(ep) = form.endpoints.get_mut(idx) {
                                ep.push_url_char(c);
                            }
                        }
                        _ => {}
                    }
                }
                KeyCode::Backspace => match form.focus {
                    FormField::Name => {
                        form.name.pop();
                    }
                    FormField::ApiKey => {
                        form.api_key.pop();
                    }
                    FormField::EndpointUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.pop_url_char();
                        }
                    }
                    _ => {}
                },
                KeyCode::Enter => match form.focus {
                    FormField::Save => {
                        let form = form.clone();
                        if self.save_edit(&form, ctx, renderer) {
                            return Ok(ModalAction::Close);
                        }
                        self.mode = Mode::EditAccount(form);
                    }
                    FormField::EndpointFullUrl(idx) => {
                        if let Some(ep) = form.endpoints.get_mut(idx) {
                            ep.toggle_full_url();
                        }
                    }
                    FormField::EndpointProtocol(_) => {
                        form.advance_focus(true);
                    }
                    _ => {
                        form.advance_focus(true);
                    }
                },
                _ => {}
            }
            self.draw(buf, state, ctx, renderer);
            return Ok(ModalAction::Continue);
        }

        // ── Add / edit model ──
        if let Mode::Model(form) = &mut self.mode {
            let _ = form.apply_fetch_result();
            let mut open_picker: Option<(bool, String)> = None; // (is_endpoint, initial_query)
            match code {
                KeyCode::Esc => {
                    if self.close_on_model_exit {
                        return Ok(ModalAction::Close);
                    }
                    self.mode = Mode::List;
                }
                code if crate::input::key_action::is_ctrl_letter(code, mods, 's') => {
                    form.query_capabilities_for_current_model(false);
                    let form = form.clone();
                    if self.save_model(&form, ctx, renderer) {
                        return Ok(ModalAction::Close);
                    }
                    self.mode = Mode::Model(form);
                }
                KeyCode::Up if form.focus == ModelField::Model => {
                    let candidates = form.filtered_candidates();
                    if !candidates.is_empty() && form.candidate_idx > 0 {
                        form.candidate_idx -= 1;
                    } else {
                        form.advance_focus(false);
                    }
                }
                KeyCode::Down if form.focus == ModelField::Model => {
                    let candidates = form.filtered_candidates();
                    if !candidates.is_empty() && form.candidate_idx + 1 < candidates.len() {
                        form.candidate_idx += 1;
                    } else {
                        form.advance_focus(true);
                    }
                }
                KeyCode::Tab => {
                    let leaving_key = form.focus == ModelField::ApiKey;
                    if form.focus == ModelField::Model {
                        let _ = form.accept_highlighted_candidate();
                        form.select_recommended_endpoint(&ctx.config);
                        // Manual ids also prefill capabilities when leaving the
                        // field (WebUI parity).
                        form.query_capabilities_for_current_model(false);
                    }
                    form.advance_focus(true);
                    if form.focus == ModelField::Model {
                        if leaving_key {
                            // Key was just typed — always refetch with the new credential.
                            form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                        } else {
                            form.start_fetch_if_idle(&ctx.config, ctx.wake_tx.clone());
                        }
                    }
                }
                KeyCode::BackTab => form.advance_focus(false),
                KeyCode::Down => form.advance_focus(true),
                KeyCode::Up => form.advance_focus(false),
                KeyCode::Left if form.focus == ModelField::Account => {
                    if form.cycle_account(false, &ctx.config) {
                        form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                    }
                }
                KeyCode::Right if form.focus == ModelField::Account => {
                    if form.cycle_account(true, &ctx.config) {
                        form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                    }
                }
                KeyCode::Left if form.focus == ModelField::Endpoint => {
                    form.cycle_endpoint(false, &ctx.config);
                }
                KeyCode::Right if form.focus == ModelField::Endpoint => {
                    form.cycle_endpoint(true, &ctx.config);
                }
                KeyCode::Char(' ')
                    if form.focus == ModelField::Account && form.account_ids.len() > 1 =>
                {
                    open_picker = Some((false, String::new()));
                }
                KeyCode::Char(' ') if form.focus == ModelField::Endpoint => {
                    form.cycle_endpoint(true, &ctx.config);
                }
                KeyCode::Char(' ') if form.focus == ModelField::MakeDefault => {
                    form.make_default = !form.make_default;
                }
                KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                    if form.focus == ModelField::SupportsVision =>
                {
                    form.supports_vision = !form.supports_vision;
                    form.vision_touched = true;
                }
                KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                    if form.focus == ModelField::ReasoningModel =>
                {
                    form.reasoning_model = !form.reasoning_model;
                    form.reasoning_touched = true;
                    if !form.reasoning_model
                        && matches!(
                            form.focus,
                            ModelField::ReasoningHistory | ModelField::ReasoningEffort
                        )
                    {
                        form.focus = ModelField::ReasoningModel;
                    }
                }
                KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                    if form.focus == ModelField::ReasoningHistory =>
                {
                    form.reasoning_history = !form.reasoning_history;
                    form.reasoning_history_touched = true;
                }
                KeyCode::Char(' ') if form.focus == ModelField::ReasoningEffort => {
                    form.cycle_reasoning_effort(true);
                }
                KeyCode::Left if form.focus == ModelField::ReasoningEffort => {
                    form.cycle_reasoning_effort(false);
                }
                KeyCode::Right if form.focus == ModelField::ReasoningEffort => {
                    form.cycle_reasoning_effort(true);
                }
                KeyCode::Char(c) => match form.focus {
                    ModelField::Account
                        if form.account_ids.len() > 1
                            && crate::input::key_action::typable_char(code, mods) == Some(c) =>
                    {
                        open_picker = Some((false, c.to_string()));
                    }
                    ModelField::Endpoint
                        if form.endpoints.len() > 1
                            && crate::input::key_action::typable_char(code, mods) == Some(c) =>
                    {
                        open_picker = Some((true, c.to_string()));
                    }
                    ModelField::ApiKey => form.api_key.push(c),
                    ModelField::Model => {
                        form.model.push(c);
                        form.candidate_idx = 0;
                        form.clamp_candidate_idx();
                    }
                    ModelField::Window if c.is_ascii_digit() => {
                        form.window.push(c);
                        form.window_touched = true;
                    }
                    ModelField::MaxTokens if c.is_ascii_digit() => {
                        form.max_tokens.push(c);
                        form.max_tokens_touched = true;
                    }
                    _ => {}
                },
                KeyCode::Backspace => match form.focus {
                    ModelField::ApiKey => {
                        form.api_key.pop();
                    }
                    ModelField::Model => {
                        form.model.pop();
                        form.candidate_idx = 0;
                        form.clamp_candidate_idx();
                    }
                    ModelField::Window => {
                        form.window.pop();
                        form.window_touched = true;
                    }
                    ModelField::MaxTokens => {
                        form.max_tokens.pop();
                        form.max_tokens_touched = true;
                    }
                    _ => {}
                },
                KeyCode::Enter => {
                    if form.focus == ModelField::Account && form.account_ids.len() > 1 {
                        open_picker = Some((false, String::new()));
                    } else if form.focus == ModelField::Endpoint && form.endpoints.len() > 1 {
                        open_picker = Some((true, String::new()));
                    } else {
                        let is_last = form.fields().last().copied() == Some(form.focus);
                        if form.focus == ModelField::Model {
                            let _ = form.accept_highlighted_candidate();
                            form.select_recommended_endpoint(&ctx.config);
                            form.query_capabilities_for_current_model(false);
                        }
                        if is_last {
                            form.query_capabilities_for_current_model(false);
                            let form = form.clone();
                            if self.save_model(&form, ctx, renderer) {
                                return Ok(ModalAction::Close);
                            }
                            self.mode = Mode::Model(form);
                        } else {
                            // Enter behaves like Tab: selecting an upstream model
                            // jumps straight to the next field (context window).
                            form.advance_focus(true);
                        }
                    }
                }
                _ => {}
            }
            if let Some((is_endpoint, initial_query)) = open_picker {
                if let Mode::Model(form) = std::mem::replace(&mut self.mode, Mode::List) {
                    if is_endpoint {
                        let current = form
                            .endpoints
                            .get(form.endpoint_idx)
                            .map(|ep| ep.id.clone());
                        let items = endpoint_select_options(&form.endpoints);
                        let picker = SearchableSelect::new(
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelPickEndpointTitle),
                            items,
                            current,
                            initial_query,
                        );
                        self.mode = Mode::Select {
                            picker,
                            target: Box::new(SelectTarget::ModelEndpoint { form }),
                        };
                    } else {
                        let current = Some(form.account_id().to_string());
                        let items = account_select_options(&ctx.config, &form.account_ids);
                        let picker = SearchableSelect::new(
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelPickAccountTitle),
                            items,
                            current,
                            initial_query,
                        );
                        self.mode = Mode::Select {
                            picker,
                            target: Box::new(SelectTarget::ModelAccount { form }),
                        };
                    }
                }
            }
            self.draw(buf, state, ctx, renderer);
            return Ok(ModalAction::Continue);
        }

        // ── List mode (plugin-style: type filters, Ctrl+key acts) ──
        let len = self.current_len(&ctx.config);
        match code {
            // Esc closes the panel outright. Clearing a filter is done with
            // ←→ / Tab (which also switch tabs and reset both filters).
            KeyCode::Esc => return Ok(ModalAction::Close),
            // ← / → / Tab / Shift+Tab 在提供商与模型两页签间切换。
            KeyCode::Left => self.switch_tab(Tab::Accounts),
            KeyCode::Right => self.switch_tab(Tab::Models),
            KeyCode::Tab | KeyCode::BackTab => {
                let next = match self.tab {
                    Tab::Accounts => Tab::Models,
                    Tab::Models => Tab::Accounts,
                };
                self.switch_tab(next);
            }
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.pending_delete = None;
            }
            KeyCode::Down => {
                if self.selected + 1 < len {
                    self.selected += 1;
                }
                self.pending_delete = None;
            }
            // Ctrl+A: add. Letter keys are reserved for the search filter.
            code if is_add_shortcut(&code, mods) => {
                self.begin_add_for_current_tab(&ctx.config, ctx.wake_tx.clone());
            }
            // Ctrl+E: edit the selected row.
            code if crate::input::key_action::is_ctrl_letter(code, mods, 'e') => {
                self.pending_delete = None;
                if let Some(id) = self
                    .selected_id(&ctx.config)
                    .filter(|i| i != ADD_PROVIDER_ROW && i != ADD_MODEL_ROW)
                {
                    self.mode = match self.tab {
                        Tab::Accounts => Mode::EditAccount(Self::open_edit(&ctx.config, &id)),
                        Tab::Models => match ModelForm::new_edit(&ctx.config, &id) {
                            Some(mut f) => {
                                f.start_fetch(&ctx.config, ctx.wake_tx.clone());
                                Mode::Model(f)
                            }
                            None => Mode::List,
                        },
                    };
                }
            }
            // Ctrl+D twice: the first press arms the selected logical row; the
            // second deletes it without leaving the list for a confirmation UI.
            // Match Unix-raw `\u{4}` as well as CONTROL+'d' — otherwise Linux
            // arms nothing and the byte falls through into the search filter.
            code if crate::input::key_action::is_ctrl_letter(code, mods, 'd') => {
                if let Some(id) = self
                    .selected_id(&ctx.config)
                    .filter(|i| i != ADD_PROVIDER_ROW && i != ADD_MODEL_ROW)
                {
                    let is_account = self.tab == Tab::Accounts;
                    let is_virtual_preset =
                        is_account && Self::is_virtual_account_row(&ctx.config, &id);
                    // Unconfigured preset rows have no persisted object to delete.
                    if is_virtual_preset {
                        self.pending_delete = None;
                    } else if self.confirm_double_delete(&id, is_account)
                        && self.commit_delete(&id, is_account, ctx, renderer)
                    {
                        return Ok(ModalAction::Close);
                    }
                } else {
                    self.pending_delete = None;
                }
            }
            // Type to filter. Control bytes (raw Ctrl+letter) must not enter
            // the query — that used to focus-steal and disarm Ctrl+D×2.
            KeyCode::Char(c) if crate::input::key_action::typable_char(code, mods) == Some(c) => {
                self.query.push(c);
                self.selected = 0;
                self.pending_delete = None;
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.selected = 0;
                self.pending_delete = None;
            }
            KeyCode::Enter => {
                self.pending_delete = None;
                if let Some(id) = self.selected_id(&ctx.config) {
                    match self.tab {
                        // Set default + switch session.
                        Tab::Models if id == ADD_MODEL_ROW => {
                            self.begin_add_for_current_tab(&ctx.config, ctx.wake_tx.clone());
                        }
                        Tab::Models => {
                            if set_default_provider_and_reload(ctx, &id, renderer) {
                                return Ok(ModalAction::Close);
                            }
                        }
                        Tab::Accounts if id == ADD_PROVIDER_ROW => {
                            self.mode = open_add_account_mode();
                        }
                        // 选中已有提供商直接进入其参数（凭据与多端点）编辑界面；
                        // 选择模型统一走模型页或 `/model` 命令。
                        Tab::Accounts => {
                            self.mode = Mode::EditAccount(Self::open_edit(&ctx.config, &id));
                        }
                    }
                }
            }
            _ => self.pending_delete = None,
        }
        self.draw(buf, state, ctx, renderer);
        Ok(ModalAction::Continue)
    }

    fn draw(&self, _buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        let mut items: Vec<(String, String)> = Vec::new();
        let t0 = tab_chip(
            &crate::i18n::t(crate::i18n::Msg::ProviderPanelTabAccounts),
            self.tab == Tab::Accounts,
        );
        let t1 = tab_chip(
            &crate::i18n::t(crate::i18n::Msg::ProviderPanelTabModels),
            self.tab == Tab::Models,
        );
        items.push((format!("{t0}   {t1}"), String::new()));
        items.push((String::new(), String::new()));

        let mut selected = items.len(); // nothing highlighted by default
        let hint: String; // Assigned once per match arm below.
                          // Forms use the box-less `PluginInfo` layout; lists use the bordered search box.
        let mut kind = MenuKind::PluginInfo;
        let list_header_rows = LIST_HEADER_ROWS;
        let mut buf = String::new();

        match &self.mode {
            Mode::List => {
                kind = MenuKind::Plugin;
                buf = self.query.clone();
                items.push((self.query.clone(), String::new()));
                items.push((String::new(), String::new()));
                let cur = ctx.config.effective_model_selection().unwrap_or_default();
                let accounts = ctx.config.logical_accounts();
                let models = ctx.config.logical_models();
                let default_account = models.get(&cur).map(|m| m.account.clone());
                match self.tab {
                    Tab::Accounts => {
                        let ids = self.filtered_ids(&ctx.config);
                        let empty_description = if ids.is_empty() {
                            let msg = if self.query.trim().is_empty() {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelEmptyAccounts)
                            } else {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelNoMatchingAccounts)
                            };
                            msg.into_owned()
                        } else {
                            String::new()
                        };
                        // Leading "+ 添加自定义 provider" affordance placed at TOP (also Ctrl+A).
                        items.push((
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelAddProviderRow)
                                .into_owned(),
                            empty_description,
                        ));
                        for id in &ids {
                            let a = accounts.get(id);
                            let count = models.values().filter(|m| m.account == *id).count();
                            let ep_count = ctx
                                .config
                                .provider_endpoints
                                .values()
                                .filter(|ep| ep.account == *id)
                                .count();
                            let desc = if count == 0 && ep_count <= 1 {
                                String::new()
                            } else {
                                let vendor = a.map(|a| a.provider.clone()).unwrap_or_default();
                                let mark = if default_account.as_deref() == Some(id) {
                                    format!(
                                        "  [{}]",
                                        crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultBadge)
                                    )
                                } else {
                                    String::new()
                                };
                                let mut parts = vec![vendor];
                                if ep_count > 1 {
                                    parts.push(
                                        crate::i18n::t(
                                            crate::i18n::Msg::ProviderPanelEndpointCount {
                                                count: ep_count,
                                            },
                                        )
                                        .into_owned(),
                                    );
                                }
                                if count > 0 {
                                    parts.push(
                                        crate::i18n::t(crate::i18n::Msg::ProviderPanelModelCount {
                                            count,
                                        })
                                        .into_owned(),
                                    );
                                }
                                format!("{}{mark}", parts.join(" · "))
                            };
                            items.push((Self::account_label(&ctx.config, id), desc));
                        }
                        hint = crate::i18n::t(crate::i18n::Msg::ProviderPanelAccountsHint)
                            .into_owned();
                    }
                    Tab::Models => {
                        let ids = self.filtered_ids(&ctx.config);
                        let empty_description = if ids.is_empty() {
                            let msg = if self.query.trim().is_empty() {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelEmptyModels)
                            } else {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelNoMatchingModels)
                            };
                            msg.into_owned()
                        } else {
                            String::new()
                        };
                        for id in &ids {
                            let m = models.get(id);
                            let mark = if *id == cur {
                                format!(
                                    "  ● [{}]",
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultBadge)
                                )
                            } else {
                                String::new()
                            };
                            let desc = m
                                .map(|m| {
                                    let name = m.display_name.as_deref().unwrap_or(&m.model);
                                    let proto = m
                                        .endpoint
                                        .as_deref()
                                        .and_then(|ep_id| ctx.config.provider_endpoints.get(ep_id))
                                        .map(|ep| protocol_short_label(&ep.protocol))
                                        .or_else(|| {
                                            ctx.config
                                                .resolve_account_endpoint(&m.account, None)
                                                .ok()
                                                .map(|ep| protocol_short_label(&ep.protocol))
                                        });
                                    match proto {
                                        Some(proto) => {
                                            format!("{} · {name} · {proto}{mark}", m.account)
                                        }
                                        None => format!("{} · {name}{mark}", m.account),
                                    }
                                })
                                .unwrap_or_default();
                            items.push((id.clone(), desc));
                        }
                        items.push((
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelAddModelRow).into_owned(),
                            empty_description,
                        ));
                        hint = if let Some(acct) = &self.account_filter {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelFilteredModelsHint {
                                account: acct,
                            })
                            .into_owned()
                        } else {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelModelsHint).into_owned()
                        };
                    }
                }
                // List rows begin at LIST_HEADER_ROWS (tab bar, blank, search
                // box, blank).
                if self.current_len(&ctx.config) > 0 {
                    selected =
                        (self.selected + list_header_rows).min(items.len().saturating_sub(1));
                }
            }
            Mode::Select { picker, .. } => {
                // 使用独立的搜索选择视图（复用 `MenuKind::ProviderEndpoints` 紧凑搜索框与分页）。
                items.clear();
                kind = MenuKind::ProviderEndpoints;
                buf = picker.query.clone();
                items.push((picker.title.clone(), String::new()));
                items.push((picker.query.clone(), String::new()));
                let filtered = picker.filtered_indices();
                if filtered.is_empty() {
                    items.push((
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelNoMatches).into_owned(),
                        String::new(),
                    ));
                    selected = 1;
                } else {
                    for &idx in filtered {
                        let option = &picker.items[idx];
                        items.push((option.title.clone(), option.desc.clone()));
                    }
                    selected = 2 + picker.selected;
                }
                hint = crate::i18n::t(crate::i18n::Msg::ProviderPanelSelectHint).into_owned();
            }
            Mode::Add(form) => {
                let field_row = |label: &str, value: String, focused: bool| {
                    let marker = if focused { "▸ " } else { "  " };
                    (format!("{marker}{label}: {value}"), String::new())
                };
                items.push((
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelAddTitle).into_owned(),
                    String::new(),
                ));
                items.push((String::new(), String::new()));
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldProvider),
                    if form.providers.len() > 1 {
                        format!(
                            "{}  {}",
                            if form.provider().id == "custom" {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider)
                                    .into_owned()
                            } else {
                                form.provider().display_name.to_string()
                            },
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelEnterSearch)
                        )
                    } else if form.provider().id == "custom" {
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider).into_owned()
                    } else {
                        form.provider().display_name.to_string()
                    },
                    form.focus == FormField::Provider,
                ));
                let name = if form.name.is_empty() {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelRequired).into_owned()
                } else {
                    form.name.clone()
                };
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldName),
                    name,
                    form.focus == FormField::Name,
                ));
                render_endpoint_draft_rows(&mut items, &form.endpoints, form.focus);
                let masked = "•".repeat(form.api_key.chars().count());
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldApiKey),
                    masked,
                    form.focus == FormField::ApiKey,
                ));
                items.push((String::new(), String::new()));
                let save_marker = if form.focus == FormField::Save {
                    "▸ "
                } else {
                    "  "
                };
                items.push((
                    format!(
                        "{save_marker}[{}]",
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelSaveButton)
                    ),
                    String::new(),
                ));
                hint = crate::i18n::t(crate::i18n::Msg::ProviderPanelAddAccountHint).into_owned();
            }
            Mode::EditAccount(form) => {
                let field_row = |label: &str, value: String, focused: bool| {
                    let marker = if focused { "▸ " } else { "  " };
                    (format!("{marker}{label}: {value}"), String::new())
                };
                items.push((
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelEditAccountTitle {
                        account: &form.id,
                    })
                    .into_owned(),
                    String::new(),
                ));
                items.push((String::new(), String::new()));
                let name = if form.name.is_empty() {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelRequired).into_owned()
                } else {
                    form.name.clone()
                };
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldName),
                    name,
                    form.focus == FormField::Name,
                ));
                render_endpoint_draft_rows(&mut items, &form.endpoints, form.focus);
                if !form.vendor_locked {
                    let masked = "•".repeat(form.api_key.chars().count());
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldApiKey),
                        format!(
                            "{masked}   ({})",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelKeepOriginal)
                        ),
                        form.focus == FormField::ApiKey,
                    ));
                }
                items.push((String::new(), String::new()));
                let save_marker = if form.focus == FormField::Save {
                    "▸ "
                } else {
                    "  "
                };
                items.push((
                    format!(
                        "{save_marker}[{}]",
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelSaveButton)
                    ),
                    String::new(),
                ));
                hint = if form.protocol_locked {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelEditAccountLockedHint)
                        .into_owned()
                } else {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelEditAccountHint).into_owned()
                };
            }
            Mode::Model(form) => {
                let field_row = |label: &str, value: String, focused: bool| {
                    let marker = if focused { "▸ " } else { "  " };
                    (format!("{marker}{label}: {value}"), String::new())
                };
                let title = if form.edit_id.is_some() {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelEditModelTitle)
                } else {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelAddModelTitle)
                };
                items.push((title.into_owned(), String::new()));
                items.push((String::new(), String::new()));
                if form.edit_id.is_some() {
                    // Account locked on edit — show it, not editable.
                    items.push((
                        format!(
                            "  {}: {}",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldAccount),
                            form.account_id()
                        ),
                        String::new(),
                    ));
                } else {
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldAccount),
                        if form.account_ids.len() > 1 {
                            format!(
                                "‹ {} ›  {}",
                                form.account_id(),
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelEnterSearch)
                            )
                        } else {
                            form.account_id().to_string()
                        },
                        form.focus == ModelField::Account,
                    ));
                    // This provider has no api_key yet — collect it once here.
                    if form.account_needs_key() {
                        let masked = "•".repeat(form.api_key.chars().count());
                        let unconfigured =
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelAccountNeedsKeyHint);
                        items.push(field_row(
                            &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldApiKey),
                            format!("{masked}   {unconfigured}"),
                            form.focus == ModelField::ApiKey,
                        ));
                    }
                }
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldEndpoint),
                    if form.endpoints.len() > 1 {
                        format!(
                            "‹ {} ›  {}",
                            form.endpoint_label(),
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelEnterSearch)
                        )
                    } else {
                        form.endpoint_label()
                    },
                    form.focus == ModelField::Endpoint,
                ));
                let model_display = if form.model.is_empty() {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelModelPlaceholder).into_owned()
                } else {
                    form.model.clone()
                };
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldModel),
                    model_display,
                    form.focus == ModelField::Model,
                ));
                let (start, window, total) = form.visible_candidates();
                if total > 0 {
                    let highlight = form.candidate_idx.min(total - 1);
                    let list_label =
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamListLabel);
                    let header_title = match form.fetch_status.as_deref() {
                        Some(status) if !status.trim().is_empty() => {
                            format!("{list_label} · {}", status.trim())
                        }
                        _ => list_label.into_owned(),
                    };
                    let count_hint = if total > window.len() {
                        format!(
                            "  {}/{total}  {}",
                            highlight + 1,
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamPickHint)
                        )
                    } else {
                        format!(
                            "  {}",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamPickHint)
                        )
                    };
                    items.push((format!("    [{header_title}]{count_hint}"), String::new()));
                    for (i, s) in window.iter().enumerate() {
                        let abs = start + i;
                        let marker = if abs == highlight { "▸ " } else { "  " };
                        items.push((format!("      {marker}{s}"), String::new()));
                    }
                } else if let Some(status) = &form.fetch_status {
                    items.push((format!("    {status}"), String::new()));
                }
                let editing = form.edit_id.is_some();
                let capabilities = form.capabilities.as_ref();
                let win = capabilities.map_or_else(
                    || {
                        if form.window.trim().is_empty() {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelModelPlaceholder)
                                .into_owned()
                        } else {
                            form.window.clone()
                        }
                    },
                    |capabilities| {
                        capability_number_label(&form.window, capabilities.context_window, editing)
                    },
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldWindow),
                    win,
                    form.focus == ModelField::Window,
                ));
                let max_tokens = capabilities.map_or_else(
                    || {
                        if form.max_tokens.trim().is_empty() {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelModelPlaceholder)
                                .into_owned()
                        } else {
                            form.max_tokens.clone()
                        }
                    },
                    |capabilities| {
                        capability_number_label(
                            &form.max_tokens,
                            capabilities.max_output_tokens,
                            editing,
                        )
                    },
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldMaxTokens),
                    max_tokens,
                    form.focus == ModelField::MaxTokens,
                ));
                let vision = capability_bool_label(
                    form.supports_vision,
                    capabilities.and_then(|c| c.supports_vision),
                    editing,
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldSupportsVision),
                    vision,
                    form.focus == ModelField::SupportsVision,
                ));
                let reasoning = capability_bool_label(
                    form.reasoning_model,
                    capabilities.and_then(|c| c.reasoning_model),
                    editing,
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldReasoningModel),
                    reasoning,
                    form.focus == ModelField::ReasoningModel,
                ));
                if form.reasoning_model {
                    let history_value = if form.reasoning_history_touched {
                        form.reasoning_history
                    } else {
                        recommended_reasoning_history(form.reasoning_model)
                    };
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldReasoningHistory),
                        checkbox_glyph(history_value).to_string(),
                        form.focus == ModelField::ReasoningHistory,
                    ));
                    let effort_value = form.effective_reasoning_effort();
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldReasoningEffort),
                        format!("‹ {effort_value} ›"),
                        form.focus == ModelField::ReasoningEffort,
                    ));
                }
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldMakeDefault),
                    checkbox_glyph(form.make_default).to_string(),
                    form.focus == ModelField::MakeDefault,
                ));
                hint = crate::i18n::t(crate::i18n::Msg::ProviderPanelModelFormHint).into_owned();
            }
        }

        items.push((format!("— {hint} —"), String::new()));

        let payload = MenuPayload {
            items,
            selected,
            kind,
        };
        let cursor_byte = buf.len();
        renderer.render(UiLine::InputPrompt {
            buf,
            cursor_byte,
            menu: Some(payload),
            status: build_status(state, ctx),
            attachments: Vec::new(),
        });
        renderer.flush();
    }

    fn handle_paste(
        &mut self,
        text: &str,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        self.apply_paste_text(text);
        if let Mode::Model(form) = &mut self.mode {
            if form.focus == ModelField::ApiKey && !form.api_key.trim().is_empty() {
                form.start_fetch(&ctx.config, ctx.wake_tx.clone());
            }
        }
        self.draw(buf, state, ctx, renderer);
        Ok(ModalAction::Continue)
    }

    fn poll_background(&mut self) -> bool {
        match &mut self.mode {
            Mode::Model(form) => form.apply_fetch_result(),
            _ => false,
        }
    }
}

fn render_endpoint_draft_rows(
    items: &mut Vec<(String, String)>,
    endpoints: &[EndpointDraft],
    focus: FormField,
) {
    let custom_label = crate::i18n::t(crate::i18n::Msg::ProviderPanelEndpointFullUrl);
    let base_url_label = crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldBaseUrl);
    let numbered = endpoints.len() > 1;
    for (idx, ep) in endpoints.iter().enumerate() {
        let url_focused = focus == FormField::EndpointUrl(idx);
        let full_focused = focus == FormField::EndpointFullUrl(idx);
        let proto_focused = focus == FormField::EndpointProtocol(idx);
        let row_focused = url_focused || full_focused || proto_focused;
        let marker = if row_focused { "▸ " } else { "  " };
        let label = if numbered {
            format!("{base_url_label}{}", idx + 1)
        } else {
            base_url_label.to_string()
        };
        let url_display = if ep.base_url.is_empty() {
            "—".to_string()
        } else {
            ep.base_url.clone()
        };
        let url_text = if url_focused {
            format!("[{url_display}]")
        } else {
            url_display
        };
        let check = checkbox_glyph(ep.full_url);
        let full_text = if full_focused {
            format!(">{check} {custom_label}<")
        } else {
            format!("{check} {custom_label}")
        };
        let proto_name = protocol_short_label(ep.protocol().id);
        let proto_text = if proto_focused {
            format!("[{proto_name}] ↕")
        } else {
            proto_name.to_string()
        };
        items.push((
            format!("{marker}{label}: {url_text}   {full_text}   {proto_text}"),
            String::new(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_labels_use_the_custom_base_url() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "custom" } },
            "provider_endpoints": {
                "internal-id": {
                    "account": "acc",
                    "protocol": "chat-completions",
                    "base_url": "https://relay.example.test/v1"
                }
            }
        }))
        .unwrap();
        assert_eq!(
            endpoint_label(&cfg, "internal-id"),
            "https://relay.example.test/v1"
        );
    }

    #[test]
    fn add_shortcut_accepts_terminal_ctrl_a_variants() {
        assert!(is_add_shortcut(&KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(is_add_shortcut(&KeyCode::Char('A'), KeyModifiers::CONTROL));
        assert!(is_add_shortcut(&KeyCode::Char('\u{1}'), KeyModifiers::NONE));
        assert!(!is_add_shortcut(&KeyCode::Char('a'), KeyModifiers::NONE));
    }

    #[test]
    fn delete_and_edit_shortcuts_accept_unix_raw_ctrl_bytes() {
        use crate::input::key_action::is_ctrl_letter;
        assert!(is_ctrl_letter(
            KeyCode::Char('\u{4}'),
            KeyModifiers::NONE,
            'd'
        ));
        assert!(is_ctrl_letter(
            KeyCode::Char('D'),
            KeyModifiers::CONTROL,
            'd'
        ));
        assert!(is_ctrl_letter(
            KeyCode::Char('\u{5}'),
            KeyModifiers::NONE,
            'e'
        ));
        assert!(!is_ctrl_letter(
            KeyCode::Char('\u{4}'),
            KeyModifiers::NONE,
            'e'
        ));
    }

    #[test]
    fn both_provider_tabs_expose_a_selectable_add_row() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": { "acc/chat": { "account": "acc", "model": "chat", "context_window": 8000 } }
        }))
        .unwrap();
        let mut panel = ProviderPanel::open();

        let account_rows = panel.filtered_ids(&cfg).len();
        assert_eq!(panel.current_len(&cfg), account_rows + 1);
        panel.selected = 0;
        assert_eq!(panel.selected_id(&cfg).as_deref(), Some(ADD_PROVIDER_ROW));

        panel.tab = Tab::Models;
        panel.selected = panel.filtered_ids(&cfg).len();
        assert_eq!(panel.current_len(&cfg), 2);
        assert_eq!(panel.selected_id(&cfg).as_deref(), Some(ADD_MODEL_ROW));

        panel.query = "no-match".into();
        panel.selected = 0;
        assert_eq!(panel.current_len(&cfg), 1);
        assert_eq!(panel.selected_id(&cfg).as_deref(), Some(ADD_MODEL_ROW));
    }

    #[test]
    fn model_add_row_opens_the_model_form_for_the_drilled_in_account() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "deepseek" } }
        }))
        .unwrap();
        let mut panel = ProviderPanel::open();
        panel.tab = Tab::Models;
        panel.account_filter = Some("acc".into());

        let (wake_tx, _wake_rx) = tokio::sync::mpsc::channel(1);
        panel.begin_add_for_current_tab(&cfg, wake_tx);

        let Mode::Model(form) = &panel.mode else {
            panic!("model add row should open the model form");
        };
        assert_eq!(form.account_id(), "acc");
        // No api_key on the account → land on the key field first.
        assert_eq!(form.focus, ModelField::ApiKey);
    }

    #[test]
    fn add_model_form_focuses_model_when_account_already_has_a_key() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "sk-test" } }
        }))
        .unwrap();
        let form = ModelForm::new_add(&cfg, None).unwrap();
        assert_eq!(form.focus, ModelField::Model);
    }

    #[test]
    fn apply_fetch_result_fills_candidates_without_stealing_provider_focus() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoints: Vec::new(),
            endpoint_idx: 0,
            endpoint_touched: false,
            last_routed_model: String::new(),
            api_key: String::new(),
            model: String::new(),
            window: String::new(),
            max_tokens: String::new(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: false,
            reasoning_effort_touched: false,
            supports_vision: false,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: false,
            reasoning_history: false,
            reasoning_effort: String::new(),
            reasoning_levels: None,
            make_default: true,
            focus: ModelField::Account,
            edit_id: None,
            candidates: Vec::new(),
            candidate_idx: 0,
            fetch_status: None,
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        *form.fetch_rx.lock().unwrap() = Some(rx);
        tx.send(Ok(vec![
            MergedUpstreamModel {
                model: UpstreamModel {
                    id: "grok-4.6".into(),
                    name: None,
                    context_window: None,
                    max_output_tokens: None,
                    input_modalities: None,
                    output_modalities: None,
                    reasoning_levels: None,
                    reasoning_model: None,
                    supported_endpoints: None,
                    recommended_endpoint: None,
                },
                routes: Vec::new(),
            },
            MergedUpstreamModel {
                model: UpstreamModel {
                    id: "grok-4.5".into(),
                    name: None,
                    context_window: None,
                    max_output_tokens: None,
                    input_modalities: None,
                    output_modalities: None,
                    reasoning_levels: None,
                    reasoning_model: None,
                    supported_endpoints: None,
                    recommended_endpoint: None,
                },
                routes: Vec::new(),
            },
        ]))
        .unwrap();
        assert!(form.apply_fetch_result());
        assert_eq!(form.candidates, vec!["grok-4.6", "grok-4.5"]);
        // 左右切换提供商浏览时，后台拉取完成后不强行抢走提供商焦点。
        assert_eq!(form.focus, ModelField::Account);
        assert!(form.fetch_status.as_deref().unwrap().contains("2"));
    }

    #[test]
    fn apply_fetch_result_failure_keeps_list_empty_and_shows_error() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoints: Vec::new(),
            endpoint_idx: 0,
            endpoint_touched: false,
            last_routed_model: String::new(),
            api_key: String::new(),
            model: String::new(),
            window: String::new(),
            max_tokens: String::new(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: false,
            reasoning_effort_touched: false,
            supports_vision: false,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: false,
            reasoning_history: false,
            reasoning_effort: String::new(),
            reasoning_levels: None,
            make_default: true,
            focus: ModelField::Model,
            edit_id: None,
            candidates: vec!["stale".into()],
            candidate_idx: 0,
            fetch_status: None,
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        *form.fetch_rx.lock().unwrap() = Some(rx);
        tx.send(Err("HTTP 401".into())).unwrap();
        assert!(form.apply_fetch_result());
        assert!(form.candidates.is_empty());
        assert!(form.fetch_status.as_deref().unwrap().contains("401"));
    }

    #[test]
    fn visible_candidates_window_follows_the_highlight() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoints: Vec::new(),
            endpoint_idx: 0,
            endpoint_touched: false,
            last_routed_model: String::new(),
            api_key: String::new(),
            model: String::new(),
            window: String::new(),
            max_tokens: String::new(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: false,
            reasoning_effort_touched: false,
            supports_vision: false,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: false,
            reasoning_history: false,
            reasoning_effort: String::new(),
            reasoning_levels: None,
            make_default: false,
            focus: ModelField::Model,
            edit_id: None,
            candidates: (0..20).map(|i| format!("m{i:02}")).collect(),
            candidate_idx: 15,
            fetch_status: None,
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        let (start, view, total) = form.visible_candidates();
        assert_eq!(total, 20);
        assert_eq!(view.len(), 10);
        assert!(view.contains(&"m15"));
        assert!(start <= 15 && start + view.len() > 15);
        form.model = "m1".into();
        form.candidate_idx = 0;
        let (_, filtered, n) = form.visible_candidates();
        assert!(n < 20);
        assert!(filtered.iter().all(|s| s.contains("m1")));
    }

    #[test]
    fn model_id_filters_the_upstream_candidate_list_as_you_type() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoints: Vec::new(),
            endpoint_idx: 0,
            endpoint_touched: false,
            last_routed_model: String::new(),
            api_key: String::new(),
            model: "grok-4".into(),
            window: String::new(),
            max_tokens: String::new(),
            window_touched: false,
            max_tokens_touched: false,
            vision_touched: false,
            reasoning_touched: false,
            reasoning_history_touched: false,
            reasoning_effort_touched: false,
            supports_vision: false,
            supports_video: None,
            supports_audio: None,
            supports_rich_media: None,
            reasoning_model: false,
            reasoning_history: false,
            reasoning_effort: String::new(),
            reasoning_levels: None,
            make_default: false,
            focus: ModelField::Model,
            edit_id: None,
            candidates: vec!["grok-4.5".into(), "grok-4.6".into(), "gpt-4o".into()],
            candidate_idx: 0,
            fetch_status: None,
            candidate_models: Vec::new(),
            candidate_routes: HashMap::new(),
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        let filtered: Vec<&str> = form.filtered_candidates();
        assert_eq!(filtered, vec!["grok-4.5", "grok-4.6"]);
        form.candidate_idx = 1;
        assert!(form.accept_highlighted_candidate());
        assert_eq!(form.model, "grok-4.6");
        assert!(!form.accept_highlighted_candidate());
    }

    #[test]
    fn add_form_supports_multi_endpoints_and_lossless_protocol_switching() {
        let mut f = AddForm::new();
        assert_eq!(f.focus, FormField::Provider);
        assert_eq!(
            f.fields(),
            vec![
                FormField::Provider,
                FormField::Name,
                FormField::EndpointUrl(0),
                FormField::ApiKey,
                FormField::Save,
            ]
        );
        assert_eq!(f.endpoints.len(), 1);
        assert!(f.endpoints[0].base_url.is_empty());
        assert_eq!(f.endpoints[0].protocol().id, "chat-completions");
        f.cycle_endpoint_protocol(0, true);
        assert_eq!(f.endpoints[0].protocol().id, "responses");
        f.cycle_endpoint_protocol(0, true);
        assert_eq!(f.endpoints[0].protocol().id, "anthropic");
        f.cycle_endpoint_protocol(0, true);
        assert_eq!(f.endpoints[0].protocol().id, "gemini");
        f.cycle_endpoint_protocol(0, true);
        assert_eq!(f.endpoints[0].protocol().id, "chat-completions");

        // 自定义 URL 切到 Gemini 时 `/v1` 自动改写为 `/v1beta`，切回其他协议时无损还原。
        f.endpoints[0].base_url = "http://127.0.0.1:3425/v1".into();
        f.cycle_endpoint_protocol(0, false);
        assert_eq!(f.endpoints[0].protocol().id, "gemini");
        assert_eq!(f.endpoints[0].base_url, "http://127.0.0.1:3425/v1beta");
        f.cycle_endpoint_protocol(0, true);
        assert_eq!(f.endpoints[0].protocol().id, "chat-completions");
        assert_eq!(f.endpoints[0].base_url, "http://127.0.0.1:3425/v1");

        // 勾选自定义完整 URL (`full_url`) 时，切换协议绝不改写地址。
        f.endpoints[0].base_url = "http://127.0.0.1:3425/v1".into();
        f.endpoints[0].toggle_full_url();
        f.cycle_endpoint_protocol(0, false);
        assert_eq!(f.endpoints[0].protocol().id, "gemini");
        assert_eq!(f.endpoints[0].base_url, "http://127.0.0.1:3425/v1");
        assert_eq!(f.endpoints[0].effective_url(), "http://127.0.0.1:3425/v1");

        // OpenCode Go 展开全部 4 条预设端点，切换协议时精准切换到目标预设地址且可来回还原。
        let empty_cfg = Config::default();
        let mut og = AddForm::new();
        assert!(og.select_provider_by_id("opencode-go", &empty_cfg));
        assert_eq!(og.name, "opencode-go");
        assert_eq!(og.endpoints.len(), 4);
        assert_eq!(
            og.endpoints[0].base_url,
            "https://opencode.ai/inference/go/openai/v1"
        );
        assert_eq!(
            og.endpoints[3].base_url,
            "https://opencode.ai/inference/go/google/v1beta"
        );
        og.cycle_endpoint_protocol(0, false);
        assert_eq!(og.endpoints[0].protocol().id, "gemini");
        assert_eq!(
            og.endpoints[0].base_url,
            "https://opencode.ai/inference/go/google/v1beta"
        );
        og.cycle_endpoint_protocol(0, false);
        assert_eq!(og.endpoints[0].protocol().id, "anthropic");
        assert_eq!(
            og.endpoints[0].base_url,
            "https://opencode.ai/inference/go/anthropic/v1"
        );
        og.cycle_endpoint_protocol(0, true);
        og.cycle_endpoint_protocol(0, true);
        assert_eq!(og.endpoints[0].protocol().id, "chat-completions");
        assert_eq!(
            og.endpoints[0].base_url,
            "https://opencode.ai/inference/go/openai/v1"
        );

        let mut cmd = AddForm::new();
        while cmd.provider().id != "command-code" {
            cmd.cycle_provider(true, &empty_cfg);
        }
        cmd.endpoints[0].base_url = "https://relay.example/v1".into();
        let endpoints = cmd.setup_endpoints("cmd");
        assert_eq!(endpoints.len(), 3);
        assert_eq!(endpoints[0].protocol, "chat-completions");
        assert_eq!(endpoints[1].protocol, "responses");
        assert_eq!(endpoints[2].protocol, "anthropic");
        assert_eq!(endpoints[0].base_url, "https://relay.example/v1");
        assert_eq!(
            endpoints[1].base_url,
            "https://api.commandcode.ai/provider/v1"
        );
        assert_eq!(
            endpoints[2].base_url,
            "https://api.commandcode.ai/provider/v1"
        );

        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "local": { "provider": "chat-completions", "base_url": "http://127.0.0.1:3425" }
            }
        }))
        .unwrap();
        let mut edit = ProviderPanel::open_edit(&cfg, "local");
        edit.cycle_endpoint_protocol(0, false);
        assert_eq!(edit.endpoints[0].protocol().id, "gemini");
        assert_eq!(edit.endpoints[0].base_url, "http://127.0.0.1:3425/v1beta");
        ProviderPanel::apply_account_edit(&edit, &mut cfg).unwrap();
        assert_eq!(
            cfg.provider_accounts["local"].base_url.as_deref(),
            Some("http://127.0.0.1:3425/v1beta")
        );

        // 自定义版本后缀（如 `/v3`）切换为 Gemini 时保持原样，不追加 `/v1beta`。
        let mut custom = AddForm::new();
        custom.endpoints[0].base_url = "http://127.0.0.1:3425/v3".into();
        custom.cycle_endpoint_protocol(0, false);
        assert_eq!(custom.endpoints[0].protocol().id, "gemini");
        assert_eq!(custom.endpoints[0].base_url, "http://127.0.0.1:3425/v3");
    }

    #[test]
    fn edit_form_manages_multiple_endpoints_and_blocks_removing_referenced_one() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "og": {
                    "provider": "opencode-go",
                    "default_endpoint": "og-default",
                    "protocol": "chat-completions",
                    "base_url": "https://opencode.ai/inference/go/openai/v1"
                }
            },
            "provider_endpoints": {
                "og-default": {
                    "account": "og",
                    "protocol": "chat-completions",
                    "base_url": "https://opencode.ai/inference/go/openai/v1"
                },
                "og-gemini": {
                    "account": "og",
                    "protocol": "gemini",
                    "base_url": "https://opencode.ai/inference/go/google/v1beta"
                }
            },
            "models": {
                "og/gemini-2.5-pro": {
                    "account": "og",
                    "endpoint": "og-gemini",
                    "model": "gemini-2.5-pro"
                }
            }
        }))
        .unwrap();

        let mut edit = ProviderPanel::open_edit(&cfg, "og");
        assert_eq!(edit.endpoints.len(), 2);
        // 尝试删除被模型引用的 og-gemini 应报错且不修改原配置。
        edit.endpoints
            .retain(|ep| ep.endpoint_id.as_deref() != Some("og-gemini"));
        assert!(ProviderPanel::apply_account_edit(&edit, &mut cfg).is_err());
        assert!(cfg.provider_endpoints.contains_key("og-gemini"));

        // 保留原有端点并新增一条 Anthropic 端点应正常落盘。
        let mut edit2 = ProviderPanel::open_edit(&cfg, "og");
        let new_idx = append_endpoint_draft(&mut edit2.endpoints);
        edit2.endpoints[new_idx].protocol_idx = protocol_idx("anthropic");
        edit2.endpoints[new_idx].base_url = "https://opencode.ai/inference/go/anthropic/v1".into();
        edit2.endpoints[new_idx].full_url = true;
        ProviderPanel::apply_account_edit(&edit2, &mut cfg).unwrap();
        assert_eq!(cfg.provider_endpoints.len(), 3);
        assert!(cfg
            .provider_endpoints
            .values()
            .any(|ep| ep.protocol == "anthropic" && ep.compat.full_url == Some(true)));
    }

    #[test]
    fn sanitize_account_name_makes_toml_safe_ids() {
        assert_eq!(sanitize_account_name("Xiaomi MiMo"), "Xiaomi-MiMo");
        assert_eq!(sanitize_account_name("my/vendor@v1"), "my-vendor-v1");
        assert_eq!(sanitize_account_name("  --keep_me.1--  "), "keep_me.1");
        assert_eq!(sanitize_account_name("！！！"), "");
    }

    #[test]
    fn open_edit_prefills_and_detects_legacy() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "providers": { "leg": { "type": "openai", "base_url": "https://legacy/v1", "model": "m", "context_window": 8000 } },
            "provider_accounts": { "acc": { "provider": "deepseek", "base_url": "https://mirror/v1" } },
            "models": { "acc/m": { "account": "acc", "model": "x", "context_window": 8000 } }
        }))
        .unwrap();
        let leg = ProviderPanel::open_edit(&cfg, "leg");
        assert!(leg.is_legacy);
        assert_eq!(leg.endpoints[0].base_url, "https://legacy/v1");
        assert_eq!(leg.endpoints[0].protocol().id, "chat-completions");
        let acc = ProviderPanel::open_edit(&cfg, "acc");
        assert!(!acc.is_legacy);
        assert_eq!(acc.endpoints[0].base_url, "https://mirror/v1");
        assert!(acc.api_key.is_empty()); // blank = keep existing
        assert_eq!(acc.endpoints[0].protocol().id, "chat-completions");
    }

    #[test]
    fn unconfigured_vendor_ids_are_not_account_rows() {
        let cfg = Config::default();
        let edit = ProviderPanel::open_edit(&cfg, "deepseek");
        assert!(edit.materialize_provider.is_none());
        assert!(!edit.protocol_locked);
        assert!(ProviderPanel::account_ids(&cfg).is_empty());
    }

    #[test]
    fn configured_account_without_override_edits_with_preset_default_url() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "main": { "provider": "openai" } }
        }))
        .unwrap();

        let edit = ProviderPanel::open_edit(&cfg, "main");
        assert_eq!(edit.endpoints[0].base_url, "https://api.openai.com/v1");
        assert!(edit.materialize_provider.is_none());
        ProviderPanel::apply_account_edit(&edit, &mut cfg).unwrap();
        assert!(
            cfg.provider_accounts["main"].base_url.is_none(),
            "a no-op edit should keep using the preset instead of persisting its default"
        );
    }

    #[test]
    fn only_unconfigured_rows_are_virtual_accounts() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "configured": { "provider": "deepseek" } },
            "providers": {
                "legacy": {
                    "type": "openai",
                    "base_url": "https://legacy/v1",
                    "model": "m",
                    "context_window": 8000
                }
            }
        }))
        .unwrap();

        assert!(ProviderPanel::is_virtual_account_row(&cfg, "deepseek"));
        assert!(!ProviderPanel::is_virtual_account_row(&cfg, "configured"));
        assert!(!ProviderPanel::is_virtual_account_row(&cfg, "legacy"));
    }

    #[test]
    fn capability_recommendations_prefill_but_never_overwrite_touched_fields() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "k" } },
            "models": { "acc/m": { "account": "acc", "model": "gpt-4o", "context_window": 128000 } }
        }))
        .unwrap();
        let mut form = ModelForm::new_add(&cfg, None).unwrap();
        form.capabilities = Some(ModelCapabilities {
            context_window: Some(200_000),
            max_output_tokens: Some(32_000),
            supports_vision: Some(true),
            supports_video: Some(true),
            supports_audio: Some(false),
            supports_rich_media: Some(true),
            reasoning_model: Some(true),
            reasoning_levels: Some(vec!["low".into(), "high".into()]),
            ..Default::default()
        });
        form.apply_capability_recommendations();
        assert_eq!(form.window, "200000");
        assert_eq!(form.max_tokens, "32000");
        assert!(form.supports_vision);
        assert_eq!(form.supports_video, Some(true));
        assert_eq!(form.supports_audio, Some(false));
        assert_eq!(form.supports_rich_media, Some(true));
        assert!(form.reasoning_model);

        form.window_touched = true;
        form.window = "123456".into();
        form.max_tokens_touched = true;
        form.max_tokens = "4096".into();
        form.capabilities = Some(ModelCapabilities {
            context_window: Some(400_000),
            max_output_tokens: Some(64_000),
            ..Default::default()
        });
        form.apply_capability_recommendations();
        assert_eq!(form.window, "123456");
        assert_eq!(form.max_tokens, "4096");
    }

    #[test]
    fn editing_model_preserves_reserved_modality_keys() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "k" } },
            "models": {
                "acc/m": {
                    "account": "acc",
                    "model": "gpt-4o",
                    "context_window": 128000,
                    "video_input": true,
                    "audio_input": false,
                    "rich_media_input": true
                }
            }
        }))
        .unwrap();
        let form = ModelForm::new_edit(&cfg, "acc/m").unwrap();
        assert_eq!(form.supports_video, Some(true));
        assert_eq!(form.supports_audio, Some(false));
        assert_eq!(form.supports_rich_media, Some(true));
    }

    #[test]
    fn reasoning_effort_field_toggles_and_cycles_when_reasoning_model_enabled() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "k" } }
        }))
        .unwrap();
        let mut form = ModelForm::new_add(&cfg, None).unwrap();
        assert!(!form.fields().contains(&ModelField::ReasoningHistory));
        assert!(!form.fields().contains(&ModelField::ReasoningEffort));
        form.reasoning_model = true;
        let fields = form.fields();
        let pos = fields
            .iter()
            .position(|f| *f == ModelField::ReasoningModel)
            .expect("reasoning field");
        assert_eq!(fields[pos + 1], ModelField::ReasoningHistory);
        assert_eq!(fields[pos + 2], ModelField::ReasoningEffort);
        assert_eq!(fields.last().copied(), Some(ModelField::MakeDefault));
        // Auto state shows a real recommended gear (high) rather than the
        // literal "auto-recommended".
        assert_eq!(form.effective_reasoning_effort(), "high");
        assert!(!form.reasoning_effort_touched);
        for expected in ["xhigh", "max", "off", "minimal", "low", "medium", "high"] {
            form.cycle_reasoning_effort(true);
            assert_eq!(form.reasoning_effort, expected);
            assert!(form.reasoning_effort_touched);
        }
        form.cycle_reasoning_effort(false);
        assert_eq!(form.reasoning_effort, "medium");
    }

    #[test]
    fn recommended_reasoning_effort_uses_model_variant_and_levels() {
        assert_eq!(
            recommended_reasoning_effort("gemini-4-carbon-high", None),
            "high"
        );
        assert_eq!(
            recommended_reasoning_effort("deepseek/deepseek-v4.1-flash", None),
            "high"
        );
        assert_eq!(
            recommended_reasoning_effort(
                "custom-model",
                Some(&["low".to_string(), "medium".to_string()])
            ),
            "medium"
        );
    }

    #[test]
    fn recommended_reasoning_history_defaults_include_for_reasoning_models() {
        assert!(recommended_reasoning_history(true));
        assert!(!recommended_reasoning_history(false));
    }

    #[test]
    fn accepting_upstream_candidate_prefills_vendor_capabilities() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "k" } }
        }))
        .unwrap();
        let mut form = ModelForm::new_add(&cfg, None).unwrap();
        form.focus = ModelField::Model;
        form.model = "vendor-model-xyz".into();
        form.candidates = vec!["vendor-model-xyz".into()];
        form.candidate_models = vec![UpstreamModel {
            id: "vendor-model-xyz".into(),
            name: None,
            context_window: Some(123_456),
            max_output_tokens: Some(12_345),
            input_modalities: Some(vec!["text".into(), "image".into()]),
            output_modalities: None,
            reasoning_levels: Some(vec!["low".into(), "high".into()]),
            reasoning_model: Some(true),
            supported_endpoints: None,
            recommended_endpoint: None,
        }];
        // Even when the typed id matches the highlighted row, accepting it
        // still resolves recommendations (WebUI parity).
        assert!(!form.accept_highlighted_candidate());
        assert_eq!(form.window, "123456");
        assert_eq!(form.max_tokens, "12345");
        assert!(form.supports_vision);
        assert!(form.reasoning_model);
        assert!(form.fields().contains(&ModelField::ReasoningEffort));
        assert_eq!(
            form.capabilities
                .as_ref()
                .and_then(|c| c.reasoning_levels.clone()),
            Some(vec!["low".into(), "high".into()])
        );
    }

    #[test]
    fn model_form_add_vs_edit() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": { "acc/m": { "account": "acc", "model": "deepseek-chat", "context_window": 131072 } }
        }))
        .unwrap();
        // Add: account is a selectable field, defaults to an existing account.
        let add = ModelForm::new_add(&cfg, None).unwrap();
        assert!(add.fields().contains(&ModelField::Account));
        assert!(add.fields().contains(&ModelField::SupportsVision));
        assert!(add.fields().contains(&ModelField::ReasoningModel));
        assert!(!add.supports_vision);
        assert!(!add.reasoning_model);
        assert_eq!(add.account_id(), "acc");
        // A preferred (drilled-into) account is preselected.
        let cfg2: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "a1": { "provider": "deepseek" }, "z9": { "provider": "openai" } },
            "models": { "a1/m": { "account": "a1", "model": "x", "context_window": 8000 } }
        }))
        .unwrap();
        assert_eq!(
            ModelForm::new_add(&cfg2, Some("z9")).unwrap().account_id(),
            "z9"
        );
        // Edit: provider locked; endpoint/model/window editable; id preserved.
        let edit = ModelForm::new_edit(&cfg, "acc/m").unwrap();
        assert!(!edit.fields().contains(&ModelField::Account));
        assert!(edit.fields().contains(&ModelField::Endpoint));
        assert!(edit.fields().contains(&ModelField::ReasoningModel));
        assert_eq!(edit.model, "deepseek-chat");
        assert_eq!(edit.window, "131072");
        assert_eq!(edit.edit_id.as_deref(), Some("acc/m"));
    }

    #[test]
    fn single_endpoint_account_synthesizes_switchable_protocol_urls_and_materializes_on_save() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "command code": {
                    "provider": "chat-completions",
                    "base_url": "https://api.commandcode.ai/provider/v1"
                }
            }
        }))
        .unwrap();
        let mut form = ModelForm::new_add(&cfg, Some("command code")).unwrap();
        assert_eq!(form.endpoints.len(), provider_catalog::PROTOCOLS.len());
        assert_eq!(
            form.endpoint_label(),
            "https://api.commandcode.ai/provider/v1 · Chat Completions"
        );
        // 切到 Gemini 时地址自动变为 `/v1beta`，并可按需物化为显式端点。
        assert!(form.cycle_endpoint(false, &cfg));
        assert_eq!(
            form.endpoint_label(),
            "https://api.commandcode.ai/provider/v1beta · Gemini"
        );
        let choice = form.selected_endpoint_choice().cloned();
        let materialized =
            resolve_or_materialize_model_endpoint(&mut cfg, "command code", choice.as_ref())
                .expect("switched virtual protocol should materialize endpoint");
        assert_eq!(cfg.provider_endpoints[&materialized].protocol, "gemini");
        assert_eq!(
            cfg.provider_endpoints[&materialized].base_url,
            "https://api.commandcode.ai/provider/v1beta"
        );
        // 保持账号默认协议时不写入多余端点。
        let mut cfg2: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "command code": {
                    "provider": "chat-completions",
                    "base_url": "https://api.commandcode.ai/provider/v1"
                }
            }
        }))
        .unwrap();
        let form2 = ModelForm::new_add(&cfg2, Some("command code")).unwrap();
        let default_choice = form2.selected_endpoint_choice().cloned();
        assert_eq!(
            resolve_or_materialize_model_endpoint(
                &mut cfg2,
                "command code",
                default_choice.as_ref()
            ),
            None
        );
        assert!(cfg2.provider_endpoints.is_empty());

        // 若单端点已勾选自定义（full_url = true），推导协议时绝不改写 URL。
        let custom_cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "custom-gw": { "provider": "custom" }
            },
            "provider_endpoints": {
                "custom-ep": {
                    "account": "custom-gw",
                    "protocol": "chat-completions",
                    "base_url": "https://relay.example/custom/v1",
                    "full_url": true
                }
            }
        }))
        .unwrap();
        let custom_form = ModelForm::new_add(&custom_cfg, Some("custom-gw")).unwrap();
        assert!(custom_form
            .endpoints
            .iter()
            .all(|ep| ep.base_url == "https://relay.example/custom/v1"));

        // EditForm 切换协议时：已保存协议整条替换 URL，未保存协议做局部修补，自定义跳过所有改写。
        let multi_cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "relay": { "provider": "custom", "default_endpoint": "ep-openai" }
            },
            "provider_endpoints": {
                "ep-openai": {
                    "account": "relay",
                    "protocol": "chat-completions",
                    "base_url": "https://relay.example/openai/v1"
                },
                "ep-gemini": {
                    "account": "relay",
                    "protocol": "gemini",
                    "base_url": "https://relay.example/google/v1beta"
                }
            }
        }))
        .unwrap();
        let mut edit = ProviderPanel::open_edit(&multi_cfg, "relay");
        edit.cycle_endpoint_protocol(0, false); // chat-completions -> gemini（命中已保存端点，整条替换）
        assert_eq!(
            edit.endpoints[0].base_url,
            "https://relay.example/google/v1beta"
        );
        edit.cycle_endpoint_protocol(0, true); // gemini -> chat-completions（命中已保存端点，整条还原）
        assert_eq!(
            edit.endpoints[0].base_url,
            "https://relay.example/openai/v1"
        );
        edit.endpoints[0].toggle_full_url(); // 勾选自定义后，不再替换也不局部改写
        edit.cycle_endpoint_protocol(0, false);
        assert_eq!(
            edit.endpoints[0].base_url,
            "https://relay.example/openai/v1"
        );
    }

    #[test]
    fn checkbox_bool_labels_omit_yes_no_words() {
        assert_eq!(checkbox_glyph(true), "[✓]");
        assert_eq!(checkbox_glyph(false), "[ ]");
        let label = capability_bool_label(true, Some(true), false);
        assert_eq!(label, "[✓]");
        assert!(!label.contains("Yes") && !label.contains("是"));
        let empty_num = capability_number_label("", Some(64000), true);
        assert_eq!(empty_num, "64000");
        let diff_num = capability_number_label("256000", Some(250000), true);
        assert!(!diff_num.contains("自动推荐") && !diff_num.contains("auto"));
        assert!(diff_num.contains("256000") && diff_num.contains("250000"));
    }

    #[test]
    fn model_form_auto_routes_recommended_endpoint_and_allows_manual_cycling() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "og": {
                    "provider": "opencode-go",
                    "api_key": "sk-test",
                    "default_endpoint": "og-openai"
                }
            },
            "provider_endpoints": {
                "og-openai": {
                    "account": "og",
                    "protocol": "chat-completions",
                    "base_url": "https://opencode.ai/inference/go/openai/v1"
                },
                "og-anthropic": {
                    "account": "og",
                    "protocol": "anthropic",
                    "base_url": "https://opencode.ai/inference/go/anthropic/v1"
                },
                "og-gemini": {
                    "account": "og",
                    "protocol": "gemini",
                    "base_url": "https://opencode.ai/inference/go/google/v1beta"
                }
            }
        }))
        .unwrap();

        let mut form = ModelForm::new_add(&cfg, Some("og")).unwrap();
        // 不再包含空的“自动推荐”占位端点，默认直接指向账号默认端点。
        assert_eq!(form.endpoints.len(), 3);
        assert_eq!(form.selected_endpoint(), Some("og-openai"));
        assert_eq!(
            form.endpoint_label(),
            "https://opencode.ai/inference/go/openai/v1 · Chat Completions"
        );

        // 模拟并发拉取合并后的推荐路由：claude 模型推荐 anthropic，gemini 模型推荐 gemini。
        form.candidate_routes.insert(
            "claude-sonnet-4".into(),
            vec![
                (
                    "og-openai".into(),
                    "chat-completions".into(),
                    "https://opencode.ai/inference/go/openai/v1".into(),
                    false,
                ),
                (
                    "og-anthropic".into(),
                    "anthropic".into(),
                    "https://opencode.ai/inference/go/anthropic/v1".into(),
                    true,
                ),
            ],
        );
        form.candidate_routes.insert(
            "gemini-2.5-pro".into(),
            vec![(
                "og-gemini".into(),
                "gemini".into(),
                "https://opencode.ai/inference/go/google/v1beta".into(),
                true,
            )],
        );

        form.model = "claude-sonnet-4".into();
        form.select_recommended_endpoint(&cfg);
        assert_eq!(form.selected_endpoint(), Some("og-anthropic"));

        // 用户手动左右切换端点后，同一模型不再被自动覆盖。
        assert!(form.cycle_endpoint(true, &cfg));
        let manual = form.selected_endpoint().unwrap().to_string();
        assert_ne!(manual, "og-anthropic");
        form.select_recommended_endpoint(&cfg);
        assert_eq!(form.selected_endpoint(), Some(manual.as_str()));

        // 切换到另一个模型时，自动跳到新模型的推荐端点。
        form.model = "gemini-2.5-pro".into();
        form.select_recommended_endpoint(&cfg);
        assert_eq!(form.selected_endpoint(), Some("og-gemini"));
    }

    #[test]
    fn model_form_defaults_to_session_endpoint_and_cycles_providers_with_reset() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "alpha": {
                    "provider": "openai",
                    "api_key": "sk-alpha",
                    "default_endpoint": "alpha-chat"
                },
                "beta": {
                    "provider": "opencode-go",
                    "api_key": "sk-beta",
                    "default_endpoint": "beta-gemini"
                }
            },
            "provider_endpoints": {
                "alpha-chat": {
                    "account": "alpha",
                    "protocol": "chat-completions",
                    "base_url": "https://api.openai.com/v1"
                },
                "alpha-resp": {
                    "account": "alpha",
                    "protocol": "responses",
                    "base_url": "https://api.openai.com/v1"
                },
                "beta-gemini": {
                    "account": "beta",
                    "protocol": "gemini",
                    "base_url": "https://opencode.ai/inference/go/google/v1beta"
                }
            }
        }))
        .unwrap();

        let mut form =
            ModelForm::new_add_with_endpoint(&cfg, Some("alpha"), Some("alpha-resp")).unwrap();
        assert_eq!(form.account_id(), "alpha");
        assert_eq!(form.selected_endpoint(), Some("alpha-resp"));
        assert_eq!(form.focus, ModelField::Model);

        // 填入未手动锁定过的推荐值，切换到另一提供商后应重置并切换到目标提供商默认端点。
        form.candidates = vec!["gpt-5".into()];
        form.window = "128000".into();
        form.max_tokens = "16384".into();
        form.supports_vision = true;
        form.reasoning_model = true;
        form.focus = ModelField::Account;
        assert!(form.cycle_account(true, &cfg));
        assert_eq!(form.account_id(), "beta");
        assert_eq!(form.selected_endpoint(), Some("beta-gemini"));
        assert!(form.candidates.is_empty());
        assert!(form.window.is_empty());
        assert!(form.max_tokens.is_empty());
        assert!(!form.supports_vision);
        assert!(!form.reasoning_model);
        // 左右切换提供商时焦点保持在提供商字段，不抢焦点。
        assert_eq!(form.focus, ModelField::Account);
    }

    #[test]
    fn paste_routes_to_account_and_model_form_fields() {
        let mut panel = ProviderPanel::open();

        let mut add = AddForm::new();
        add.focus = FormField::EndpointUrl(0);
        panel.mode = Mode::Add(add);
        panel.apply_paste_text("  https://api.example.test/v1\r\nignored");
        let Mode::Add(add) = &panel.mode else {
            panic!("expected add-account form");
        };
        assert_eq!(add.endpoints[0].base_url, "https://api.example.test/v1");

        panel.apply_paste_text("\n\n  /with-leading-newlines\r\nignored");
        let Mode::Add(add) = &panel.mode else {
            panic!("expected add-account form");
        };
        assert_eq!(
            add.endpoints[0].base_url,
            "https://api.example.test/v1/with-leading-newlines"
        );

        let mut edit = EditForm {
            id: "account".into(),
            name: "account".into(),
            is_legacy: false,
            provider_id: "custom".into(),
            materialize_provider: None,
            vendor_locked: false,
            protocol_locked: false,
            api_key: String::new(),
            endpoints: vec![EndpointDraft::new("chat-completions", "", false)],
            original_endpoint_ids: Vec::new(),
            saved_protocol_urls: HashMap::new(),
            focus: FormField::ApiKey,
        };
        edit.focus = FormField::ApiKey;
        panel.mode = Mode::EditAccount(edit);
        panel.apply_paste_text("  sk-provider-key  \n");
        let Mode::EditAccount(edit) = &panel.mode else {
            panic!("expected edit-account form");
        };
        assert_eq!(edit.api_key, "sk-provider-key");

        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "openai", "api_key": "configured" } }
        }))
        .unwrap();
        let mut model = ModelForm::new_add(&cfg, Some("acc")).unwrap();
        model.focus = ModelField::Model;
        panel.mode = Mode::Model(model);
        panel.apply_paste_text("  vendor/model-name  \r");
        let Mode::Model(model) = &mut panel.mode else {
            panic!("expected model form");
        };
        assert_eq!(model.model, "vendor/model-name");

        model.focus = ModelField::Window;
        panel.apply_paste_text("128K tokens");
        let Mode::Model(model) = &panel.mode else {
            panic!("expected model form");
        };
        assert_eq!(model.window, "128");
    }

    #[test]
    fn model_list_groups_by_account() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": {
                "acc/z": { "account": "acc", "model": "z", "context_window": 8000 },
                "acc/a": { "account": "acc", "model": "a", "context_window": 8000 }
            }
        }))
        .unwrap();
        assert_eq!(
            ProviderPanel::model_ids(&cfg),
            vec!["acc/a".to_string(), "acc/z".to_string()]
        );
    }

    #[test]
    fn query_filters_accounts_by_id_and_vendor() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "openai-main": { "provider": "openai" },
                "deep": { "provider": "deepseek" }
            },
            "models": {
                "openai-main/gpt": { "account": "openai-main", "model": "gpt", "context_window": 8000 },
                "deep/chat": { "account": "deep", "model": "chat", "context_window": 8000 }
            }
        }))
        .unwrap();
        let mut p = ProviderPanel::open();
        // Empty query → only configured accounts.
        let all = p.filtered_ids(&cfg);
        assert!(all.contains(&"openai-main".to_string()) && all.contains(&"deep".to_string()));
        assert_eq!(all.len(), 2);
        // Match by id substring.
        p.query = "deep".into();
        let d = p.filtered_ids(&cfg);
        assert_eq!(d, vec!["deep".to_string()]);
        // Match by vendor: "openai-main" (provider openai) surfaces for "openai".
        p.query = "openai".into();
        assert!(p.filtered_ids(&cfg).contains(&"openai-main".to_string()));
        // No match → empty.
        p.query = "zzznomatch".into();
        assert!(p.filtered_ids(&cfg).is_empty());
    }

    #[test]
    fn account_ids_lists_only_configured_accounts() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "JeikCode": { "provider": "openai", "base_url": "" } }
        }))
        .unwrap();
        let ids = ProviderPanel::account_ids(&cfg);
        assert_eq!(ids, vec!["JeikCode".to_string()]);
        assert!(!ids.contains(&"deepseek".to_string()));
        assert!(!ids.contains(&"taotoken".to_string()));
    }

    #[test]
    fn account_label_uses_preset_display_name_without_replacing_custom_ids() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "custom-openai": { "provider": "openai" },
                "named": { "provider": "openai", "display_name": "My Gateway" },
                "taotoken": { "provider": "taotoken" }
            }
        }))
        .unwrap();

        assert_eq!(ProviderPanel::account_label(&cfg, "taotoken"), "TaoToken");
        assert_eq!(
            ProviderPanel::account_label(&Config::default(), "taotoken"),
            "taotoken"
        );
        assert_eq!(
            ProviderPanel::account_label(&cfg, "custom-openai"),
            "custom-openai"
        );
        assert_eq!(ProviderPanel::account_label(&cfg, "named"), "My Gateway");
    }

    #[test]
    fn edit_jeikcode_account_is_fully_editable_diy() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "JeikCode": { "provider": "openai", "base_url": "" },
                "custom": { "provider": "openai-compatible", "base_url": "https://x/v1", "api_key": "sk-1" }
            }
        }))
        .unwrap();
        let diy = ProviderPanel::open_edit(&cfg, "JeikCode");
        assert!(!diy.vendor_locked);
        assert!(!ProviderPanel::open_edit(&cfg, "custom").vendor_locked);
    }

    #[test]
    fn model_form_prompts_for_key_on_keyless_provider() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "custom": { "provider": "openai-compatible", "base_url": "https://x/v1" },
                "keyed": { "provider": "openai-compatible", "base_url": "https://y/v1", "api_key": "sk-1" }
            }
        }))
        .unwrap();
        assert!(account_needs_key(&cfg, "custom"));
        assert!(!account_needs_key(&cfg, "keyed"));
        // The model form shows an api_key field only for the keyless provider.
        assert!(ModelForm::new_add(&cfg, Some("custom"))
            .unwrap()
            .fields()
            .contains(&ModelField::ApiKey));
        assert!(!ModelForm::new_add(&cfg, Some("keyed"))
            .unwrap()
            .fields()
            .contains(&ModelField::ApiKey));
    }

    #[test]
    fn account_filter_restricts_models_tab_to_one_account() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "JeikCode": { "provider": "openai" }, "other": { "provider": "openai" } },
            "models": {
                "JeikCode-a": { "account": "JeikCode", "model": "a", "context_window": 8000 },
                "JeikCode-b": { "account": "JeikCode", "model": "b", "context_window": 8000 },
                "other/x": { "account": "other", "model": "x", "context_window": 8000 }
            }
        }))
        .unwrap();
        let mut p = ProviderPanel::open();
        p.tab = Tab::Models;
        // No filter → all models.
        assert_eq!(p.filtered_ids(&cfg).len(), 3);
        // Drill into JeikCode → only its two models.
        p.account_filter = Some("JeikCode".into());
        assert_eq!(
            p.filtered_ids(&cfg),
            vec!["JeikCode-a".to_string(), "JeikCode-b".to_string()]
        );
        // A typed query narrows further, within the account.
        p.query = "b".into();
        assert_eq!(p.filtered_ids(&cfg), vec!["JeikCode-b".to_string()]);
        // The account filter only applies to the Models tab; the Accounts tab
        // lists both configured accounts (plus preset vendors).
        p.query.clear();
        p.tab = Tab::Accounts;
        let acc = p.filtered_ids(&cfg);
        assert!(acc.contains(&"JeikCode".to_string()) && acc.contains(&"other".to_string()));
    }

    #[test]
    fn added_account_stays_open_on_its_models_page() {
        let mut panel = ProviderPanel::open();
        panel.selected = 3;
        panel.query = "stale".into();
        panel.pending_delete = Some(("old".into(), true));

        panel.show_models_for_account("taotoken");

        assert!(panel.tab == Tab::Models);
        assert_eq!(panel.selected, 0);
        assert!(matches!(panel.mode, Mode::List));
        assert_eq!(panel.account_filter.as_deref(), Some("taotoken"));
        assert!(panel.query.is_empty());
        assert!(panel.pending_delete.is_none());
    }

    #[test]
    fn query_filters_models_by_name_and_account() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": {
                "acc/chat": { "account": "acc", "model": "deepseek-chat", "context_window": 8000 },
                "acc/reason": { "account": "acc", "model": "deepseek-reasoner", "context_window": 8000 }
            }
        }))
        .unwrap();
        let mut p = ProviderPanel::open();
        p.tab = Tab::Models;
        // Match by model name substring.
        p.query = "reason".into();
        assert_eq!(p.filtered_ids(&cfg), vec!["acc/reason".to_string()]);
        // Account name matches both models.
        p.query = "acc".into();
        assert_eq!(p.filtered_ids(&cfg).len(), 2);
    }

    #[test]
    fn delete_requires_two_presses_on_the_same_logical_row() {
        let mut panel = ProviderPanel::open();

        assert!(!panel.confirm_double_delete("account-a", true));
        assert_eq!(panel.pending_delete, Some(("account-a".to_string(), true)));
        assert!(panel.confirm_double_delete("account-a", true));
        assert!(panel.pending_delete.is_none());

        assert!(!panel.confirm_double_delete("account-a", true));
        assert!(!panel.confirm_double_delete("account-b", true));
        assert_eq!(panel.pending_delete, Some(("account-b".to_string(), true)));

        // An account and model with the same id are still distinct targets.
        assert!(!panel.confirm_double_delete("account-b", false));
    }

    #[test]
    fn open_add_account_enters_searchable_provider_picker_and_filters_catalog() {
        let mode = open_add_account_mode();
        let Mode::Select { mut picker, target } = mode else {
            panic!("catalog with multiple providers must open searchable provider picker");
        };
        assert!(matches!(
            target.as_ref(),
            SelectTarget::AddProvider {
                opened_from_list: true,
                ..
            }
        ));
        assert_eq!(picker.selected_option().unwrap().key, "custom");

        picker.push_str("command-code");
        assert_eq!(picker.selected_option().unwrap().key, "command-code");

        let cfg_with_existing: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": { "command-code": { "provider": "command-code" } }
        }))
        .unwrap();
        let mut form = AddForm::new();
        // 未输入名称时选预设自动预填；若配置中已存在同名则自动追加 `-2`。
        assert!(form.select_provider_by_id("command-code", &cfg_with_existing));
        assert_eq!(form.provider().id, "command-code");
        assert_eq!(form.name, "command-code-2");
        assert_eq!(form.endpoints.len(), 3);
        assert_eq!(
            form.endpoints[0].base_url,
            form.provider().default_base_url.unwrap_or_default()
        );
        // 切换回 `custom` 且目标预设没有默认地址时，保留用户已填写的自定义 URL，并清掉自动预填名。
        let custom_url = "https://my-proxy.example/v1";
        form.endpoints[0].base_url = custom_url.into();
        assert!(form.select_provider_by_id("custom", &cfg_with_existing));
        assert_eq!(form.endpoints[0].base_url, custom_url);
        assert!(form.name.is_empty());

        // 用户已手动输入名称时，选择提供商不覆盖自定义名称。
        form.name = "my-gateway".into();
        form.name_auto_filled = false;
        assert!(form.select_provider_by_id("opencode-go", &cfg_with_existing));
        assert_eq!(form.name, "my-gateway");
    }

    #[test]
    fn provider_picker_shows_only_endpoint_count_and_base_url_rows_renumber() {
        let providers = provider_catalog::all_providers();
        let opts = provider_select_options(&providers);
        let opencode_go = opts.iter().find(|o| o.key == "opencode-go").unwrap();
        assert_eq!(opencode_go.desc, "4");
        assert!(!opencode_go.desc.contains("chat-completions"));
        let custom = opts.iter().find(|o| o.key == "custom").unwrap();
        assert!(custom.desc.is_empty());

        let mut single = Vec::new();
        render_endpoint_draft_rows(
            &mut single,
            &[EndpointDraft::new(
                "chat-completions",
                "https://a/v1",
                false,
            )],
            FormField::EndpointUrl(0),
        );
        assert!(single[0].0.contains("Base URL:"));
        assert!(!single[0].0.contains("Base URL1"));

        let mut multi_eps = vec![
            EndpointDraft::new("chat-completions", "https://a/v1", false),
            EndpointDraft::new("responses", "https://b/v1", false),
            EndpointDraft::new("anthropic", "https://c/v1", false),
        ];
        let mut multi = Vec::new();
        render_endpoint_draft_rows(&mut multi, &multi_eps, FormField::EndpointUrl(0));
        assert!(multi[0].0.contains("Base URL1:"));
        assert!(multi[1].0.contains("Base URL2:"));
        assert!(multi[2].0.contains("Base URL3:"));

        assert_eq!(remove_endpoint_draft(&mut multi_eps, 1), Some(1));
        let mut after_remove = Vec::new();
        render_endpoint_draft_rows(&mut after_remove, &multi_eps, FormField::EndpointUrl(1));
        assert!(after_remove[0].0.contains("Base URL1:"));
        assert!(after_remove[1].0.contains("Base URL2:"));
        assert!(after_remove[1].0.contains("https://c/v1"));
        assert_eq!(after_remove.len(), 2);

        // 行内左右移动子项，上下/Tab 直接跳下一个大配置项。
        assert_eq!(
            move_endpoint_column(FormField::EndpointUrl(0), true),
            Some(FormField::EndpointFullUrl(0))
        );
        assert_eq!(
            move_endpoint_column(FormField::EndpointFullUrl(0), true),
            Some(FormField::EndpointProtocol(0))
        );
        assert_eq!(
            move_endpoint_column(FormField::EndpointProtocol(0), true),
            Some(FormField::EndpointUrl(0))
        );
        assert_eq!(
            move_endpoint_column(FormField::EndpointUrl(0), false),
            Some(FormField::EndpointProtocol(0))
        );
        let mut nav = AddForm::new();
        nav.endpoints
            .push(EndpointDraft::new("responses", "https://b/v1", false));
        nav.focus = FormField::EndpointProtocol(0);
        nav.advance_focus(true);
        assert_eq!(nav.focus, FormField::EndpointUrl(1));
        nav.focus = FormField::EndpointFullUrl(1);
        nav.advance_focus(false);
        assert_eq!(nav.focus, FormField::EndpointUrl(0));

        assert!(is_delete_endpoint_shortcut(
            KeyCode::Char('d'),
            KeyModifiers::CONTROL
        ));
        assert!(!is_delete_endpoint_shortcut(
            KeyCode::Char('-'),
            KeyModifiers::CONTROL
        ));
        assert!(!is_delete_endpoint_shortcut(
            KeyCode::Char('d'),
            KeyModifiers::NONE
        ));
    }

    #[test]
    fn edit_form_renames_provider_and_updates_references() {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "default_model": "old-acc/m1",
            "provider_accounts": {
                "old-acc": {
                    "provider": "custom",
                    "default_endpoint": "old-acc-ep",
                    "api_key": "sk-keep"
                }
            },
            "provider_endpoints": {
                "old-acc-ep": {
                    "account": "old-acc",
                    "protocol": "chat-completions",
                    "base_url": "https://old.example/v1"
                }
            },
            "models": {
                "old-acc/m1": {
                    "account": "old-acc",
                    "endpoint": "old-acc-ep",
                    "model": "gpt-4o",
                    "context_window": 128000
                }
            }
        }))
        .unwrap();
        let mut form = ProviderPanel::open_edit(&cfg, "old-acc");
        assert_eq!(form.focus, FormField::Name);
        assert_eq!(form.name, "old-acc");
        form.name = "new-acc".into();
        ProviderPanel::apply_account_edit(&form, &mut cfg).unwrap();
        assert!(!cfg.provider_accounts.contains_key("old-acc"));
        assert_eq!(
            cfg.provider_accounts["new-acc"].api_key.as_deref(),
            Some("sk-keep")
        );
        assert_eq!(cfg.provider_endpoints["old-acc-ep"].account, "new-acc");
        assert_eq!(cfg.models["old-acc/m1"].account, "new-acc");
    }

    #[test]
    fn account_and_endpoint_select_options_expose_search_metadata() {
        let cfg: Config = serde_json::from_value(serde_json::json!({
            "provider_accounts": {
                "prod-gateway": { "provider": "custom", "protocol": "responses", "base_url": "https://gw.example/v1" },
                "backup": { "provider": "deepseek", "protocol": "chat-completions" }
            },
            "provider_endpoints": {
                "prod-ep-1": {
                    "account": "prod-gateway",
                    "protocol": "responses",
                    "base_url": "https://gw.example/v1",
                    "display_name": "US West"
                }
            }
        }))
        .unwrap();

        let acc_opts = account_select_options(&cfg, &["prod-gateway".into(), "backup".into()]);
        let mut acc_picker = SearchableSelect::new(
            "Select provider",
            acc_opts,
            Some("prod-gateway".into()),
            "".into(),
        );
        acc_picker.push_str("deepseek");
        assert_eq!(acc_picker.selected_option().unwrap().key, "backup");

        let prod_endpoints = endpoint_choices(&cfg, "prod-gateway");
        let ep_opts = endpoint_select_options(&prod_endpoints);
        let mut ep_picker = SearchableSelect::new(
            "Select endpoint",
            ep_opts,
            Some("prod-ep-1".into()),
            "".into(),
        );
        ep_picker.push_str("responses");
        assert_eq!(ep_picker.selected_option().unwrap().key, "prod-ep-1");

        let mut model = ModelForm::new_add(&cfg, Some("prod-gateway")).unwrap();
        let initial_endpoints = model.endpoints.clone();
        // 选中相同提供商不应清空已选端点列表。
        assert!(!model.select_account_by_id("prod-gateway", &cfg));
        assert_eq!(model.endpoints, initial_endpoints);
        // 选中不同提供商时立即刷新为目标提供商的协议/地址列表（单端点自动补齐可切换协议）。
        assert!(model.select_account_by_id("backup", &cfg));
        assert_eq!(model.endpoints.len(), provider_catalog::PROTOCOLS.len());
        assert_eq!(model.endpoints[0].protocol, "chat-completions");
    }
}
