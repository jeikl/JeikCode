use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{DiffPanelRow, DiffPanelSpan, DiffPanelTone, Renderer, UiLine};
use crate::state::UiState;

/// Scrollable token/context breakdown overlay opened by `/tokens` while idle.
/// The content reuses the existing localized `/context` and `/cost` reports.
pub struct TokensModal {
    lines: Vec<String>,
    scroll: usize,
}

impl TokensModal {
    pub fn open(lines: Vec<String>) -> Self {
        Self { lines, scroll: 0 }
    }

    fn close(renderer: &mut dyn Renderer) -> ModalAction {
        renderer.render(UiLine::ModalOverlayClear);
        renderer.flush();
        ModalAction::Close
    }

    fn window_size() -> (u16, u16) {
        let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
        (w, h.saturating_sub(1).max(8))
    }

    fn page(&self) -> usize {
        let (_, h) = Self::window_size();
        (h as usize).saturating_sub(5).max(1)
    }

    fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(self.page())
    }

    fn render_view(&self, renderer: &mut dyn Renderer) {
        let (win_width, win_height) = Self::window_size();
        let content_cap = (win_height as usize).saturating_sub(4).max(1);
        let page = self.page();
        let scroll = self.scroll.min(self.max_scroll());
        let title = DiffPanelRow::new(vec![DiffPanelSpan::new(
            t(Msg::TokensModalTitle),
            DiffPanelTone::Default,
        )
        .bold()]);
        let mut rows = Vec::new();
        if self.lines.is_empty() {
            rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                "—",
                DiffPanelTone::Muted,
            )]));
        } else {
            if scroll > 0 {
                rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                    format!("↑ {scroll}"),
                    DiffPanelTone::Muted,
                )]));
            }
            for line in self.lines.iter().skip(scroll).take(page) {
                let (text, tone) = if let Some(heading) = line.strip_suffix(':') {
                    if line == heading && !heading.is_empty() && !heading.starts_with(' ') {
                        (line.clone(), DiffPanelTone::Brand)
                    } else {
                        (line.clone(), DiffPanelTone::Default)
                    }
                } else {
                    (line.clone(), DiffPanelTone::Default)
                };
                rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(text, tone)]));
            }
            let remaining = self.lines.len().saturating_sub(scroll + page);
            if remaining > 0 && rows.len() < content_cap {
                rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                    format!("↓ {remaining}"),
                    DiffPanelTone::Muted,
                )]));
            }
        }
        renderer.render(UiLine::DiffPanel {
            title,
            rows,
            footer: t(Msg::TokensModalHint).into_owned(),
            win_width,
            win_height,
        });
        renderer.flush();
    }
}

impl Modal for TokensModal {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        _buf: &mut Buffer,
        _state: &mut UiState,
        _ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        let max_scroll = self.max_scroll();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(Self::close(renderer)),
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.min(max_scroll).saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self
                    .scroll
                    .min(max_scroll)
                    .saturating_add(1)
                    .min(max_scroll);
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.min(max_scroll).saturating_sub(self.page());
            }
            KeyCode::PageDown => {
                self.scroll = self
                    .scroll
                    .min(max_scroll)
                    .saturating_add(self.page())
                    .min(max_scroll);
            }
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = max_scroll,
            _ => {}
        }
        self.render_view(renderer);
        Ok(ModalAction::Continue)
    }

    fn draw(&self, _buf: &Buffer, _state: &UiState, _ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        self.render_view(renderer);
    }

    fn handle_paste(
        &mut self,
        _text: &str,
        _buf: &mut Buffer,
        _state: &mut UiState,
        _ctx: &mut LoopCtx,
        _renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        Ok(ModalAction::Continue)
    }

    fn captures_all_keys(&self) -> bool {
        true
    }
}
