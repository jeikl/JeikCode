// crates/jeikcode-tuix/src/modals/model_picker.rs
//
// `/model` modal — provider list picker.
//
// Holds the provider list sorted alphabetically with the current default
// first. Up/Down navigates, Enter selects (persists to config + notifies
// agent), Esc cancels, printable chars + Backspace edit the filter query.
// Renders as a MenuPayload above the input box.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use jeikcode_config::config::{provider_catalog, Config};
use jeikcode_daemon::ProviderActivityState;

use super::provider_panel::ProviderPanel;
use super::{Modal, ModalAction};
use crate::event_loop::commands::active_model_provider_and_endpoint;
use crate::event_loop::{apply_session_model_switch, build_status, Buffer, LoopCtx};
use crate::render::{MenuKind, MenuPayload, Renderer, UiLine};
use crate::state::UiState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelCycleDirection {
    Next,
    Previous,
}

/// Map the global model-cycle shortcuts without stealing other modified
/// function keys from the host terminal or future bindings.
pub(crate) fn model_cycle_direction(
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Option<ModelCycleDirection> {
    match (code, modifiers) {
        (KeyCode::F(2), KeyModifiers::NONE) => Some(ModelCycleDirection::Next),
        (KeyCode::F(2), KeyModifiers::SHIFT) => Some(ModelCycleDirection::Previous),
        _ => None,
    }
}

/// 名称字母序比较（忽略大小写，原串兜底），与 WebUI `localeCompare` 兜底一致。
fn cmp_label_ci(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// 对齐 `webui/src/lib/modelSort.ts` 的 `compareActivityOrder`：
/// 1. 当前选中项优先；
/// 2. 刚好新增且尚未使用的项（`use_count == 0 && created_at > latest_used_ts`）紧随选中项之后（按 `created_at` 降序）；
/// 3. 其余按使用次数（`use_count`）降序；
/// 4. 最近使用时间（`last_used_at`）降序；
/// 5. 最近创建时间（`created_at`）降序；
/// 6. 名称字母序（忽略大小写）稳定兜底。
#[allow(clippy::too_many_arguments)]
fn compare_activity_order_ci(
    a_selected: bool,
    a_use_count: Option<u64>,
    a_used: Option<i64>,
    a_created: Option<i64>,
    a_label: &str,
    b_selected: bool,
    b_use_count: Option<u64>,
    b_used: Option<i64>,
    b_created: Option<i64>,
    b_label: &str,
    latest_used_ts: i64,
) -> Ordering {
    let cutoff = latest_used_ts.max(0);
    let a_uses = a_use_count.unwrap_or(0);
    let b_uses = b_use_count.unwrap_or(0);
    let a_created_ts = a_created.unwrap_or(0).max(0);
    let b_created_ts = b_created.unwrap_or(0).max(0);
    let a_fresh = !a_selected && a_uses == 0 && a_created_ts > cutoff;
    let b_fresh = !b_selected && b_uses == 0 && b_created_ts > cutoff;
    b_selected
        .cmp(&a_selected)
        .then_with(|| b_fresh.cmp(&a_fresh))
        .then_with(|| {
            if a_fresh && b_fresh {
                b_created_ts.cmp(&a_created_ts)
            } else {
                b_uses
                    .cmp(&a_uses)
                    .then_with(|| b_used.unwrap_or(0).max(0).cmp(&a_used.unwrap_or(0).max(0)))
                    .then_with(|| b_created_ts.cmp(&a_created_ts))
            }
        })
        .then_with(|| cmp_label_ci(a_label, b_label))
}

/// `F2`/`Shift+F2` 快捷切换使用稳定字母序，避免每次切换更新使用次数后循环顺序抖动。
fn stable_grouped_selection_ids(config: &Config) -> Vec<String> {
    let models = config.logical_models();
    let mut ids: Vec<String> = models.keys().cloned().collect();
    ids.sort_by(|a, b| {
        let ka = models
            .get(a)
            .map(|m| (m.account.as_str(), m.model.as_str(), a.as_str()))
            .unwrap_or((a.as_str(), "", a.as_str()));
        let kb = models
            .get(b)
            .map(|m| (m.account.as_str(), m.model.as_str(), b.as_str()))
            .unwrap_or((b.as_str(), "", b.as_str()));
        cmp_label_ci(ka.0, kb.0)
            .then_with(|| cmp_label_ci(ka.1, kb.1))
            .then_with(|| ka.2.cmp(kb.2))
    });
    ids
}

/// 按 WebUI 提供商与模型动态排序规则返回选择 id 列表（同提供商模型聚合在一起）。
fn grouped_selection_ids_with_activity(
    config: &Config,
    activity: &ProviderActivityState,
) -> Vec<String> {
    let models = config.logical_models();
    let current = config.effective_model_selection().unwrap_or_default();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, model) in &models {
        groups
            .entry(model.account.clone())
            .or_default()
            .push(id.clone());
    }

    struct GroupEntry {
        account_id: String,
        model_ids: Vec<String>,
        has_selected: bool,
        use_count: Option<u64>,
        max_used: Option<i64>,
        max_created: Option<i64>,
    }

    let mut entries: Vec<GroupEntry> = groups
        .into_iter()
        .map(|(account_id, model_ids)| {
            let model_refs: Vec<&str> = model_ids.iter().map(String::as_str).collect();
            let has_selected = !current.is_empty() && model_ids.iter().any(|id| id == &current);
            let (max_used, max_created, use_count) =
                jeikcode_daemon::effective_account_activity(activity, &account_id, &model_refs);
            GroupEntry {
                account_id,
                model_ids,
                has_selected,
                use_count,
                max_used,
                max_created,
            }
        })
        .collect();

    let latest_group_used_ts = entries.iter().filter_map(|e| e.max_used).max().unwrap_or(0);
    entries.sort_by(|a, b| {
        compare_activity_order_ci(
            a.has_selected,
            a.use_count,
            a.max_used,
            a.max_created,
            &a.account_id,
            b.has_selected,
            b.use_count,
            b.max_used,
            b.max_created,
            &b.account_id,
            latest_group_used_ts,
        )
    });

    let mut ordered = Vec::with_capacity(models.len());
    for mut entry in entries {
        let latest_model_used_ts = entry
            .model_ids
            .iter()
            .filter_map(|id| jeikcode_daemon::model_activity(activity, id).0)
            .max()
            .unwrap_or(0);
        entry.model_ids.sort_by(|a, b| {
            let a_selected = !current.is_empty() && a == &current;
            let b_selected = !current.is_empty() && b == &current;
            let (a_used, a_created, a_uses) = jeikcode_daemon::model_activity(activity, a);
            let (b_used, b_created, b_uses) = jeikcode_daemon::model_activity(activity, b);
            let a_label = models
                .get(a)
                .map(|m| m.model.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(a.as_str());
            let b_label = models
                .get(b)
                .map(|m| m.model.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(b.as_str());
            compare_activity_order_ci(
                a_selected,
                a_uses,
                a_used,
                a_created,
                a_label,
                b_selected,
                b_uses,
                b_used,
                b_created,
                b_label,
                latest_model_used_ts,
            )
            .then_with(|| a.cmp(b))
        });
        ordered.extend(entry.model_ids);
    }
    ordered
}

pub(crate) fn adjacent_provider(config: &Config, direction: ModelCycleDirection) -> Option<String> {
    let ids = stable_grouped_selection_ids(config);
    if ids.len() < 2 {
        return None;
    }

    let current = config.effective_model_selection().unwrap_or_default();
    let pos = ids
        .iter()
        .position(|id| *id == current)
        .unwrap_or(match direction {
            ModelCycleDirection::Next => ids.len() - 1,
            ModelCycleDirection::Previous => 0,
        });
    let target = match direction {
        ModelCycleDirection::Next => (pos + 1) % ids.len(),
        ModelCycleDirection::Previous => (pos + ids.len() - 1) % ids.len(),
    };
    Some(ids[target].clone())
}

/// Whether `/model` has anything selectable in either supported config schema.
///
/// `config.providers` only covers the legacy schema. The picker itself is built
/// from `logical_models()`, so its open guard must use that same unified
/// catalog or native `provider_accounts + models` configurations are rejected
/// before the picker can render them.
pub(crate) fn has_selectable_models(config: &Config) -> bool {
    !config.logical_models().is_empty()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerMode {
    /// `/model`: Enter switches the session model.
    Switch,
    /// `/models`: Enter edits, Ctrl+A adds, Ctrl+D opens delete confirmation.
    Manage,
}

#[derive(Debug, Clone)]
struct DeleteModelConfirm {
    id: String,
    account_label: String,
    model_label: String,
    selected_confirm: bool,
}

pub struct ModelPicker {
    /// All provider names, sorted dynamically with WebUI activity rules.
    pub providers: Vec<String>,
    /// User-typed filter text. Empty string = show all.
    pub query: String,
    /// Indices into `providers` that match `query`.
    pub filtered: Vec<usize>,
    /// Index into `filtered`.
    pub selected: usize,
    mode: PickerMode,
    confirm_delete: Option<DeleteModelConfirm>,
    sub_panel: Option<Box<ProviderPanel>>,
}

impl ModelPicker {
    pub fn open(config: &Config) -> Self {
        let activity = jeikcode_daemon::refresh_provider_activity_snapshot();
        Self::open_with_activity(config, &activity)
    }

    pub fn open_with_activity(config: &Config, activity: &ProviderActivityState) -> Self {
        Self::build(config, activity, PickerMode::Switch)
    }

    pub fn open_manager(config: &Config) -> Self {
        let activity = jeikcode_daemon::refresh_provider_activity_snapshot();
        Self::open_manager_with_activity(config, &activity)
    }

    pub fn open_manager_with_activity(config: &Config, activity: &ProviderActivityState) -> Self {
        Self::build(config, activity, PickerMode::Manage)
    }

    fn build(config: &Config, activity: &ProviderActivityState, mode: PickerMode) -> Self {
        let providers = grouped_selection_ids_with_activity(config, activity);
        let filtered: Vec<usize> = (0..providers.len()).collect();
        let selected = if mode == PickerMode::Manage && !filtered.is_empty() {
            1
        } else {
            0
        };
        Self {
            providers,
            query: String::new(),
            filtered,
            selected,
            mode,
            confirm_delete: None,
            sub_panel: None,
        }
    }

    fn refresh(&mut self, config: &Config) {
        let activity = jeikcode_daemon::refresh_provider_activity_snapshot();
        self.providers = grouped_selection_ids_with_activity(config, &activity);
        self.update_filter(config);
    }

    /// Recompute `filtered` from `query`, matching against selection id,
    /// wire model id, display name, provider name, provider type/catalog name,
    /// and endpoint/account protocol (all case-insensitive).
    pub fn update_filter(&mut self, config: &Config) {
        let q = self.query.trim().to_lowercase();
        let models = config.logical_models();
        let accounts = config.logical_accounts();
        self.filtered = self
            .providers
            .iter()
            .enumerate()
            .filter(|(_, id)| {
                if q.is_empty() {
                    return true;
                }
                if id.to_lowercase().contains(&q) {
                    return true;
                }
                if let Some(m) = models.get(*id) {
                    if m.model.to_lowercase().contains(&q) {
                        return true;
                    }
                    if m.account.to_lowercase().contains(&q) {
                        return true;
                    }
                    if m.display_name
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(&q))
                    {
                        return true;
                    }
                    if let Some(ep_id) = m.endpoint.as_deref() {
                        if config
                            .provider_endpoints
                            .get(ep_id)
                            .is_some_and(|ep| ep.protocol.to_lowercase().contains(&q))
                        {
                            return true;
                        }
                    }
                    // 提供商类型（预设 id、协议与目录显示名）。
                    if let Some(a) = accounts.get(&m.account) {
                        if a.provider.to_lowercase().contains(&q) {
                            return true;
                        }
                        if a.protocol
                            .as_deref()
                            .is_some_and(|proto| proto.to_lowercase().contains(&q))
                        {
                            return true;
                        }
                        if provider_catalog::provider(&a.provider)
                            .is_some_and(|desc| desc.display_name.to_lowercase().contains(&q))
                        {
                            return true;
                        }
                    }
                }
                false
            })
            .map(|(i, _)| i)
            .collect();
        self.selected = if self.mode == PickerMode::Manage && !self.filtered.is_empty() {
            1
        } else {
            0
        };
    }

    pub fn is_add_row_selected(&self) -> bool {
        self.mode == PickerMode::Manage && self.selected == 0
    }

    pub fn up(&mut self) {
        if self.filtered.is_empty() && self.mode != PickerMode::Manage {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn down(&mut self) {
        if self.mode == PickerMode::Manage {
            let max = self.filtered.len();
            if self.selected < max {
                self.selected += 1;
            }
            return;
        }
        if self.filtered.is_empty() {
            self.selected = 0;
            return;
        }
        let max = self.filtered.len().saturating_sub(1);
        if self.selected < max {
            self.selected += 1;
        }
    }

    /// Return the provider name at the current filtered selection.
    pub fn chosen_provider(&self) -> Option<&str> {
        let model_pos = if self.mode == PickerMode::Manage {
            self.selected.checked_sub(1)?
        } else {
            self.selected
        };
        let i = *self.filtered.get(model_pos)?;
        self.providers.get(i).map(|s| s.as_str())
    }

    fn open_add_sub_panel(
        &mut self,
        buf: &Buffer,
        state: &UiState,
        ctx: &LoopCtx,
        renderer: &mut dyn Renderer,
    ) {
        let (preferred_account, preferred_endpoint) = active_model_provider_and_endpoint(ctx);
        let mut panel = ProviderPanel::open();
        if panel.open_add_model_standalone(
            &ctx.config,
            preferred_account.as_deref(),
            preferred_endpoint.as_deref(),
            ctx.wake_tx.clone(),
        ) {
            panel.draw(buf, state, ctx, renderer);
            self.sub_panel = Some(Box::new(panel));
        }
    }
}

impl Modal for ModelPicker {
    fn handle_key(
        &mut self,
        code: KeyCode,
        mods: KeyModifiers,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        if let Some(panel) = self.sub_panel.as_mut() {
            let action = panel.handle_key(code, mods, buf, state, ctx, renderer)?;
            if matches!(action, ModalAction::Close) {
                self.sub_panel = None;
                self.refresh(&ctx.config);
                self.draw(buf, state, ctx, renderer);
            }
            return Ok(ModalAction::Continue);
        }

        if let Some(confirm) = self.confirm_delete.as_mut() {
            match code {
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.confirm_delete = None;
                    self.draw(buf, state, ctx, renderer);
                }
                KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Tab
                | KeyCode::BackTab => {
                    confirm.selected_confirm = !confirm.selected_confirm;
                    self.draw(buf, state, ctx, renderer);
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    let target_id = confirm.id.clone();
                    self.confirm_delete = None;
                    ProviderPanel::delete_model_by_id(ctx, &target_id, renderer);
                    self.refresh(&ctx.config);
                    self.draw(buf, state, ctx, renderer);
                }
                KeyCode::Enter => {
                    if confirm.selected_confirm {
                        let target_id = confirm.id.clone();
                        self.confirm_delete = None;
                        ProviderPanel::delete_model_by_id(ctx, &target_id, renderer);
                        self.refresh(&ctx.config);
                    } else {
                        self.confirm_delete = None;
                    }
                    self.draw(buf, state, ctx, renderer);
                }
                _ => {}
            }
            return Ok(ModalAction::Continue);
        }

        match code {
            KeyCode::Up => {
                self.up();
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Down => {
                self.down();
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            code if self.mode == PickerMode::Manage
                && crate::input::key_action::is_ctrl_letter(code, mods, 'a') =>
            {
                self.open_add_sub_panel(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            code if self.mode == PickerMode::Manage
                && crate::input::key_action::is_ctrl_letter(code, mods, 'd') =>
            {
                if let Some(id) = self.chosen_provider().map(str::to_string) {
                    let models = ctx.config.logical_models();
                    let (account_label, model_label) = models
                        .get(&id)
                        .map(|m| {
                            let model = if m.model.trim().is_empty() {
                                id.clone()
                            } else {
                                m.model.clone()
                            };
                            (m.account.clone(), model)
                        })
                        .unwrap_or_else(|| (String::new(), id.clone()));
                    self.confirm_delete = Some(DeleteModelConfirm {
                        id,
                        account_label,
                        model_label,
                        selected_confirm: false,
                    });
                    self.draw(buf, state, ctx, renderer);
                }
                Ok(ModalAction::Continue)
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.update_filter(&ctx.config);
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Char(c) if crate::input::key_action::typable_char(code, mods) == Some(c) => {
                self.query.push(c);
                self.update_filter(&ctx.config);
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Enter => {
                if self.is_add_row_selected() {
                    self.open_add_sub_panel(buf, state, ctx, renderer);
                    return Ok(ModalAction::Continue);
                }
                let chosen = match self.chosen_provider() {
                    Some(p) => p.to_string(),
                    None => return Ok(ModalAction::Close),
                };
                match self.mode {
                    PickerMode::Switch => {
                        if apply_session_model_switch(ctx, &chosen, renderer) {
                            Ok(ModalAction::Close)
                        } else {
                            self.draw(buf, state, ctx, renderer);
                            Ok(ModalAction::Continue)
                        }
                    }
                    PickerMode::Manage => {
                        let mut panel = ProviderPanel::open();
                        if panel.open_edit_model_standalone(
                            &ctx.config,
                            &chosen,
                            ctx.wake_tx.clone(),
                        ) {
                            panel.draw(buf, state, ctx, renderer);
                            self.sub_panel = Some(Box::new(panel));
                        }
                        Ok(ModalAction::Continue)
                    }
                }
            }
            KeyCode::Esc => Ok(ModalAction::Close),
            _ => Ok(ModalAction::Continue),
        }
    }

    fn handle_paste(
        &mut self,
        text: &str,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        if let Some(panel) = self.sub_panel.as_mut() {
            let action = panel.handle_paste(text, buf, state, ctx, renderer)?;
            if matches!(action, ModalAction::Close) {
                self.sub_panel = None;
                self.refresh(&ctx.config);
                self.draw(buf, state, ctx, renderer);
            }
            return Ok(ModalAction::Continue);
        }
        if self.confirm_delete.is_some() {
            return Ok(ModalAction::Continue);
        }
        // Paste goes into the query, not the main buffer
        for c in text.chars() {
            if c.is_control() {
                continue; // skip newlines/control characters
            }
            self.query.push(c);
        }
        self.update_filter(&ctx.config);
        self.selected = 0;
        self.draw(buf, state, ctx, renderer);
        Ok(ModalAction::Continue)
    }

    fn draw(&self, buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        if let Some(panel) = self.sub_panel.as_ref() {
            panel.draw(buf, state, ctx, renderer);
            return;
        }
        if let Some(confirm) = self.confirm_delete.as_ref() {
            let payload = build_delete_confirm_payload(confirm);
            renderer.render(UiLine::InputPrompt {
                buf: buf.text.clone(),
                cursor_byte: buf.cursor,
                menu: Some(payload),
                status: build_status(state, ctx),
                attachments: Vec::new(),
            });
            renderer.flush();
            return;
        }
        let payload = build_menu_payload(self, ctx);
        // Show the typed filter query as the editable input line (not the main
        // buffer, which stays untouched while the modal is open). Typing routes
        // into `self.query`; rendering `buf.text` here would leave the input box
        // blank even though filtering works. Mirrors `dir_picker`.
        renderer.render(UiLine::InputPrompt {
            buf: self.query.clone(),
            cursor_byte: self.query.len(),
            menu: Some(payload),
            status: build_status(state, ctx),
            attachments: Vec::new(),
        });
        renderer.flush();
    }

    fn poll_background(&mut self) -> bool {
        if let Some(panel) = self.sub_panel.as_mut() {
            panel.poll_background()
        } else {
            false
        }
    }
}

fn build_delete_confirm_payload(confirm: &DeleteModelConfirm) -> MenuPayload {
    let body = crate::i18n::t(crate::i18n::Msg::ModelsDeleteConfirmBody {
        provider: &confirm.account_label,
        model: &confirm.model_label,
    })
    .into_owned();
    let items = vec![
        (
            crate::i18n::t(crate::i18n::Msg::ModelsDeleteConfirmTitle).into_owned(),
            String::new(),
        ),
        (String::new(), String::new()),
        (format!("  {body}"), String::new()),
        (String::new(), String::new()),
        (
            crate::i18n::t(crate::i18n::Msg::ModelsDeleteConfirmYes).into_owned(),
            String::new(),
        ),
        (
            crate::i18n::t(crate::i18n::Msg::ModelsDeleteConfirmNo).into_owned(),
            String::new(),
        ),
    ];
    let selected = if confirm.selected_confirm { 4 } else { 5 };
    MenuPayload {
        items,
        selected,
        kind: MenuKind::PluginInfo,
    }
}

fn build_menu_payload(p: &ModelPicker, ctx: &LoopCtx) -> MenuPayload {
    build_menu_payload_for_config(p, &ctx.config)
}

fn build_menu_payload_for_config(p: &ModelPicker, config: &Config) -> MenuPayload {
    let title_msg = match p.mode {
        PickerMode::Switch => crate::i18n::Msg::ModelPickerTitle,
        PickerMode::Manage => crate::i18n::Msg::ModelsManagerTitle,
    };
    let hint_msg = match p.mode {
        PickerMode::Switch => crate::i18n::Msg::ProviderPanelSelectHint,
        PickerMode::Manage => crate::i18n::Msg::ModelsManagerHint,
    };
    let mut items = vec![
        (crate::i18n::t(title_msg).into_owned(), String::new()),
        (p.query.clone(), String::new()),
    ];
    let selected = if p.mode == PickerMode::Manage {
        items.push((
            crate::i18n::t(crate::i18n::Msg::ModelsAddNewRow).into_owned(),
            String::new(),
        ));
        if p.filtered.is_empty() {
            let label = if p.providers.is_empty() {
                crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsConfigured).into_owned()
            } else if p.query.is_empty() {
                crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsMatch).into_owned()
            } else {
                crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsMatchQuery { query: &p.query })
                    .into_owned()
            };
            items.push((label, String::new()));
            2
        } else {
            let models = config.logical_models();
            for &idx in &p.filtered {
                let id = &p.providers[idx];
                let (model_id, provider_name) = models
                    .get(id)
                    .map(|m| {
                        let left = if m.model.trim().is_empty() {
                            id.clone()
                        } else {
                            m.model.clone()
                        };
                        (left, m.account.clone())
                    })
                    .unwrap_or_else(|| (id.clone(), String::new()));
                items.push((model_id, provider_name));
            }
            2 + p.selected
        }
    } else if p.filtered.is_empty() {
        let label = if p.providers.is_empty() {
            crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsConfigured).into_owned()
        } else if p.query.is_empty() {
            crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsMatch).into_owned()
        } else {
            crate::i18n::t(crate::i18n::Msg::ModelPickerNoModelsMatchQuery { query: &p.query })
                .into_owned()
        };
        items.push((label, String::new()));
        1
    } else {
        let models = config.logical_models();
        for &idx in &p.filtered {
            let id = &p.providers[idx];
            let (model_id, provider_name) = models
                .get(id)
                .map(|m| {
                    let left = if m.model.trim().is_empty() {
                        id.clone()
                    } else {
                        m.model.clone()
                    };
                    (left, m.account.clone())
                })
                .unwrap_or_else(|| (id.clone(), String::new()));
            items.push((model_id, provider_name));
        }
        2 + p.selected
    };
    items.push((format!("— {} —", crate::i18n::t(hint_msg)), String::new()));
    MenuPayload {
        items,
        selected,
        kind: MenuKind::ModelPicker,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_config::config::provider::ProviderConfig;
    use jeikcode_config::config::Config;
    fn make_config(providers: Vec<(&str, &str, &str)>, default: &str) -> Config {
        use std::collections::HashMap;
        let mut map: HashMap<String, ProviderConfig> = HashMap::new();
        for (name, ptype, model) in providers {
            map.insert(
                name.to_string(),
                ProviderConfig {
                    provider_type: ptype.to_string(),
                    api_key: None,
                    model: model.to_string(),
                    base_url: None,
                    system_prompt: None,
                    user_agent: None,
                    context_window: 128000,
                    max_tokens: None,
                    thinking_type: None,
                    thinking_keep: None,
                    reasoning_history: None,
                    reasoning_effort: None,
                    reasoning_levels: None,
                    thinking_enabled: None,
                    thinking_budget: None,
                    skip_tls_verify: false,
                    ephemeral: false,
                    capable_model: None,
                    compat: Default::default(),
                    pricing: None,
                    supports_vision: None,
                    supports_video: None,
                    supports_audio: None,
                    supports_rich_media: None,
                    reasoning_model: None,
                },
            );
        }
        Config {
            providers: map,
            ..Config::with_default_provider(default)
        }
    }

    #[test]
    fn open_shows_all_providers_initially() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let p = ModelPicker::open(&config);
        assert_eq!(p.filtered.len(), 2);
        assert_eq!(p.selected, 0);
        // Default provider should be first
        assert_eq!(p.providers[0], "alpha");
    }

    #[test]
    fn open_groups_same_account_models_together() {
        // Two models on one account must stay adjacent even when a legacy
        // provider's id sorts between them; and the current selection's group
        // leads without splitting the sibling out.
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "aaa",
            "providers": { "mmm": { "type": "openai", "base_url": "https://x/v1", "model": "m", "context_window": 8000 } },
            "provider_accounts": { "openrouter": { "provider": "openrouter" } },
            "models": {
                "aaa": { "account": "openrouter", "model": "model-a", "context_window": 8000 },
                "zzz": { "account": "openrouter", "model": "model-z", "context_window": 8000 }
            }
        }))
        .unwrap();
        let p = ModelPicker::open(&config);
        assert_eq!(p.providers[0], "aaa"); // current selection leads
        let pos = |id: &str| p.providers.iter().position(|x| x == id).unwrap();
        let (a, z, m) = (pos("aaa"), pos("zzz"), pos("mmm"));
        assert!(
            !(m > a.min(z) && m < a.max(z)),
            "legacy provider split the account group: {:?}",
            p.providers
        );
    }

    #[test]
    fn open_lists_new_schema_model_profiles() {
        // One account, two model profiles — the picker lists them by selection
        // id, current default first, and filters by wire model name.
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "acc/coder",
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": {
                "acc/coder": { "account": "acc", "model": "deepseek-coder", "context_window": 131072 },
                "acc/chat":  { "account": "acc", "model": "deepseek-chat",   "context_window": 131072 }
            }
        }))
        .unwrap();
        let p = ModelPicker::open(&config);
        assert_eq!(p.filtered.len(), 2);
        assert_eq!(p.providers[0], "acc/coder"); // default selection first
        assert!(p.providers.contains(&"acc/chat".to_string()));

        let mut p2 = ModelPicker::open(&config);
        p2.query = "chat".into();
        p2.update_filter(&config);
        assert_eq!(p2.filtered.len(), 1);
        assert_eq!(p2.providers[p2.filtered[0]], "acc/chat");
    }

    #[test]
    fn model_command_accepts_new_schema_model_profiles() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "acc/coder",
            "provider_accounts": { "acc": { "provider": "deepseek" } },
            "models": {
                "acc/coder": {
                    "account": "acc",
                    "model": "deepseek-coder",
                    "context_window": 131072
                }
            }
        }))
        .unwrap();

        assert!(config.providers.is_empty(), "legacy table stays empty");
        assert!(has_selectable_models(&config));
        assert!(!has_selectable_models(&Config::default()));
    }

    #[test]
    fn update_filter_matches_by_name_case_insensitive() {
        let config = make_config(
            vec![
                ("Alpha", "openai", "gpt-4"),
                ("Beta", "anthropic", "claude-3"),
            ],
            "Alpha",
        );
        let mut p = ModelPicker::open(&config);
        p.query = "alpha".to_string();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 1);
        assert_eq!(p.providers[p.filtered[0]], "Alpha");
    }

    #[test]
    fn update_filter_matches_by_provider_type() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let mut p = ModelPicker::open(&config);
        p.query = "anthropic".to_string();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 1);
        assert_eq!(p.providers[p.filtered[0]], "beta");
    }

    #[test]
    fn update_filter_matches_by_model() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let mut p = ModelPicker::open(&config);
        p.query = "gpt".to_string();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 1);
        assert_eq!(p.providers[p.filtered[0]], "alpha");
    }

    #[test]
    fn update_filter_empty_query_shows_all() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let mut p = ModelPicker::open(&config);
        p.query = "zzz".to_string();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 0);
        p.query.clear();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 2);
    }

    #[test]
    fn update_filter_resets_selection_to_zero() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let mut p = ModelPicker::open(&config);
        p.selected = 1;
        p.query = "gpt".to_string();
        p.update_filter(&config);
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn down_and_up_stay_within_filtered_bounds() {
        let config = make_config(
            vec![
                ("a", "openai", "gpt-4"),
                ("b", "anthropic", "claude-3"),
                ("c", "openai", "gpt-3.5"),
            ],
            "a",
        );
        let mut p = ModelPicker::open(&config);
        // Filter to openai providers (2 matches)
        p.query = "openai".to_string();
        p.update_filter(&config);
        assert_eq!(p.filtered.len(), 2);
        p.down();
        assert_eq!(p.selected, 1);
        p.down(); // should clamp
        assert_eq!(p.selected, 1);
        p.up();
        assert_eq!(p.selected, 0);
        p.up(); // should clamp
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn chosen_returns_provider_at_selected() {
        let config = make_config(
            vec![
                ("alpha", "openai", "gpt-4"),
                ("beta", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        let p = ModelPicker::open(&config);
        assert_eq!(p.chosen_provider(), Some("alpha"));
    }

    #[test]
    fn f2_shortcuts_map_to_cycle_directions() {
        assert_eq!(
            model_cycle_direction(KeyCode::F(2), KeyModifiers::NONE),
            Some(ModelCycleDirection::Next)
        );
        assert_eq!(
            model_cycle_direction(KeyCode::F(2), KeyModifiers::SHIFT),
            Some(ModelCycleDirection::Previous)
        );
        assert_eq!(
            model_cycle_direction(KeyCode::F(2), KeyModifiers::CONTROL),
            None
        );
        assert_eq!(
            model_cycle_direction(KeyCode::F(3), KeyModifiers::NONE),
            None
        );
    }

    #[test]
    fn adjacent_provider_cycles_in_stable_sorted_order() {
        let config = make_config(
            vec![
                ("charlie", "openai", "gpt-4"),
                ("alpha", "anthropic", "claude-3"),
                ("bravo", "gemini", "gemini-2.5-flash"),
            ],
            "bravo",
        );

        assert_eq!(
            adjacent_provider(&config, ModelCycleDirection::Next).as_deref(),
            Some("charlie")
        );
        assert_eq!(
            adjacent_provider(&config, ModelCycleDirection::Previous).as_deref(),
            Some("alpha")
        );
    }

    #[test]
    fn adjacent_provider_wraps_and_ignores_single_provider() {
        let first = make_config(
            vec![
                ("charlie", "openai", "gpt-4"),
                ("alpha", "anthropic", "claude-3"),
            ],
            "alpha",
        );
        assert_eq!(
            adjacent_provider(&first, ModelCycleDirection::Previous).as_deref(),
            Some("charlie")
        );

        let last = make_config(
            vec![
                ("charlie", "openai", "gpt-4"),
                ("alpha", "anthropic", "claude-3"),
            ],
            "charlie",
        );
        assert_eq!(
            adjacent_provider(&last, ModelCycleDirection::Next).as_deref(),
            Some("alpha")
        );

        let only = make_config(vec![("alpha", "openai", "gpt-4")], "alpha");
        assert_eq!(adjacent_provider(&only, ModelCycleDirection::Next), None);
    }

    #[test]
    fn chosen_returns_none_when_filter_empty() {
        let config = make_config(vec![("alpha", "openai", "gpt-4")], "alpha");
        let mut p = ModelPicker::open(&config);
        p.query = "zzz".to_string();
        p.update_filter(&config);
        assert_eq!(p.chosen_provider(), None);
    }

    #[test]
    fn payload_shows_only_model_id_left_and_clean_provider_right_with_search_box() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "mag/commandcode/deepseek/deepseek-v4.1-flash",
            "provider_accounts": {
                "mag": { "provider": "opencode-go" },
                "antigravity": { "provider": "custom" }
            },
            "models": {
                "mag/commandcode/deepseek/deepseek-v4.1-flash": {
                    "account": "mag",
                    "model": "deepseek/deepseek-v4.1-flash",
                    "display_name": "DeepSeek Flash",
                    "context_window": 131072
                },
                "antigravity/gemini-3.8-flash-high": {
                    "account": "antigravity",
                    "model": "gemini-3.8-flash-high",
                    "context_window": 1000000
                }
            }
        }))
        .unwrap();
        let p = ModelPicker::open_with_activity(&config, &ProviderActivityState::default());
        let payload = build_menu_payload_for_config(&p, &config);
        assert_eq!(payload.kind, MenuKind::ModelPicker);
        assert_eq!(payload.items[1].0, "");
        assert_eq!(
            payload.items[2],
            (
                "deepseek/deepseek-v4.1-flash".to_string(),
                "mag".to_string()
            )
        );
        assert_eq!(
            payload.items[3],
            (
                "gemini-3.8-flash-high".to_string(),
                "antigravity".to_string()
            )
        );
        assert_eq!(payload.selected, 2);
    }

    #[test]
    fn dynamic_sort_matches_webui_activity_rules_and_alpha_fallback() {
        use jeikcode_daemon::ActivityRecord;
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "sel/m1",
            "provider_accounts": {
                "sel": { "provider": "custom" },
                "zeta": { "provider": "custom" },
                "beta": { "provider": "custom" },
                "Alpha": { "provider": "custom" },
                "fresh": { "provider": "custom" },
                "freq": { "provider": "custom" },
                "recent": { "provider": "custom" }
            },
            "models": {
                "sel/m1": { "account": "sel", "model": "sel-m", "context_window": 8000 },
                "zeta/m1": { "account": "zeta", "model": "zeta-m", "context_window": 8000 },
                "beta/m1": { "account": "beta", "model": "beta-m", "context_window": 8000 },
                "Alpha/m1": { "account": "Alpha", "model": "alpha-m", "context_window": 8000 },
                "fresh/m1": { "account": "fresh", "model": "fresh-m", "context_window": 8000 },
                "freq/m1": { "account": "freq", "model": "freq-m", "context_window": 8000 },
                "freq/m2": { "account": "freq", "model": "freq-a", "context_window": 8000 },
                "recent/m1": { "account": "recent", "model": "recent-m", "context_window": 8000 }
            }
        }))
        .unwrap();
        let mut activity = ProviderActivityState::default();
        activity.models.insert(
            "freq/m1".into(),
            ActivityRecord {
                last_used_at: 100,
                created_at: 10,
                use_count: 5,
            },
        );
        activity.models.insert(
            "freq/m2".into(),
            ActivityRecord {
                last_used_at: 110,
                created_at: 20,
                use_count: 1,
            },
        );
        activity.models.insert(
            "recent/m1".into(),
            ActivityRecord {
                last_used_at: 200,
                created_at: 10,
                use_count: 1,
            },
        );
        activity.accounts.insert(
            "fresh".into(),
            ActivityRecord {
                last_used_at: 0,
                created_at: 300,
                use_count: 0,
            },
        );
        let p = ModelPicker::open_with_activity(&config, &activity);
        assert_eq!(
            p.providers,
            vec![
                "sel/m1",
                "fresh/m1",
                "freq/m1",
                "freq/m2",
                "recent/m1",
                "Alpha/m1",
                "beta/m1",
                "zeta/m1",
            ]
        );
    }

    #[test]
    fn filter_matches_provider_name_model_id_catalog_name_and_endpoint_protocol() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "mygo/m1",
            "provider_accounts": {
                "mygo": { "provider": "opencode-go", "default_endpoint": "mygo:gemini" },
                "other": { "provider": "deepseek" }
            },
            "provider_endpoints": {
                "mygo:gemini": {
                    "account": "mygo",
                    "protocol": "gemini",
                    "base_url": "https://opencode.ai/inference/go/google/v1beta"
                }
            },
            "models": {
                "mygo/m1": {
                    "account": "mygo",
                    "endpoint": "mygo:gemini",
                    "model": "gemini-3.8-flash",
                    "context_window": 1000000
                },
                "other/m1": {
                    "account": "other",
                    "model": "deepseek-chat",
                    "context_window": 131072
                }
            }
        }))
        .unwrap();
        let mut p = ModelPicker::open_with_activity(&config, &ProviderActivityState::default());
        for query in ["mygo", "gemini-3.8", "OpenCode Go", "gemini"] {
            p.query = query.to_string();
            p.update_filter(&config);
            assert_eq!(p.filtered.len(), 1, "query={query}");
            assert_eq!(p.chosen_provider(), Some("mygo/m1"), "query={query}");
        }
    }

    #[test]
    fn models_manager_reuses_model_picker_layout_and_builds_delete_confirm() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "default_model": "acc/m1",
            "provider_accounts": { "acc": { "provider": "openai" } },
            "models": {
                "acc/m1": { "account": "acc", "model": "gpt-4o", "context_window": 128000 }
            }
        }))
        .unwrap();
        let manager =
            ModelPicker::open_manager_with_activity(&config, &ProviderActivityState::default());
        let payload = build_menu_payload_for_config(&manager, &config);
        assert_eq!(payload.kind, MenuKind::ModelPicker);
        assert!(payload.items[2].0.starts_with('+'));
        assert_eq!(payload.items[3], ("gpt-4o".to_string(), "acc".to_string()));
        assert_eq!(payload.selected, 3); // 默认聚焦首条模型，↑ 可选“+ 添加新模型”
        assert_eq!(manager.chosen_provider(), Some("acc/m1"));
        let mut manager_add = manager;
        manager_add.up();
        assert!(manager_add.is_add_row_selected());
        assert_eq!(manager_add.chosen_provider(), None);
        let hint = &payload.items.last().unwrap().0;
        assert!(hint.contains("Ctrl+A") && hint.contains("Ctrl+D"));

        let confirm = DeleteModelConfirm {
            id: "acc/m1".into(),
            account_label: "acc".into(),
            model_label: "gpt-4o".into(),
            selected_confirm: false,
        };
        let cp = build_delete_confirm_payload(&confirm);
        assert_eq!(cp.kind, MenuKind::PluginInfo);
        assert_eq!(cp.selected, 5); // 默认聚焦“取消”
        assert!(cp.items[2].0.contains("acc") && cp.items[2].0.contains("gpt-4o"));
    }
}
