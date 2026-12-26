// crates/jeikcode-tuix/src/modals/provider_panel.rs
//
// `/provider` full-panel manager, in the style of `/plugin` (PluginManager).
// Three tabs — Accounts, Models, and Endpoints — with in-panel forms; the
// main input box is hidden. See docs/plans/2026-07-28-provider-panel-ui-design.md.

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use jeikcode_capabilities::provider::{CapabilitySource, ModelCapabilities};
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
    Endpoints,
}

/// Which endpoint-form field has focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EndpointField {
    Account,
    Protocol,
    BaseUrl,
}

#[derive(Clone)]
struct EndpointForm {
    id: Option<String>,
    account_ids: Vec<String>,
    account_idx: usize,
    protocol_idx: usize,
    base_url: String,
    focus: EndpointField,
}

impl EndpointForm {
    fn new(config: &Config, preferred_account: Option<&str>) -> Self {
        let account_ids = ProviderPanel::account_ids(config);
        let account_idx = preferred_account
            .and_then(|account| account_ids.iter().position(|id| id == account))
            .unwrap_or(0);
        Self {
            id: None,
            account_ids,
            account_idx,
            protocol_idx: protocol_idx("chat-completions"),
            base_url: String::new(),
            focus: EndpointField::Account,
        }
    }

    fn edit(config: &Config, id: &str) -> Option<Self> {
        let endpoint = config.provider_endpoints.get(id)?;
        let account_ids = ProviderPanel::account_ids(config);
        let account_idx = account_ids
            .iter()
            .position(|account| account == &endpoint.account)?;
        Some(Self {
            id: Some(id.to_string()),
            account_ids,
            account_idx,
            protocol_idx: protocol_idx(&endpoint.protocol),
            base_url: endpoint.base_url.clone(),
            focus: EndpointField::Protocol,
        })
    }

    fn account_id(&self) -> Option<&str> {
        self.account_ids.get(self.account_idx).map(String::as_str)
    }

    fn fields(&self) -> Vec<EndpointField> {
        vec![
            EndpointField::Account,
            EndpointField::Protocol,
            EndpointField::BaseUrl,
        ]
    }

    fn advance_focus(&mut self, forward: bool) {
        let fields = self.fields();
        let current = fields
            .iter()
            .position(|field| *field == self.focus)
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % fields.len()
        } else {
            (current + fields.len() - 1) % fields.len()
        };
        self.focus = fields[next];
    }

    fn select_account_by_id(&mut self, id: &str) -> bool {
        if let Some(idx) = self.account_ids.iter().position(|account| account == id) {
            let changed = idx != self.account_idx;
            self.account_idx = idx;
            return changed;
        }
        false
    }

    fn cycle_protocol(&mut self, forward: bool) {
        self.protocol_idx = protocol_idx(cycle_protocol_id(
            provider_catalog::PROTOCOLS[self.protocol_idx].id,
            forward,
        ));
    }
}

/// Which add-form field has focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FormField {
    Name,
    Provider,
    Preset,
    BaseUrl,
    ApiKey,
}

/// Add a provider ACCOUNT (name + protocol + endpoint + credential). Models are
/// added separately on the 模型 tab, so this form has no model field.
#[derive(Clone)]
struct AddForm {
    name: String,
    providers: Vec<provider_catalog::ProviderDescriptor>,
    provider_idx: usize,
    preset_idx: usize,
    base_url: String,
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
        let initial_protocol = providers[provider_idx].default_protocol.config_protocol();
        Self {
            name: String::new(),
            providers,
            provider_idx,
            preset_idx: protocol_idx(initial_protocol),
            base_url: String::new(),
            api_key: String::new(),
            focus: FormField::Name,
        }
    }

    fn provider(&self) -> provider_catalog::ProviderDescriptor {
        self.providers[self.provider_idx]
    }

    #[cfg(test)]
    fn cycle_provider(&mut self, forward: bool) {
        if self.providers.is_empty() {
            return;
        }
        let next_idx = if forward {
            (self.provider_idx + 1) % self.providers.len()
        } else {
            (self.provider_idx + self.providers.len() - 1) % self.providers.len()
        };
        let next_id = self.providers[next_idx].id;
        self.select_provider_by_id(next_id);
    }

    fn select_provider_by_id(&mut self, id: &str) -> bool {
        let Some(idx) = self.providers.iter().position(|provider| provider.id == id) else {
            return false;
        };
        let prev_default = self.provider().default_base_url.unwrap_or_default().trim();
        let changed = idx != self.provider_idx;
        let next_provider = self.providers[idx];
        self.provider_idx = idx;
        self.preset_idx = protocol_idx(next_provider.default_protocol.config_protocol());
        let current_url = self.base_url.trim();
        if current_url.is_empty() || current_url == prev_default {
            self.base_url = next_provider
                .default_base_url
                .unwrap_or_default()
                .to_string();
        }
        changed
    }

    /// Human protocol label for the toggle.
    fn protocol_label(&self) -> &'static str {
        self.protocol().display_name
    }

    fn protocol(&self) -> &'static ProtocolDescriptor {
        &provider_catalog::PROTOCOLS[self.preset_idx]
    }

    /// Field sequence: custom name, protocol, base_url, api key.
    fn fields(&self) -> Vec<FormField> {
        vec![
            FormField::Name,
            FormField::Provider,
            FormField::Preset,
            FormField::BaseUrl,
            FormField::ApiKey,
        ]
    }

    /// Materialize every advertised endpoint. The form's Base URL override
    /// applies to the first endpoint; protocol-specific paths remain intact.
    fn setup_endpoints(
        &self,
        account_id: &str,
    ) -> Vec<jeikcode_coding::provider_setup::ProviderSetupEndpoint> {
        let provider = self.provider();
        let override_url = self.base_url.trim();
        let mut endpoints: Vec<_> = provider
            .default_endpoints
            .iter()
            .enumerate()
            .map(
                |(index, endpoint)| jeikcode_coding::provider_setup::ProviderSetupEndpoint {
                    id: format!("{account_id}-{}", endpoint.protocol.config_protocol()),
                    account: account_id.to_string(),
                    protocol: endpoint.protocol.config_protocol().to_string(),
                    base_url: if index == 0 && !override_url.is_empty() {
                        override_url.to_string()
                    } else {
                        endpoint.base_url.to_string()
                    },
                    display_name: None,
                    full_url: false,
                },
            )
            .collect();
        if endpoints.is_empty() {
            endpoints.push(jeikcode_coding::provider_setup::ProviderSetupEndpoint {
                id: format!("{account_id}-default"),
                account: account_id.to_string(),
                protocol: self.protocol().id.to_string(),
                base_url: if override_url.is_empty() {
                    provider.default_base_url.unwrap_or_default().to_string()
                } else {
                    override_url.to_string()
                },
                display_name: None,
                full_url: false,
            });
        }
        endpoints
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

    fn cycle_preset(&mut self, forward: bool) {
        self.preset_idx = protocol_idx(cycle_protocol_id(self.protocol().id, forward));
        if self.protocol().provider_type == provider_preset::ProviderType::Gemini {
            self.base_url = provider_preset::normalize_gemini_base_url(&self.base_url);
        }
        if !self.fields().contains(&self.focus) {
            self.focus = FormField::Name;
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

/// Edit an existing account's vendor/connection/credential. `api_key` blank keeps
/// the current secret; `base_url` and the vendor preset are pre-filled and
/// editable.
#[derive(Clone)]
struct EditForm {
    id: String,
    is_legacy: bool,
    /// An unconfigured preset row has no persisted account yet. Keep its preset
    /// id so save can materialize the account instead of reporting a no-op
    /// success.
    materialize_provider: Option<String>,
    preset_idx: usize,
    /// The preset the account started on — so save_edit rewrites the vendor ONLY
    /// when the user actually changed it (a no-op edit must not lossily normalize
    /// a `deepseek`/custom provider to the `openai` fallback).
    original_preset_idx: usize,
    /// Gateway-locked accounts historically only exposed base_url; DIY
    /// accounts keep vendor/protocol/api_key editable.
    vendor_locked: bool,
    /// A curated preset quick-add row has a fixed wire protocol. Its endpoint
    /// and key are editable, but changing the protocol would turn (for example)
    /// a DeepSeek row into an Anthropic-compatible account with a DeepSeek URL.
    protocol_locked: bool,
    api_key: String,
    base_url: String,
    focus: FormField,
}

impl EditForm {
    fn protocol(&self) -> &'static ProtocolDescriptor {
        &provider_catalog::PROTOCOLS[self.preset_idx]
    }

    fn protocol_label(&self) -> &'static str {
        self.protocol().display_name
    }

    /// Field sequence. A gateway-locked account only exposes base_url.
    fn fields(&self) -> Vec<FormField> {
        if self.vendor_locked {
            return vec![FormField::BaseUrl];
        }
        let mut v = Vec::new();
        if !self.protocol_locked {
            v.push(FormField::Preset);
        }
        v.push(FormField::BaseUrl);
        v.push(FormField::ApiKey);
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

    fn cycle_preset(&mut self, forward: bool) {
        if self.vendor_locked || self.protocol_locked {
            return;
        }
        self.preset_idx = protocol_idx(cycle_protocol_id(self.protocol().id, forward));
        if self.protocol().provider_type == provider_preset::ProviderType::Gemini {
            self.base_url = provider_preset::normalize_gemini_base_url(&self.base_url);
        }
        if !self.fields().contains(&self.focus) {
            self.focus = FormField::Preset;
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

fn capability_auto_label() -> String {
    crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultValue).into_owned()
}

fn capability_number_label(
    current: &str,
    recommended: Option<u32>,
    _source: CapabilitySource,
    editing: bool,
) -> String {
    let Some(recommended) = recommended else {
        return current.to_string();
    };
    let auto = capability_auto_label();
    if editing && current != recommended.to_string() {
        format!(
            "{current} · {} {recommended} ({auto})",
            crate::i18n::t(crate::i18n::Msg::ProviderPanelRecommended)
        )
    } else {
        format!("{current} · ({auto})")
    }
}

fn capability_bool_label(
    current: bool,
    recommended: Option<bool>,
    _source: CapabilitySource,
    editing: bool,
) -> String {
    let current_label = if current {
        crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionYes)
    } else {
        crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionNo)
    };
    let Some(recommended) = recommended else {
        return current_label.into_owned();
    };
    let auto = capability_auto_label();
    if editing && current != recommended {
        let recommended_label = if recommended {
            crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionYes)
        } else {
            crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionNo)
        };
        format!(
            "{} · {} {recommended_label} ({auto})",
            current_label,
            crate::i18n::t(crate::i18n::Msg::ProviderPanelRecommended)
        )
    } else {
        format!("{current_label} · ({auto})")
    }
}

/// Add a model to an EXISTING account (the 模型 tab's `a`). Optionally editing an
/// existing model in place (`edit_id` set → account is fixed, id preserved).
#[derive(Clone)]
struct ModelForm {
    account_ids: Vec<String>,
    /// Parallel to `account_ids`: whether that account still needs an api_key.
    needs_key: Vec<bool>,
    account_idx: usize,
    /// Empty string means follow the account default endpoint.
    endpoint_ids: Vec<String>,
    endpoint_idx: usize,
    /// Manual endpoint selection takes precedence over metadata recommendations.
    endpoint_touched: bool,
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
    /// Reserved modality metadata. These values may be saved from recommendations
    /// but are not selectable and are not consumed by the runtime yet.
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
    /// When set, this is an edit of an existing model id (account locked).
    edit_id: Option<String>,
    /// Candidate models fetched from remote endpoint or curated presets
    candidates: Vec<String>,
    candidate_models: Vec<UpstreamModel>,
    candidate_idx: usize,
    fetch_status: Option<String>,
    last_spec: Option<UpstreamListSpec>,
    capabilities: Option<ModelCapabilities>,
    capability_memo: HashMap<String, ModelCapabilities>,
    /// In-flight `GET /models` result. Shared so `Clone` (used on save) is cheap.
    fetch_rx: Arc<Mutex<Option<mpsc::Receiver<Result<Vec<UpstreamModel>, String>>>>>,
}

impl ModelForm {
    fn new_add(config: &Config, preferred: Option<&str>) -> Option<Self> {
        let account_ids = ProviderPanel::account_ids(config);
        if account_ids.is_empty() {
            return None;
        }
        // Preselect the drilled-into account (if any) so "add a model to THIS
        // account" is one keystroke, not a hunt through the ‹account› cycle.
        let account_idx = preferred
            .and_then(|p| account_ids.iter().position(|a| a == p))
            .unwrap_or(0);
        let needs_key = account_ids
            .iter()
            .map(|id| account_needs_key(config, id))
            .collect();
        let initial_endpoints = endpoint_choices(config, &account_ids[account_idx]);
        let mut form = Self {
            account_ids,
            needs_key,
            account_idx,
            endpoint_ids: initial_endpoints,
            endpoint_idx: 0,
            endpoint_touched: false,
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
        Some(Self {
            account_ids: vec![m.account.clone()],
            needs_key: vec![false], // account already exists; edit its key via 账号页
            account_idx: 0,
            endpoint_ids: endpoint_choices(config, &m.account),
            endpoint_idx: m
                .endpoint
                .as_deref()
                .and_then(|endpoint| {
                    endpoint_choices(config, &m.account)
                        .iter()
                        .position(|id| id == endpoint)
                })
                .unwrap_or(0),
            endpoint_touched: false,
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
        if self.endpoint_touched {
            return;
        }
        let Some(spec) = self.last_spec.as_ref() else {
            return;
        };
        let Some(route) = jeikcode_capabilities::provider::recommended_model_route(
            &spec.provider_id,
            &spec.base_url,
            self.model.trim(),
        ) else {
            return;
        };
        let account_id = self.account_id().to_string();
        let endpoint_id = config.provider_endpoints.iter().find_map(|(id, endpoint)| {
            (endpoint.account == account_id
                && endpoint.protocol == route.protocol
                && endpoint.base_url.trim_end_matches('/') == route.base_url.trim_end_matches('/'))
            .then_some(id.clone())
        });
        if let Some(endpoint_id) = endpoint_id {
            self.select_endpoint_by_id(&endpoint_id);
            self.last_spec = upstream_spec_for_account(
                config,
                self.account_id(),
                Some(&endpoint_id),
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
                self.candidates = models.iter().map(|model| model.id.clone()).collect();
                self.candidate_models = models;
                self.candidate_idx = 0;
                self.capability_memo.clear();
                self.capabilities = None;
                // Account was only a picker; once the catalog arrives, put the
                // caret on the model field so ↑↓ actually moves the highlight.
                if self.focus == ModelField::Account {
                    self.focus = ModelField::Model;
                }
                self.query_capabilities_for_current_model(true);
            }
            Ok(_) => {
                self.candidates.clear();
                self.candidate_models.clear();
                self.capability_memo.clear();
                self.capabilities = None;
                self.fetch_status =
                    Some(crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamEmpty).into_owned());
            }
            Err(e) => {
                self.candidates.clear();
                self.candidate_models.clear();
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
        let Some(spec) = upstream_spec_for_account(
            config,
            self.account_id(),
            self.selected_endpoint(),
            &self.api_key,
        ) else {
            self.candidates.clear();
            self.candidate_models.clear();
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
        self.fetch_status =
            Some(crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamLoading).into_owned());
        self.candidates.clear();
        self.candidate_models.clear();
        self.capability_memo.clear();
        self.capabilities = None;
        self.last_spec = Some(spec.clone());
        self.candidate_idx = 0;
        let (tx, rx) = mpsc::channel();
        if let Ok(mut g) = self.fetch_rx.lock() {
            *g = Some(rx);
        }
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let result = upstream_models::fetch_upstream_models(spec).await;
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
        self.endpoint_ids
            .get(self.endpoint_idx)
            .map(String::as_str)
            .filter(|endpoint| !endpoint.is_empty())
    }

    fn select_endpoint_by_id(&mut self, id: &str) -> bool {
        if let Some(idx) = self.endpoint_ids.iter().position(|endpoint| endpoint == id) {
            let changed = idx != self.endpoint_idx;
            self.endpoint_idx = idx;
            return changed;
        }
        false
    }

    fn endpoint_label(&self, config: &Config) -> String {
        self.endpoint_ids
            .get(self.endpoint_idx)
            .filter(|endpoint| !endpoint.is_empty())
            .map(|endpoint| endpoint_label(config, endpoint))
            .unwrap_or_else(|| {
                crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultValue).into_owned()
            })
    }

    /// Whether the currently-selected account still needs an api_key.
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

    fn select_account_by_id(&mut self, id: &str) -> bool {
        let Some(idx) = self.account_ids.iter().position(|account| account == id) else {
            return false;
        };
        let changed = idx != self.account_idx;
        self.account_idx = idx;
        if changed {
            self.endpoint_ids = Vec::new();
            self.endpoint_idx = 0;
            self.endpoint_touched = false;
        }
        // The ApiKey field appears/disappears with the account.
        if !self.fields().contains(&self.focus) {
            self.focus = ModelField::Account;
        }
        if changed && self.account_needs_key() && self.api_key.trim().is_empty() {
            self.focus = ModelField::ApiKey;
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
    EndpointAccount {
        form: EndpointForm,
    },
}

enum Mode {
    List,
    Add(AddForm),
    EditAccount(EditForm),
    Model(ModelForm),
    Endpoint(EndpointForm),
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
            let desc = if provider.default_endpoints.len() > 1 {
                format!("{proto} · {}", provider.default_endpoints.len())
            } else {
                proto.to_string()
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

fn endpoint_select_options(config: &Config, endpoint_ids: &[String]) -> Vec<SelectOption> {
    endpoint_ids
        .iter()
        .map(|id| {
            if id.is_empty() {
                let title =
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultValue).into_owned();
                return SelectOption {
                    key: String::new(),
                    title: title.clone(),
                    desc: String::new(),
                    search_text: format!("default {title}"),
                };
            }
            let endpoint = config.provider_endpoints.get(id);
            let title = endpoint_label(config, id);
            let desc = endpoint
                .map(|entry| entry.protocol.clone())
                .unwrap_or_default();
            let mut terms = vec![id.clone(), desc.clone(), title.clone()];
            if let Some(display_name) = endpoint.and_then(|entry| entry.display_name.as_deref()) {
                terms.push(display_name.to_string());
            }
            SelectOption {
                key: id.clone(),
                title,
                desc,
                search_text: terms.join(" "),
            }
        })
        .collect()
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
const ADD_ENDPOINT_ROW: &str = "\u{1}add-endpoint";

fn endpoint_choices(config: &Config, account_id: &str) -> Vec<String> {
    let mut ids = vec![String::new()];
    let mut named: Vec<_> = config
        .provider_endpoints
        .iter()
        .filter(|(_, endpoint)| endpoint.account == account_id)
        .map(|(id, _)| id.clone())
        .collect();
    named.sort();
    ids.extend(named);
    ids
}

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
                FormField::BaseUrl => form.base_url.push_str(clean),
                FormField::Name => form.name.push_str(clean),
                FormField::Provider | FormField::Preset => {}
            },
            Mode::EditAccount(form) => match form.focus {
                FormField::ApiKey => form.api_key.push_str(clean),
                FormField::BaseUrl => form.base_url.push_str(clean),
                FormField::Name | FormField::Provider | FormField::Preset => {}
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
            Mode::Endpoint(form) => match form.focus {
                EndpointField::BaseUrl => form.base_url.push_str(clean),
                EndpointField::Account | EndpointField::Protocol => {}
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
        }
    }

    /// Open directly into adding a model under an existing account.
    pub fn open_add_model(&mut self, config: &jeikcode_config::Config, wake_tx: WakeSender<()>) {
        self.tab = Tab::Models;
        if let Some(mut form) = ModelForm::new_add(config, None) {
            form.start_fetch(config, wake_tx);
            self.mode = Mode::Model(form);
        }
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

    fn endpoint_ids(config: &Config) -> Vec<String> {
        let mut ids: Vec<_> = config.provider_endpoints.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Ids for the current tab, filtered by the search query (matched against
    /// the id, vendor/preset, and model name).
    fn filtered_ids(&self, config: &Config) -> Vec<String> {
        let mut all = match self.tab {
            Tab::Accounts => Self::account_ids(config),
            Tab::Models => Self::model_ids(config),
            Tab::Endpoints => Self::endpoint_ids(config),
        };
        let models = config.logical_models();
        // Drill-in: on the Models tab, restrict to a single account when the
        // user entered via ↵ on an account row (Tab / Esc clears it).
        if self.tab == Tab::Models || self.tab == Tab::Endpoints {
            if let Some(acct) = &self.account_filter {
                all.retain(|id| match self.tab {
                    Tab::Models => models.get(id).is_some_and(|m| &m.account == acct),
                    Tab::Endpoints => config
                        .provider_endpoints
                        .get(id)
                        .is_some_and(|endpoint| &endpoint.account == acct),
                    Tab::Accounts => true,
                });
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
                    Tab::Endpoints => config.provider_endpoints.get(id).is_some_and(|endpoint| {
                        endpoint.account.to_lowercase().contains(&q)
                            || endpoint.protocol.to_lowercase().contains(&q)
                            || endpoint.base_url.to_lowercase().contains(&q)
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
            Tab::Endpoints => {
                if self.selected == ids.len() {
                    return Some(ADD_ENDPOINT_ROW.to_string());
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
            Tab::Endpoints => {
                Mode::Endpoint(EndpointForm::new(config, self.account_filter.as_deref()))
            }
        };
    }

    /// Persist a new account and its first endpoint through the shared setup service.
    fn save_add(
        &self,
        form: &AddForm,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Option<String> {
        let base_id = sanitize_account_name(form.name.trim());
        let base_url = if form.base_url.trim().is_empty() {
            form.provider()
                .default_base_url
                .unwrap_or_default()
                .to_string()
        } else {
            form.base_url.trim().to_string()
        };
        if base_id.is_empty() || base_url.is_empty() {
            return None;
        }
        let protocol = form.protocol().id.to_string();
        let api_key = form.api_key.trim().to_string();
        let endpoints = form.setup_endpoints(&base_id);
        let request = jeikcode_coding::provider_setup::ProviderSetupRequest {
            account: jeikcode_coding::provider_setup::ProviderSetupAccount {
                id: base_id.clone(),
                provider: Some(form.provider().id.to_string()),
                protocol: Some(protocol.clone()),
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

    fn save_endpoint(
        &self,
        form: &EndpointForm,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> bool {
        let Some(account_id) = form.account_id().map(str::to_string) else {
            return false;
        };
        let base_url = form.base_url.trim().to_string();
        if base_url.is_empty() {
            return false;
        }
        let protocol = provider_catalog::PROTOCOLS[form.protocol_idx]
            .id
            .to_string();
        let endpoint_id = form.id.clone();
        update_config_and_reload(
            ctx,
            renderer,
            ConfigReloadSelection::KeepCurrent,
            move |persisted| {
                if let Some(id) = endpoint_id {
                    let previous =
                        persisted
                            .provider_endpoints
                            .get(&id)
                            .cloned()
                            .ok_or_else(|| {
                                anyhow::anyhow!("endpoint `{id}` changed; reopen /provider")
                            })?;
                    if previous.account != account_id {
                        anyhow::bail!("cannot move an endpoint between accounts");
                    }
                    let mut updated = previous.clone();
                    updated.protocol = protocol.clone();
                    updated.base_url = base_url.clone();
                    persisted.provider_endpoints.insert(id.clone(), updated);
                    if persisted
                        .provider_accounts
                        .get(&account_id)
                        .is_some_and(|account| account.default_endpoint.as_deref() == Some(&id))
                    {
                        persisted.set_account_default_protocol(&account_id, &protocol);
                        persisted.set_account_default_base_url(&account_id, Some(base_url));
                    }
                } else {
                    let id = persisted.unique_endpoint_id(&format!("{account_id}-endpoint"), None);
                    persisted.provider_endpoints.insert(
                        id.clone(),
                        jeikcode_config::config::provider::ProviderEndpointConfig {
                            account: account_id.clone(),
                            protocol: protocol.clone(),
                            base_url: base_url.clone(),
                            display_name: None,
                            user_agent: None,
                            skip_tls_verify: false,
                            compat: Default::default(),
                        },
                    );
                    if persisted
                        .provider_accounts
                        .get(&account_id)
                        .is_some_and(|account| account.default_endpoint.is_none())
                    {
                        persisted
                            .provider_accounts
                            .get_mut(&account_id)
                            .expect("checked above")
                            .default_endpoint = Some(id);
                        persisted.set_account_default_protocol(&account_id, &protocol);
                        persisted.set_account_default_base_url(&account_id, Some(base_url));
                    }
                }
                Ok(())
            },
            |_| crate::i18n::t(crate::i18n::Msg::ProviderPanelEndpointSaved).into_owned(),
        )
        .is_some()
    }

    fn set_default_endpoint(
        &self,
        id: &str,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> bool {
        let id = id.to_string();
        update_config_and_reload(
            ctx,
            renderer,
            ConfigReloadSelection::KeepCurrent,
            move |persisted| {
                let endpoint = persisted
                    .provider_endpoints
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("endpoint `{id}` changed; reopen /provider"))?;
                let account_id = endpoint.account.clone();
                if let Some(account) = persisted.provider_accounts.get_mut(&account_id) {
                    account.default_endpoint = Some(id);
                }
                persisted.set_account_default_protocol(&account_id, &endpoint.protocol);
                persisted.set_account_default_base_url(&account_id, Some(endpoint.base_url));
                Ok(())
            },
            |_| crate::i18n::t(crate::i18n::Msg::ProviderPanelEndpointSaved).into_owned(),
        )
        .is_some()
    }

    /// Build an edit form pre-filled from the selected account.
    fn open_edit(config: &Config, id: &str) -> EditForm {
        let is_legacy =
            !config.provider_accounts.contains_key(id) && config.providers.contains_key(id);
        let configured_account = config.provider_accounts.get(id);
        let virtual_preset = false;
        let (base_url, provider) = if is_legacy {
            let p = config.providers.get(id);
            (
                p.and_then(|p| p.base_url.clone()),
                p.map(|p| p.provider_type.clone()).unwrap_or_default(),
            )
        } else {
            (
                configured_account.and_then(|a| a.base_url.clone()),
                configured_account
                    .map(|a| a.provider.clone())
                    .unwrap_or_else(|| id.to_string()),
            )
        };
        let effective_base_url = if is_legacy {
            base_url.or_else(|| {
                provider_preset::preset_or_compatible(&provider)
                    .default_base_url
                    .map(str::to_string)
            })
        } else {
            config
                .resolve_account_endpoint(id, None)
                .ok()
                .and_then(|endpoint| endpoint.base_url)
                .or(base_url)
                .or_else(|| {
                    provider_preset::preset_or_compatible(&provider)
                        .default_base_url
                        .map(str::to_string)
                })
        };
        let protocol_id = if is_legacy {
            provider_catalog::resolve_protocol(&provider)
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
                    provider_catalog::provider(&provider)
                        .map(|provider| provider.default_protocol.config_protocol())
                        .unwrap_or("chat-completions")
                })
        };
        let preset_idx = protocol_idx(protocol_id);
        let vendor_locked = false;
        EditForm {
            id: id.to_string(),
            is_legacy,
            materialize_provider: virtual_preset.then_some(provider),
            preset_idx,
            original_preset_idx: preset_idx,
            vendor_locked,
            protocol_locked: virtual_preset,
            api_key: String::new(),
            base_url: effective_base_url.unwrap_or_default(),
            // Locked accounts start on the only editable field.
            focus: if vendor_locked || virtual_preset {
                FormField::BaseUrl
            } else {
                FormField::Preset
            },
        }
    }

    /// Apply an account edit in place (blank fields keep the current value), save.
    fn save_edit(&self, form: &EditForm, ctx: &mut LoopCtx, renderer: &mut dyn Renderer) -> bool {
        let mut form = form.clone();
        let account_id = form.id.clone();
        update_config_and_reload(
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
                Self::apply_account_edit(&form, persisted);
                Ok(())
            },
            |_| {
                crate::i18n::t(crate::i18n::Msg::ProviderUpdated { name: &account_id }).into_owned()
            },
        )
        .is_some()
    }

    fn apply_account_edit(form: &EditForm, desired: &mut Config) {
        let api_key = form.api_key.trim();
        let base_url = form.base_url.trim();
        let protocol = form.protocol();
        let normalize_for = |protocol: &str, raw: &str| -> String {
            if provider_preset::ProviderType::from_alias(protocol)
                == Some(provider_preset::ProviderType::Gemini)
            {
                provider_preset::normalize_gemini_base_url(raw)
            } else {
                raw.to_string()
            }
        };
        // Protocol changes are applied directly. The provider identity stays
        // stable and only the account/default endpoint protocol is synchronized.
        let vendor_changed = !form.vendor_locked
            && !form.protocol_locked
            && form.preset_idx != form.original_preset_idx;
        if form.is_legacy {
            if let Some(p) = desired.providers.get_mut(&form.id) {
                if vendor_changed {
                    // 新配置统一保存标准协议名（chat-completions / responses / anthropic / gemini）。
                    p.provider_type = protocol.id.to_string();
                }
                if !api_key.is_empty() {
                    p.api_key = Some(api_key.to_string());
                }
                if !base_url.is_empty() {
                    p.base_url = Some(normalize_for(&p.provider_type, base_url));
                }
            }
        } else if desired.provider_accounts.contains_key(&form.id) {
            let provider = desired
                .provider_accounts
                .get(&form.id)
                .map(|account| account.provider.clone())
                .unwrap_or_default();
            let previous_base_url = desired
                .provider_accounts
                .get(&form.id)
                .and_then(|account| account.base_url.clone());
            desired.set_account_default_protocol(&form.id, protocol.id);
            if !api_key.is_empty() {
                if let Some(account) = desired.provider_accounts.get_mut(&form.id) {
                    account.api_key = Some(api_key.to_string());
                }
            }
            if !base_url.is_empty() {
                let normalized = normalize_for(protocol.id, base_url);
                let default = provider_catalog::provider(&provider)
                    .and_then(|provider| provider.default_base_url)
                    .or_else(|| {
                        provider_preset::legacy_preset(&provider).and_then(|p| p.default_base_url)
                    });
                let normalized_override =
                    (Some(normalized.as_str()) != default).then_some(normalized);
                if normalized_override != previous_base_url {
                    desired.set_account_default_base_url(&form.id, normalized_override);
                }
            }
        } else if let Some(original_provider) = &form.materialize_provider {
            let provider = original_provider.clone();
            let normalized = normalize_for(&provider, base_url);
            let provider_default =
                provider_preset::preset_or_compatible(&provider).default_base_url;
            desired.provider_accounts.insert(
                form.id.clone(),
                ProviderAccountConfig {
                    provider,
                    protocol: Some(protocol.id.to_string()),
                    display_name: None,
                    api_key: (!api_key.is_empty()).then(|| api_key.to_string()),
                    base_url: (!normalized.is_empty()
                        && Some(normalized.as_str()) != provider_default)
                        .then_some(normalized),
                    user_agent: None,
                    skip_tls_verify: false,
                    enterprise_url: None,
                    ephemeral: false,
                    compat: Default::default(),
                    ..Default::default()
                },
            );
        }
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
        let selected_endpoint = form.selected_endpoint().map(str::to_string);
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
                } else if self.tab == Tab::Endpoints {
                    if persisted
                        .models
                        .values()
                        .any(|model| model.endpoint.as_deref() == Some(&id))
                    {
                        anyhow::bail!("endpoint `{id}` is still referenced by a model");
                    }
                    if let Some(endpoint) = persisted.provider_endpoints.remove(&id) {
                        if let Some(account) =
                            persisted.provider_accounts.get_mut(&endpoint.account)
                        {
                            if account.default_endpoint.as_deref() == Some(&id) {
                                account.protocol = Some(endpoint.protocol);
                                account.base_url = Some(endpoint.base_url);
                                account.default_endpoint = None;
                            }
                        }
                    }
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
                            SelectTarget::EndpointAccount { form } => Mode::Endpoint(form),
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
                                    opened_from_list,
                                } => {
                                    form.select_provider_by_id(&chosen_key);
                                    if opened_from_list && form.name.trim().is_empty() {
                                        form.focus = FormField::Name;
                                    } else {
                                        form.focus = FormField::Provider;
                                    }
                                    Mode::Add(form)
                                }
                                SelectTarget::ModelAccount { mut form } => {
                                    if form.select_account_by_id(&chosen_key) {
                                        form.endpoint_ids =
                                            endpoint_choices(&ctx.config, form.account_id());
                                        form.endpoint_idx = 0;
                                        form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                                    }
                                    Mode::Model(form)
                                }
                                SelectTarget::ModelEndpoint { mut form } => {
                                    form.endpoint_touched = true;
                                    if form.select_endpoint_by_id(&chosen_key) {
                                        form.start_fetch(&ctx.config, ctx.wake_tx.clone());
                                    }
                                    Mode::Model(form)
                                }
                                SelectTarget::EndpointAccount { mut form } => {
                                    form.select_account_by_id(&chosen_key);
                                    Mode::Endpoint(form)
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

        // ── Add form ──
        if let Mode::Add(form) = &mut self.mode {
            let mut open_provider_picker: Option<String> = None;
            match code {
                KeyCode::Esc => {
                    self.mode = Mode::List;
                }
                KeyCode::Tab | KeyCode::Down => form.advance_focus(true),
                KeyCode::BackTab | KeyCode::Up => form.advance_focus(false),
                KeyCode::Left if form.focus == FormField::Preset => form.cycle_preset(false),
                KeyCode::Right if form.focus == FormField::Preset => form.cycle_preset(true),
                KeyCode::Char(' ')
                    if form.focus == FormField::Provider && form.providers.len() > 1 =>
                {
                    open_provider_picker = Some(String::new());
                }
                KeyCode::Char(c) if form.focus == FormField::Provider => {
                    if form.providers.len() > 1
                        && crate::input::key_action::typable_char(code, mods) == Some(c)
                    {
                        open_provider_picker = Some(c.to_string());
                    }
                }
                KeyCode::Char(c) => match form.focus {
                    FormField::Name => form.name.push(c),
                    FormField::BaseUrl => form.base_url.push(c),
                    FormField::ApiKey => form.api_key.push(c),
                    _ => {}
                },
                KeyCode::Backspace => match form.focus {
                    FormField::Name => {
                        form.name.pop();
                    }
                    FormField::BaseUrl => {
                        form.base_url.pop();
                    }
                    FormField::ApiKey => {
                        form.api_key.pop();
                    }
                    _ => {}
                },
                KeyCode::Enter => {
                    if form.focus == FormField::Provider && form.providers.len() > 1 {
                        open_provider_picker = Some(String::new());
                    } else {
                        let is_last = form.fields().last().copied() == Some(form.focus);
                        if is_last {
                            let form = form.clone();
                            if let Some(account_id) = self.save_add(&form, ctx, renderer) {
                                self.show_models_for_account(&account_id);
                            } else {
                                // Save refused (missing endpoint): keep editing.
                                self.mode = Mode::Add(form);
                            }
                        } else {
                            // Enter behaves like Tab: advance to the next field.
                            form.advance_focus(true);
                        }
                    }
                }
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

        // ── Edit account ──
        if let Mode::EditAccount(form) = &mut self.mode {
            match code {
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Tab | KeyCode::Down => form.advance_focus(true),
                KeyCode::BackTab | KeyCode::Up => form.advance_focus(false),
                KeyCode::Left if form.focus == FormField::Preset => form.cycle_preset(false),
                KeyCode::Right if form.focus == FormField::Preset => form.cycle_preset(true),
                KeyCode::Char(c) => match form.focus {
                    FormField::ApiKey => form.api_key.push(c),
                    FormField::BaseUrl => form.base_url.push(c),
                    _ => {}
                },
                KeyCode::Backspace => match form.focus {
                    FormField::ApiKey => {
                        form.api_key.pop();
                    }
                    FormField::BaseUrl => {
                        form.base_url.pop();
                    }
                    _ => {}
                },
                KeyCode::Enter => {
                    let is_last = form.fields().last().copied() == Some(form.focus);
                    if is_last {
                        let form = form.clone();
                        if self.save_edit(&form, ctx, renderer) {
                            return Ok(ModalAction::Close);
                        }
                        self.mode = Mode::EditAccount(form);
                    } else {
                        // Enter behaves like Tab: advance to the next field.
                        form.advance_focus(true);
                    }
                }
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
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Up if form.focus == ModelField::Model => {
                    let candidates = form.filtered_candidates();
                    if !candidates.is_empty() {
                        form.candidate_idx = form.candidate_idx.saturating_sub(1);
                    } else {
                        form.advance_focus(false);
                    }
                }
                KeyCode::Down if form.focus == ModelField::Model => {
                    let candidates = form.filtered_candidates();
                    if !candidates.is_empty() {
                        if form.candidate_idx + 1 < candidates.len() {
                            form.candidate_idx += 1;
                        }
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
                KeyCode::Char(' ')
                    if form.focus == ModelField::Account && form.account_ids.len() > 1 =>
                {
                    open_picker = Some((false, String::new()));
                }
                KeyCode::Char(' ')
                    if form.focus == ModelField::Endpoint && form.endpoint_ids.len() > 1 =>
                {
                    open_picker = Some((true, String::new()));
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
                        if form.endpoint_ids.len() > 1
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
                    } else if form.focus == ModelField::Endpoint && form.endpoint_ids.len() > 1 {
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
                        let current = form.endpoint_ids.get(form.endpoint_idx).cloned();
                        let items = endpoint_select_options(&ctx.config, &form.endpoint_ids);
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

        // ── Add / edit endpoint ──
        if let Mode::Endpoint(form) = &mut self.mode {
            let mut open_account_picker: Option<String> = None;
            match code {
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Tab | KeyCode::Down => form.advance_focus(true),
                KeyCode::BackTab | KeyCode::Up => form.advance_focus(false),
                KeyCode::Left if form.focus == EndpointField::Protocol => {
                    form.cycle_protocol(false)
                }
                KeyCode::Right if form.focus == EndpointField::Protocol => {
                    form.cycle_protocol(true)
                }
                KeyCode::Char(' ')
                    if form.focus == EndpointField::Account && form.account_ids.len() > 1 =>
                {
                    open_account_picker = Some(String::new());
                }
                KeyCode::Char(c) if form.focus == EndpointField::Account => {
                    if form.account_ids.len() > 1
                        && crate::input::key_action::typable_char(code, mods) == Some(c)
                    {
                        open_account_picker = Some(c.to_string());
                    }
                }
                KeyCode::Char(c) if form.focus == EndpointField::BaseUrl => form.base_url.push(c),
                KeyCode::Backspace if form.focus == EndpointField::BaseUrl => {
                    form.base_url.pop();
                }
                KeyCode::Enter => {
                    if form.focus == EndpointField::Account && form.account_ids.len() > 1 {
                        open_account_picker = Some(String::new());
                    } else {
                        let is_last = form.fields().last().copied() == Some(form.focus);
                        if is_last {
                            let form = form.clone();
                            if self.save_endpoint(&form, ctx, renderer) {
                                return Ok(ModalAction::Close);
                            }
                            self.mode = Mode::Endpoint(form);
                        } else {
                            form.advance_focus(true);
                        }
                    }
                }
                _ => {}
            }
            if let Some(initial_query) = open_account_picker {
                if let Mode::Endpoint(form) = std::mem::replace(&mut self.mode, Mode::List) {
                    let current = form.account_id().map(str::to_string);
                    let items = account_select_options(&ctx.config, &form.account_ids);
                    let picker = SearchableSelect::new(
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelPickAccountTitle),
                        items,
                        current,
                        initial_query,
                    );
                    self.mode = Mode::Select {
                        picker,
                        target: Box::new(SelectTarget::EndpointAccount { form }),
                    };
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
            // ← / → jump to that tab; Tab / Shift-Tab toggle (cycle) so you're
            // never stuck. A manual tab switch drops the account drill-in filter
            // (show all) — the search box has no cursor, so arrows are free here.
            KeyCode::Left => self.switch_tab(Tab::Accounts),
            KeyCode::Right => self.switch_tab(Tab::Models),
            KeyCode::Tab | KeyCode::BackTab => {
                let next = match self.tab {
                    Tab::Accounts => Tab::Models,
                    Tab::Models => Tab::Endpoints,
                    Tab::Endpoints => Tab::Accounts,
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
                if let Some(id) = self.selected_id(&ctx.config).filter(|i| {
                    i != ADD_PROVIDER_ROW && i != ADD_MODEL_ROW && i != ADD_ENDPOINT_ROW
                }) {
                    self.mode = match self.tab {
                        Tab::Accounts => Mode::EditAccount(Self::open_edit(&ctx.config, &id)),
                        Tab::Models => match ModelForm::new_edit(&ctx.config, &id) {
                            Some(mut f) => {
                                f.start_fetch(&ctx.config, ctx.wake_tx.clone());
                                Mode::Model(f)
                            }
                            None => Mode::List,
                        },
                        Tab::Endpoints => EndpointForm::edit(&ctx.config, &id)
                            .map(Mode::Endpoint)
                            .unwrap_or(Mode::List),
                    };
                }
            }
            // Ctrl+D twice: the first press arms the selected logical row; the
            // second deletes it without leaving the list for a confirmation UI.
            // Match Unix-raw `\u{4}` as well as CONTROL+'d' — otherwise Linux
            // arms nothing and the byte falls through into the search filter.
            code if crate::input::key_action::is_ctrl_letter(code, mods, 'd') => {
                if let Some(id) = self.selected_id(&ctx.config).filter(|i| {
                    i != ADD_PROVIDER_ROW && i != ADD_MODEL_ROW && i != ADD_ENDPOINT_ROW
                }) {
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
                        // Drill into the account: switch to the Models tab
                        // filtered to just this account. Manual Tab / Esc clears
                        // the filter to show all models again.
                        Tab::Accounts => {
                            self.tab = Tab::Models;
                            self.account_filter = Some(id);
                            self.query.clear();
                            self.selected = 0;
                        }
                        Tab::Endpoints if id == ADD_ENDPOINT_ROW => {
                            self.mode = Mode::Endpoint(EndpointForm::new(
                                &ctx.config,
                                self.account_filter.as_deref(),
                            ));
                        }
                        Tab::Endpoints => {
                            if self.set_default_endpoint(&id, ctx, renderer) {
                                return Ok(ModalAction::Close);
                            }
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
        let t2 = tab_chip(
            &crate::i18n::t(crate::i18n::Msg::ProviderPanelTabEndpoints),
            self.tab == Tab::Endpoints,
        );
        items.push((format!("{t0}   {t1}   {t2}"), String::new()));
        if self.tab != Tab::Endpoints || !matches!(self.mode, Mode::List) {
            items.push((String::new(), String::new()));
        }

        let mut selected = items.len(); // nothing highlighted by default
        let hint: String; // Assigned once per match arm below.
                          // Forms use the box-less `PluginInfo` layout; account/model lists use
                          // the bordered search box, while endpoints use compact single-line rows.
        let mut kind = MenuKind::PluginInfo;
        let list_header_rows = if self.tab == Tab::Endpoints {
            2
        } else {
            LIST_HEADER_ROWS
        };
        let mut buf = String::new();

        match &self.mode {
            Mode::List => {
                kind = if self.tab == Tab::Endpoints {
                    MenuKind::ProviderEndpoints
                } else {
                    MenuKind::Plugin
                };
                buf = self.query.clone();
                // Accounts/models keep a blank separator around the search box.
                // Endpoints use a compact header so the list grows with its rows.
                if self.tab == Tab::Endpoints {
                    items.push((self.query.clone(), String::new()));
                } else {
                    items.push((self.query.clone(), String::new()));
                    items.push((String::new(), String::new()));
                }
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
                            // 0-model providers show just the name; configured
                            // ones show "vendor · N 模型 [默认]".
                            let desc = if count == 0 {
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
                                let model_count =
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelModelCount {
                                        count,
                                    });
                                format!("{vendor} · {model_count}{mark}")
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
                                    format!("{} · {}{}", m.account, name, mark)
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
                    Tab::Endpoints => {
                        let ids = self.filtered_ids(&ctx.config);
                        for id in &ids {
                            let Some(endpoint) = ctx.config.provider_endpoints.get(id) else {
                                continue;
                            };
                            let is_default = ctx
                                .config
                                .provider_accounts
                                .get(&endpoint.account)
                                .is_some_and(|account| {
                                    account.default_endpoint.as_deref() == Some(id)
                                });
                            let mark = if is_default {
                                format!(
                                    "  ● [{}]",
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultBadge)
                                )
                            } else {
                                String::new()
                            };
                            items.push((
                                if endpoint.base_url.trim().is_empty() {
                                    id.clone()
                                } else {
                                    endpoint.base_url.clone()
                                },
                                format!("{} · {}{}", endpoint.account, endpoint.protocol, mark),
                            ));
                        }
                        items.push((
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelAddEndpointRow)
                                .into_owned(),
                            String::new(),
                        ));
                        hint = if let Some(account) = &self.account_filter {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelFilteredEndpointsHint {
                                account,
                            })
                            .into_owned()
                        } else {
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelEndpointsHint)
                                .into_owned()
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
            Mode::Endpoint(form) => {
                let field_row = |label: &str, value: String, focused: bool| {
                    let marker = if focused { "▸ " } else { "  " };
                    (format!("{marker}{label}: {value}"), String::new())
                };
                let title = if form.id.is_some() {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelEditEndpointTitle {
                        id: &form.base_url,
                    })
                    .into_owned()
                } else {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelAddEndpointTitle).into_owned()
                };
                items.push((title, String::new()));
                items.push((String::new(), String::new()));
                let account_value = if form.account_ids.len() > 1 {
                    format!(
                        "{}   ({})",
                        form.account_id().unwrap_or(""),
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelSearchHint)
                    )
                } else {
                    form.account_id().unwrap_or("").to_string()
                };
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldAccount),
                    account_value,
                    form.focus == EndpointField::Account,
                ));
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldProtocol),
                    provider_catalog::PROTOCOLS[form.protocol_idx]
                        .display_name
                        .to_string(),
                    form.focus == EndpointField::Protocol,
                ));
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldBaseUrl),
                    form.base_url.clone(),
                    form.focus == EndpointField::BaseUrl,
                ));
                hint = crate::i18n::t(crate::i18n::Msg::ProviderPanelEndpointFormHint).into_owned();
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
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldProvider),
                    if form.providers.len() > 1 {
                        format!(
                            "{}   ({})",
                            if form.provider().id == "custom" {
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider)
                                    .into_owned()
                            } else {
                                form.provider().display_name.to_string()
                            },
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelSearchHint)
                        )
                    } else if form.provider().id == "custom" {
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelCustomProvider).into_owned()
                    } else {
                        form.provider().display_name.to_string()
                    },
                    form.focus == FormField::Provider,
                ));
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldProtocol),
                    format!(
                        "‹ {} ›   ({})",
                        form.protocol_label(),
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelSwitchHint)
                    ),
                    form.focus == FormField::Preset,
                ));
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldBaseUrl),
                    form.base_url.clone(),
                    form.focus == FormField::BaseUrl,
                ));
                let masked = "•".repeat(form.api_key.chars().count());
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldApiKey),
                    masked,
                    form.focus == FormField::ApiKey,
                ));
                // Account-only form — model/window/default moved to the 模型 tab.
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
                let protocol_label = crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldProtocol);
                if form.vendor_locked || form.protocol_locked {
                    // Gateway-managed accounts lock protocol + key; curated
                    // preset rows lock only the protocol.
                    let locked_label = crate::i18n::t(crate::i18n::Msg::ProviderPanelLocked);
                    items.push((
                        format!(
                            "  {protocol_label}: {} {locked_label}",
                            form.protocol_label()
                        ),
                        String::new(),
                    ));
                } else {
                    items.push(field_row(
                        &protocol_label,
                        format!(
                            "‹ {} ›   ({})",
                            form.protocol_label(),
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelSwitchHint)
                        ),
                        form.focus == FormField::Preset,
                    ));
                }
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldBaseUrl),
                    form.base_url.clone(),
                    form.focus == FormField::BaseUrl,
                ));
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
                                "{}   ({})",
                                form.account_id(),
                                crate::i18n::t(crate::i18n::Msg::ProviderPanelSearchHint)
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
                    if form.endpoint_ids.len() > 1 {
                        format!(
                            "{}   ({})",
                            form.endpoint_label(&ctx.config),
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelSearchHint)
                        )
                    } else {
                        form.endpoint_label(&ctx.config)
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
                if let Some(status) = &form.fetch_status {
                    items.push((format!("    {status}"), String::new()));
                }
                let (start, window, total) = form.visible_candidates();
                if total > 0 {
                    let highlight = form.candidate_idx.min(total - 1);
                    let count_hint = if total > window.len() {
                        format!(
                            "   ({}/{} · {} )",
                            highlight + 1,
                            total,
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamPickHint)
                        )
                    } else {
                        format!(
                            "   ({})",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamPickHint)
                        )
                    };
                    items.push((
                        format!(
                            "    [{}]{count_hint}",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelUpstreamListLabel)
                        ),
                        String::new(),
                    ));
                    for (i, s) in window.iter().enumerate() {
                        let abs = start + i;
                        let marker = if abs == highlight { "▸ " } else { "  " };
                        items.push((format!("      {marker}{s}"), String::new()));
                    }
                }
                let editing = form.edit_id.is_some();
                let capabilities = form.capabilities.as_ref();
                let win = if form.window.is_empty() {
                    format!(
                        "({})",
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultValue)
                    )
                } else {
                    form.window.clone()
                };
                let win = capabilities.map_or_else(
                    || win.clone(),
                    |capabilities| {
                        capability_number_label(
                            &win,
                            capabilities.context_window,
                            capabilities.context_window_source,
                            editing,
                        )
                    },
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldWindow),
                    win,
                    form.focus == ModelField::Window,
                ));
                let max_tokens = if form.max_tokens.is_empty() {
                    format!(
                        "({})",
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelDefaultValue)
                    )
                } else {
                    form.max_tokens.clone()
                };
                let max_tokens = capabilities.map_or_else(
                    || max_tokens.clone(),
                    |capabilities| {
                        capability_number_label(
                            &max_tokens,
                            capabilities.max_output_tokens,
                            capabilities.max_output_tokens_source,
                            editing,
                        )
                    },
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldMaxTokens),
                    max_tokens,
                    form.focus == ModelField::MaxTokens,
                ));
                let vision = if form.supports_vision {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionYes).into_owned()
                } else {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionNo).into_owned()
                };
                let vision = capabilities.map_or_else(
                    || vision.clone(),
                    |capabilities| {
                        capability_bool_label(
                            form.supports_vision,
                            capabilities.supports_vision,
                            capabilities.supports_vision_source,
                            editing,
                        )
                    },
                );
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldSupportsVision),
                    vision,
                    form.focus == ModelField::SupportsVision,
                ));
                for label in [
                    crate::i18n::Msg::ProviderPanelFieldSupportsVideo,
                    crate::i18n::Msg::ProviderPanelFieldSupportsAudio,
                    crate::i18n::Msg::ProviderPanelFieldSupportsRichMedia,
                ] {
                    items.push(field_row(&crate::i18n::t(label), "[—]".into(), false));
                }
                let reasoning = if form.reasoning_model {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelReasoningYes).into_owned()
                } else {
                    crate::i18n::t(crate::i18n::Msg::ProviderPanelReasoningNo).into_owned()
                };
                let reasoning = capabilities.map_or_else(
                    || reasoning.clone(),
                    |capabilities| {
                        let recommended = capabilities.reasoning_model;
                        let auto = capability_auto_label();
                        match recommended {
                            Some(value) if editing && value != form.reasoning_model => {
                                let label = if value {
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelReasoningYes)
                                } else {
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelReasoningNo)
                                };
                                format!(
                                    "{reasoning} · {} {label} ({auto})",
                                    crate::i18n::t(crate::i18n::Msg::ProviderPanelRecommended)
                                )
                            }
                            Some(_) => format!("{reasoning} · ({auto})"),
                            None => reasoning.clone(),
                        }
                    },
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
                    let history_label = if history_value {
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionYes).into_owned()
                    } else {
                        crate::i18n::t(crate::i18n::Msg::ProviderPanelVisionNo).into_owned()
                    };
                    let history = if form.reasoning_history_touched {
                        history_label
                    } else {
                        format!("{}  ({})", history_label, capability_auto_label())
                    };
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldReasoningHistory),
                        history,
                        form.focus == ModelField::ReasoningHistory,
                    ));
                    let effort_value = form.effective_reasoning_effort();
                    let show_auto =
                        form.reasoning_effort.trim().is_empty() || !form.reasoning_effort_touched;
                    let auto_note = if show_auto {
                        format!("  ({})", capability_auto_label())
                    } else {
                        String::new()
                    };
                    items.push(field_row(
                        &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldReasoningEffort),
                        format!(
                            "‹ {effort_value} ›{auto_note}   ({})",
                            crate::i18n::t(crate::i18n::Msg::ProviderPanelSwitchHint)
                        ),
                        form.focus == ModelField::ReasoningEffort,
                    ));
                }
                items.push(field_row(
                    &crate::i18n::t(crate::i18n::Msg::ProviderPanelFieldMakeDefault),
                    if form.make_default { "[✓]" } else { "[ ]" }.to_string(),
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
    fn apply_fetch_result_fills_candidates_and_jumps_to_model_field() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoint_ids: vec![String::new()],
            endpoint_idx: 0,
            endpoint_touched: false,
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
            last_spec: None,
            capabilities: None,
            capability_memo: HashMap::new(),
            fetch_rx: Arc::new(Mutex::new(None)),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        *form.fetch_rx.lock().unwrap() = Some(rx);
        tx.send(Ok(vec![
            UpstreamModel {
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
            UpstreamModel {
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
        ]))
        .unwrap();
        assert!(form.apply_fetch_result());
        assert_eq!(form.candidates, vec!["grok-4.6", "grok-4.5"]);
        assert_eq!(form.focus, ModelField::Model);
        assert!(form.fetch_status.as_deref().unwrap().contains("2"));
    }

    #[test]
    fn apply_fetch_result_failure_keeps_list_empty_and_shows_error() {
        let mut form = ModelForm {
            account_ids: vec!["acc".into()],
            needs_key: vec![false],
            account_idx: 0,
            endpoint_ids: vec![String::new()],
            endpoint_idx: 0,
            endpoint_touched: false,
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
            endpoint_ids: vec![String::new()],
            endpoint_idx: 0,
            endpoint_touched: false,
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
            endpoint_ids: vec![String::new()],
            endpoint_idx: 0,
            endpoint_touched: false,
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
    fn add_form_is_custom_provider_with_protocol_toggle() {
        let mut f = AddForm::new();
        // Fully-custom: name, protocol, base_url, api_key; base_url starts blank.
        assert_eq!(
            f.fields(),
            vec![
                FormField::Name,
                FormField::Provider,
                FormField::Preset,
                FormField::BaseUrl,
                FormField::ApiKey,
            ]
        );
        assert!(f.base_url.is_empty());
        assert_eq!(f.protocol().id, "chat-completions");
        f.cycle_preset(true);
        assert_eq!(f.protocol_label(), "OpenAI Responses");
        assert_eq!(f.protocol().id, "responses");
        f.cycle_preset(true);
        assert_eq!(f.protocol_label(), "Anthropic Messages");
        assert_eq!(f.protocol().id, "anthropic");
        f.cycle_preset(true);
        assert_eq!(f.protocol_label(), "Gemini generateContent");
        assert_eq!(f.protocol().id, "gemini");
        f.cycle_preset(true);
        assert_eq!(f.protocol_label(), "OpenAI Chat Completions");

        // 切换为 Gemini 时，`/v1` 自动替换为 `/v1beta`，纯主机名自动补齐 `/v1beta`。
        f.base_url = "http://127.0.0.1:3425/v1".into();
        f.cycle_preset(false);
        assert_eq!(f.protocol_label(), "Gemini generateContent");
        assert_eq!(f.base_url, "http://127.0.0.1:3425/v1beta");

        let mut cmd = AddForm::new();
        while cmd.provider().id != "command-code" {
            cmd.cycle_provider(true);
        }
        cmd.base_url = "https://relay.example/v1".into();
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
        edit.cycle_preset(false);
        assert_eq!(edit.protocol_label(), "Gemini generateContent");
        assert_eq!(edit.base_url, "http://127.0.0.1:3425/v1beta");
        ProviderPanel::apply_account_edit(&edit, &mut cfg);
        assert_eq!(
            cfg.provider_accounts["local"].base_url.as_deref(),
            Some("http://127.0.0.1:3425/v1beta")
        );

        // 自定义版本后缀（如 `/v3`）切换为 Gemini 时保持原样，不追加 `/v1beta`
        f.cycle_preset(true);
        assert_eq!(f.protocol_label(), "OpenAI Chat Completions");
        f.base_url = "http://127.0.0.1:3425/v3".into();
        f.cycle_preset(false);
        assert_eq!(f.protocol_label(), "Gemini generateContent");
        assert_eq!(f.base_url, "http://127.0.0.1:3425/v3");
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
        assert_eq!(leg.base_url, "https://legacy/v1");
        // Protocol toggle pre-filled from the wire (openai → OpenAI-compatible),
        // and original == preset so a no-op edit won't rewrite the real provider.
        assert_eq!(leg.protocol_label(), "OpenAI Chat Completions");
        assert_eq!(leg.preset_idx, leg.original_preset_idx);
        let acc = ProviderPanel::open_edit(&cfg, "acc");
        assert!(!acc.is_legacy);
        assert_eq!(acc.base_url, "https://mirror/v1");
        assert!(acc.api_key.is_empty()); // blank = keep existing
                                         // deepseek is openai-wire → OpenAI-compatible toggle.
        assert_eq!(acc.protocol_label(), "OpenAI Chat Completions");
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
        assert_eq!(edit.base_url, "https://api.openai.com/v1");
        assert!(edit.materialize_provider.is_none());
        ProviderPanel::apply_account_edit(&edit, &mut cfg);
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
        // Edit: account locked; model + window pre-filled; id preserved.
        let edit = ModelForm::new_edit(&cfg, "acc/m").unwrap();
        assert!(!edit.fields().contains(&ModelField::Account));
        assert!(edit.fields().contains(&ModelField::ReasoningModel));
        assert_eq!(edit.model, "deepseek-chat");
        assert_eq!(edit.window, "131072");
        assert_eq!(edit.edit_id.as_deref(), Some("acc/m"));
    }

    #[test]
    fn paste_routes_to_account_and_model_form_fields() {
        let mut panel = ProviderPanel::open();

        let mut add = AddForm::new();
        add.focus = FormField::BaseUrl;
        panel.mode = Mode::Add(add);
        panel.apply_paste_text("  https://api.example.test/v1\r\nignored");
        let Mode::Add(add) = &panel.mode else {
            panic!("expected add-account form");
        };
        assert_eq!(add.base_url, "https://api.example.test/v1");

        panel.apply_paste_text("\n\n  /with-leading-newlines\r\nignored");
        let Mode::Add(add) = &panel.mode else {
            panic!("expected add-account form");
        };
        assert_eq!(
            add.base_url,
            "https://api.example.test/v1/with-leading-newlines"
        );

        let mut edit = EditForm {
            id: "account".into(),
            is_legacy: false,
            materialize_provider: None,
            preset_idx: protocol_idx("chat-completions"),
            original_preset_idx: protocol_idx("chat-completions"),
            vendor_locked: false,
            protocol_locked: false,
            api_key: String::new(),
            base_url: String::new(),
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

        let mut form = AddForm::new();
        assert!(form.select_provider_by_id("command-code"));
        assert_eq!(form.provider().id, "command-code");
        assert_eq!(
            form.base_url,
            form.provider().default_base_url.unwrap_or_default()
        );
        // 切换回另一个提供商且未手动修改 base_url 时，自动更新为新提供商默认地址；
        // 手动填写了自定义 URL 时则保留用户值。
        let custom_url = "https://my-proxy.example/v1";
        form.base_url = custom_url.into();
        assert!(form.select_provider_by_id("custom"));
        assert_eq!(form.base_url, custom_url);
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
            "Select account",
            acc_opts,
            Some("prod-gateway".into()),
            "".into(),
        );
        acc_picker.push_str("deepseek");
        assert_eq!(acc_picker.selected_option().unwrap().key, "backup");

        let ep_opts = endpoint_select_options(&cfg, &[String::new(), "prod-ep-1".into()]);
        let mut ep_picker =
            SearchableSelect::new("Select endpoint", ep_opts, Some(String::new()), "".into());
        ep_picker.push_str("us west");
        assert_eq!(ep_picker.selected_option().unwrap().key, "prod-ep-1");

        let mut model = ModelForm::new_add(&cfg, Some("prod-gateway")).unwrap();
        let initial_endpoints = model.endpoint_ids.clone();
        // 选中相同账号不应清空已选端点列表。
        assert!(!model.select_account_by_id("prod-gateway"));
        assert_eq!(model.endpoint_ids, initial_endpoints);
        // 选中不同账号时清空端点列表等待重加载。
        assert!(model.select_account_by_id("backup"));
        assert!(model.endpoint_ids.is_empty());
    }
}
