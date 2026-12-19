// Confirmation / notice modals for local TUI actions (currently the code-graph
// `/init` flow). Rendered as a box-less PluginInfo menu above the input box,
// matching the provider-panel forms.

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{build_status, Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{MenuKind, MenuPayload, Renderer, UiLine};
use crate::state::UiState;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfirmPurpose {
    InitCodeGraph,
    Setup,
}

pub struct ConfirmModal {
    title: String,
    body: String,
    confirm_label: String,
    cancel_label: String,
    selected_confirm: bool,
    purpose: ConfirmPurpose,
}

impl ConfirmModal {
    #[cfg(test)]
    pub fn is_setup_confirm(&self) -> bool {
        self.purpose == ConfirmPurpose::Setup
    }

    pub fn init_code_graph() -> Self {
        Self {
            title: t(Msg::InitCodeGraphTitle).into_owned(),
            body: t(Msg::InitCodeGraphBody).into_owned(),
            confirm_label: t(Msg::InitCodeGraphConfirm).into_owned(),
            cancel_label: t(Msg::InitCodeGraphCancel).into_owned(),
            selected_confirm: true,
            purpose: ConfirmPurpose::InitCodeGraph,
        }
    }

    pub fn setup() -> Self {
        Self {
            title: t(Msg::SetupConfirmTitle).into_owned(),
            body: t(Msg::SetupConfirmBody).into_owned(),
            confirm_label: t(Msg::SetupConfirmAccept).into_owned(),
            cancel_label: t(Msg::SetupConfirmCancel).into_owned(),
            selected_confirm: true,
            purpose: ConfirmPurpose::Setup,
        }
    }

    fn confirm(&mut self, ctx: &mut LoopCtx, renderer: &mut dyn Renderer) -> ModalAction {
        match self.purpose {
            ConfirmPurpose::InitCodeGraph => {
                crate::event_loop::start_codegraph_init(ctx, renderer);
                ModalAction::Close
            }
            ConfirmPurpose::Setup => {
                crate::event_loop::run_setup_reset(ctx, renderer);
                ModalAction::Close
            }
        }
    }

    fn toggle(&mut self) {
        self.selected_confirm = !self.selected_confirm;
    }
}

fn modal_wrap_width() -> usize {
    crossterm::terminal::size()
        .map(|(w, _)| w as usize)
        .unwrap_or(80)
        .saturating_sub(8)
        .max(20)
}

fn wrapped_body_lines(body: &str) -> Vec<String> {
    let width = modal_wrap_width();
    let mut out = Vec::new();
    for line in body.lines() {
        if line.trim().is_empty() {
            out.push(String::new());
        } else {
            out.extend(crate::width::wrap_line_to_width(line, width));
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

impl Modal for ConfirmModal {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        match code {
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => Ok(ModalAction::Close),
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Tab
            | KeyCode::BackTab => {
                self.toggle();
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => Ok(self.confirm(ctx, renderer)),
            KeyCode::Enter => {
                if self.selected_confirm {
                    Ok(self.confirm(ctx, renderer))
                } else {
                    Ok(ModalAction::Close)
                }
            }
            _ => Ok(ModalAction::Continue),
        }
    }

    fn draw(&self, buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        let mut items: Vec<(String, String)> = Vec::new();
        items.push((self.title.clone(), String::new()));
        items.push((String::new(), String::new()));
        for line in wrapped_body_lines(&self.body) {
            items.push((format!("  {line}"), String::new()));
        }
        items.push((String::new(), String::new()));
        let confirm_idx = items.len();
        items.push((self.confirm_label.clone(), String::new()));
        let cancel_idx = items.len();
        items.push((self.cancel_label.clone(), String::new()));
        let selected = if self.selected_confirm {
            confirm_idx
        } else {
            cancel_idx
        };
        let payload = MenuPayload {
            items,
            selected,
            kind: MenuKind::PluginInfo,
        };
        renderer.render(UiLine::InputPrompt {
            buf: buf.text.clone(),
            cursor_byte: buf.cursor,
            menu: Some(payload),
            status: build_status(state, ctx),
            attachments: Vec::new(),
        });
        renderer.flush();
    }
}

/// Single-OK notice modal used after a local command succeeds (e.g. code
/// graph initialization).
pub struct NoticeModal {
    title: String,
    body: String,
}

impl NoticeModal {
    pub fn init_code_graph_success() -> Self {
        Self {
            title: t(Msg::InitCodeGraphSuccessTitle).into_owned(),
            body: t(Msg::InitCodeGraphSuccessBody).into_owned(),
        }
    }
}

impl Modal for NoticeModal {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        _buf: &mut Buffer,
        _state: &mut UiState,
        _ctx: &mut LoopCtx,
        _renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        match code {
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => Ok(ModalAction::Close),
            _ => Ok(ModalAction::Continue),
        }
    }

    fn draw(&self, buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        let mut items: Vec<(String, String)> = Vec::new();
        items.push((self.title.clone(), String::new()));
        items.push((String::new(), String::new()));
        for line in wrapped_body_lines(&self.body) {
            items.push((format!("  {line}"), String::new()));
        }
        items.push((String::new(), String::new()));
        items.push((
            format!("— {} —", t(Msg::InitCodeGraphNoticeHint)),
            String::new(),
        ));
        let payload = MenuPayload {
            items: items.clone(),
            selected: items.len(),
            kind: MenuKind::PluginInfo,
        };
        renderer.render(UiLine::InputPrompt {
            buf: buf.text.clone(),
            cursor_byte: buf.cursor,
            menu: Some(payload),
            status: build_status(state, ctx),
            attachments: Vec::new(),
        });
        renderer.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_confirm_modal_uses_setup_purpose() {
        let modal = ConfirmModal::setup();
        assert!(modal.is_setup_confirm());
        assert!(modal.selected_confirm);
        assert!(!modal.title.is_empty() && !modal.body.is_empty());
        assert!(!modal.confirm_label.is_empty() && !modal.cancel_label.is_empty());
    }

    #[test]
    fn init_code_graph_confirm_modal_remains_distinct() {
        let modal = ConfirmModal::init_code_graph();
        assert!(!modal.is_setup_confirm());
    }
}
