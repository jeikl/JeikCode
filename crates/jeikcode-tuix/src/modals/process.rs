use std::collections::HashSet;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{DiffPanelRow, DiffPanelSpan, DiffPanelTone, Renderer, UiLine};
use crate::state::{ProcessEntryKind, UiState};

/// Bounded window height for an expanded process entry. Long thinking/tool
/// bodies are scrolled inside this window instead of flooding the panel.
const MAX_EXPANDED_LINES: usize = 8;

pub struct ProcessModal {
    selected: usize,
    expanded: HashSet<usize>,
    scroll: usize,
}

impl ProcessModal {
    pub fn open() -> Self {
        Self {
            selected: 0,
            expanded: HashSet::new(),
            scroll: 0,
        }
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

    fn body_scroll_max(state: &UiState, idx: usize) -> usize {
        state
            .process_entries
            .get(idx)
            .map(|entry| {
                entry
                    .body
                    .lines()
                    .count()
                    .saturating_sub(MAX_EXPANDED_LINES)
            })
            .unwrap_or(0)
    }

    fn render_view(
        state: &UiState,
        selected: usize,
        expanded: &HashSet<usize>,
        scroll: usize,
        renderer: &mut dyn Renderer,
    ) {
        let (win_width, win_height) = Self::window_size();
        let content_cap = (win_height as usize).saturating_sub(4).max(1);
        let title = DiffPanelRow::new(vec![DiffPanelSpan::new(
            t(Msg::ProcessModalTitle),
            DiffPanelTone::Default,
        )
        .bold()]);
        let mut rows: Vec<DiffPanelRow> = Vec::new();
        let mut header_rows: Vec<usize> = Vec::with_capacity(state.process_entries.len());
        if state.process_entries.is_empty() {
            rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                t(Msg::ProcessModalEmpty),
                DiffPanelTone::Muted,
            )]));
        } else {
            for (idx, entry) in state.process_entries.iter().enumerate() {
                header_rows.push(rows.len());
                let is_selected = idx == selected;
                let is_expanded = expanded.contains(&idx);
                let kind_label = match entry.kind {
                    ProcessEntryKind::Thinking => t(Msg::ProcessKindThinking),
                    ProcessEntryKind::Tool => t(Msg::ProcessKindTool),
                    ProcessEntryKind::SystemEvent => t(Msg::ProcessKindEvent),
                };
                let marker = if is_selected { "› " } else { "  " };
                let fold = if is_expanded { "▾ " } else { "▸ " };
                let main_tone = if is_selected {
                    DiffPanelTone::Highlight
                } else {
                    DiffPanelTone::Default
                };
                let mut spans = vec![
                    DiffPanelSpan::new(format!("{marker}{fold}"), main_tone).bold(),
                    DiffPanelSpan::new(format!("[{kind_label}] "), DiffPanelTone::Brand),
                    DiffPanelSpan::new(
                        crate::width::truncate_with_ellipsis(&entry.title.replace('\n', " "), 96),
                        main_tone,
                    ),
                ];
                if let Some(elapsed) = entry.elapsed {
                    spans.push(DiffPanelSpan::new(
                        format!(" · {}", crate::render::fmt_dur(elapsed)),
                        DiffPanelTone::Muted,
                    ));
                }
                match entry.success {
                    Some(true) => spans.push(DiffPanelSpan::new(" ✓", DiffPanelTone::Add)),
                    Some(false) => spans.push(DiffPanelSpan::new(" ✗", DiffPanelTone::Remove)),
                    None => {}
                }
                if !entry.summary.trim().is_empty() && !is_expanded {
                    spans.push(DiffPanelSpan::new(
                        format!(
                            " · {}",
                            crate::width::truncate_with_ellipsis(entry.summary.trim(), 72)
                        ),
                        DiffPanelTone::Muted,
                    ));
                }
                rows.push(DiffPanelRow::new(spans));
                if is_expanded {
                    let lines: Vec<&str> = entry.body.lines().collect();
                    if lines.is_empty() {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            "    │ —",
                            DiffPanelTone::Muted,
                        )]));
                        continue;
                    }
                    let max_scroll = lines.len().saturating_sub(MAX_EXPANDED_LINES);
                    let off = if is_selected {
                        scroll.min(max_scroll)
                    } else {
                        0
                    };
                    if off > 0 {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("    ↑ {off}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                    for line in lines.iter().skip(off).take(MAX_EXPANDED_LINES) {
                        let clipped = crate::width::truncate_with_ellipsis(line, 220);
                        rows.push(DiffPanelRow::new(vec![
                            DiffPanelSpan::new("    │ ", DiffPanelTone::Muted),
                            DiffPanelSpan::new(clipped, DiffPanelTone::Muted),
                        ]));
                    }
                    let remaining = lines.len().saturating_sub(off + MAX_EXPANDED_LINES);
                    if remaining > 0 {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("    ↓ {remaining}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                }
            }
        }
        // Keep the selected entry's header visible when the list overflows the
        // bounded panel; the DiffPanel itself only has `content_cap` rows.
        let start = if rows.len() <= content_cap {
            0
        } else {
            let target = header_rows
                .get(selected)
                .copied()
                .unwrap_or(0)
                .saturating_sub(content_cap / 3);
            target.min(rows.len().saturating_sub(content_cap))
        };
        let visible: Vec<DiffPanelRow> = rows.into_iter().skip(start).take(content_cap).collect();
        renderer.render(UiLine::DiffPanel {
            title,
            rows: visible,
            footer: t(Msg::ProcessModalHint).into_owned(),
            win_width,
            win_height,
        });
        renderer.flush();
    }
}

impl Modal for ProcessModal {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        _buf: &mut Buffer,
        state: &mut UiState,
        _ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        let len = state.process_entries.len();
        if len == 0 {
            if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
                return Ok(Self::close(renderer));
            }
            Self::render_view(state, self.selected, &self.expanded, self.scroll, renderer);
            return Ok(ModalAction::Continue);
        }
        if self.selected >= len {
            self.selected = len - 1;
        }
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(Self::close(renderer)),
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                self.scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = self.selected.saturating_add(1).min(len - 1);
                self.scroll = 0;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.selected = 0;
                self.scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.selected = len - 1;
                self.scroll = 0;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.expanded.contains(&self.selected) {
                    self.expanded.remove(&self.selected);
                } else {
                    self.expanded.insert(self.selected);
                }
                self.scroll = 0;
            }
            KeyCode::PageDown => {
                if self.expanded.contains(&self.selected) {
                    let max = Self::body_scroll_max(state, self.selected);
                    self.scroll = (self.scroll + MAX_EXPANDED_LINES).min(max);
                } else {
                    self.selected = (self.selected + 1).min(len - 1);
                }
            }
            KeyCode::PageUp => {
                if self.expanded.contains(&self.selected) {
                    self.scroll = self.scroll.saturating_sub(MAX_EXPANDED_LINES);
                } else {
                    self.selected = self.selected.saturating_sub(1);
                }
            }
            _ => {}
        }
        Self::render_view(state, self.selected, &self.expanded, self.scroll, renderer);
        Ok(ModalAction::Continue)
    }

    fn draw(&self, _buf: &Buffer, state: &UiState, _ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        Self::render_view(state, self.selected, &self.expanded, self.scroll, renderer);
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
