use std::collections::HashSet;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{DiffPanelRow, DiffPanelSpan, DiffPanelTone, Renderer, UiLine};
use crate::state::{ProcessEntry, ProcessEntryKind, UiState};

/// Bounded window height for an expanded process entry. Long thinking/tool
/// bodies are scrolled inside this window instead of flooding the panel.
const MAX_EXPANDED_LINES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProcessViewNode {
    Entry(usize),
    WaitGroup {
        key: String,
        wait_count: usize,
        children: Vec<usize>,
    },
}

fn is_wait_group_member(entry: &ProcessEntry) -> bool {
    entry.is_wait()
        || matches!(
            entry.kind,
            ProcessEntryKind::Thinking | ProcessEntryKind::SystemEvent
        )
}

/// Collapse a maximal run of waits / thinking / system events into one
/// `wait ×N` node when N (wait calls only) is at least 2. Runs with fewer than
/// two waits stay flat in original order.
pub(crate) fn build_process_view_nodes(entries: &[ProcessEntry]) -> Vec<ProcessViewNode> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        if is_wait_group_member(&entries[i]) {
            let start = i;
            let mut children = Vec::new();
            let mut wait_count = 0usize;
            while i < entries.len() && is_wait_group_member(&entries[i]) {
                if entries[i].is_wait() {
                    wait_count += 1;
                }
                children.push(i);
                i += 1;
            }
            if wait_count >= 2 {
                let anchor = if entries[start].id.is_empty() {
                    format!("idx-{start}")
                } else {
                    entries[start].id.clone()
                };
                out.push(ProcessViewNode::WaitGroup {
                    key: format!("wg:{anchor}"),
                    wait_count,
                    children,
                });
            } else {
                for idx in children {
                    out.push(ProcessViewNode::Entry(idx));
                }
            }
            continue;
        }
        out.push(ProcessViewNode::Entry(i));
        i += 1;
    }
    out
}

#[derive(Debug, Clone)]
enum VisibleNode {
    Entry {
        idx: usize,
        depth: u8,
    },
    WaitGroupHeader {
        key: String,
        wait_count: usize,
        expanded: bool,
        children: Vec<usize>,
        depth: u8,
    },
}

fn build_visible_nodes(
    entries: &[ProcessEntry],
    expanded_groups: &HashSet<String>,
) -> Vec<VisibleNode> {
    let mut out = Vec::new();
    for node in build_process_view_nodes(entries) {
        match node {
            ProcessViewNode::Entry(idx) => out.push(VisibleNode::Entry { idx, depth: 0 }),
            ProcessViewNode::WaitGroup {
                key,
                wait_count,
                children,
            } => {
                let expanded = expanded_groups.contains(&key);
                out.push(VisibleNode::WaitGroupHeader {
                    key: key.clone(),
                    wait_count,
                    expanded,
                    children: children.clone(),
                    depth: 0,
                });
                if expanded {
                    for child in children {
                        out.push(VisibleNode::Entry {
                            idx: child,
                            depth: 1,
                        });
                    }
                }
            }
        }
    }
    out
}

fn entry_expanded(
    state: &UiState,
    expanded_entries: &HashSet<usize>,
    collapsed_entries: &HashSet<usize>,
    idx: usize,
) -> bool {
    let Some(entry) = state.process_entries.get(idx) else {
        return false;
    };
    if entry.is_wait() {
        return false;
    }
    if state.show_tool_output {
        !collapsed_entries.contains(&idx)
    } else {
        expanded_entries.contains(&idx)
    }
}

pub struct ProcessModal {
    /// Index in the currently visible selectable nodes (top-level entries and
    /// expanded wait-group children).
    selected: usize,
    expanded_groups: HashSet<String>,
    /// Key-details mode per-entry expansion state.
    expanded_entries: HashSet<usize>,
    /// Full-details mode per-entry manual collapse state (default expanded).
    collapsed_entries: HashSet<usize>,
    scroll: usize,
}

impl ProcessModal {
    pub fn open() -> Self {
        Self {
            selected: 0,
            expanded_groups: HashSet::new(),
            expanded_entries: HashSet::new(),
            collapsed_entries: HashSet::new(),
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
        expanded_groups: &HashSet<String>,
        expanded_entries: &HashSet<usize>,
        collapsed_entries: &HashSet<usize>,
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
        let mut header_rows: Vec<usize> = Vec::new();
        let nodes = build_visible_nodes(&state.process_entries, expanded_groups);
        if nodes.is_empty() {
            rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                t(Msg::ProcessModalEmpty),
                DiffPanelTone::Muted,
            )]));
        } else {
            let selected = selected.min(nodes.len().saturating_sub(1));
            let full_details = state.show_tool_output;
            for (node_pos, node) in nodes.iter().enumerate() {
                header_rows.push(rows.len());
                let is_selected = node_pos == selected;
                let main_tone = if is_selected {
                    DiffPanelTone::Highlight
                } else {
                    DiffPanelTone::Default
                };
                match node {
                    VisibleNode::WaitGroupHeader {
                        wait_count,
                        expanded,
                        depth,
                        ..
                    } => {
                        let indent = "  ".repeat(*depth as usize);
                        let marker = if is_selected { "› " } else { "  " };
                        let fold = if *expanded { "▾ " } else { "▸ " };
                        rows.push(DiffPanelRow::new(vec![
                            DiffPanelSpan::new(format!("{indent}{marker}{fold}"), main_tone).bold(),
                            DiffPanelSpan::new(
                                format!("wait ×{wait_count}"),
                                if is_selected {
                                    DiffPanelTone::Highlight
                                } else {
                                    DiffPanelTone::Brand
                                },
                            )
                            .bold(),
                        ]));
                    }
                    VisibleNode::Entry { idx, depth } => {
                        let Some(entry) = state.process_entries.get(*idx) else {
                            continue;
                        };
                        let indent = "  ".repeat(*depth as usize);
                        let marker = if is_selected { "› " } else { "  " };
                        if entry.is_wait() {
                            let mut spans = vec![
                                DiffPanelSpan::new(format!("{indent}{marker}"), main_tone).bold(),
                                DiffPanelSpan::new("wait", DiffPanelTone::Brand),
                            ];
                            match entry.success {
                                Some(true) => {
                                    spans.push(DiffPanelSpan::new(" ✓", DiffPanelTone::Add))
                                }
                                Some(false) => {
                                    spans.push(DiffPanelSpan::new(" ✗", DiffPanelTone::Remove))
                                }
                                None => {}
                            }
                            rows.push(DiffPanelRow::new(spans));
                            continue;
                        }
                        let is_expanded =
                            entry_expanded(state, expanded_entries, collapsed_entries, *idx);
                        let kind_label = match entry.kind {
                            ProcessEntryKind::Thinking => t(Msg::ProcessKindThinking),
                            ProcessEntryKind::Tool => t(Msg::ProcessKindTool),
                            ProcessEntryKind::SystemEvent => t(Msg::ProcessKindEvent),
                        };
                        let fold = if is_expanded { "▾ " } else { "▸ " };
                        let mut spans = vec![
                            DiffPanelSpan::new(format!("{indent}{marker}{fold}"), main_tone).bold(),
                            DiffPanelSpan::new(format!("[{kind_label}] "), DiffPanelTone::Brand),
                            DiffPanelSpan::new(
                                crate::width::truncate_with_ellipsis(
                                    &entry.title.replace('\n', " "),
                                    96,
                                ),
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
                            Some(false) => {
                                spans.push(DiffPanelSpan::new(" ✗", DiffPanelTone::Remove))
                            }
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
                                    format!("{indent}    │ —"),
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
                                    format!("{indent}    ↑ {off}"),
                                    DiffPanelTone::Muted,
                                )]));
                            }
                            for line in lines.iter().skip(off).take(MAX_EXPANDED_LINES) {
                                let clipped = crate::width::truncate_with_ellipsis(line, 220);
                                rows.push(DiffPanelRow::new(vec![
                                    DiffPanelSpan::new(
                                        format!("{indent}    │ "),
                                        DiffPanelTone::Muted,
                                    ),
                                    DiffPanelSpan::new(clipped, DiffPanelTone::Muted),
                                ]));
                            }
                            let remaining = lines.len().saturating_sub(off + MAX_EXPANDED_LINES);
                            if remaining > 0 {
                                rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                                    format!("{indent}    ↓ {remaining}"),
                                    DiffPanelTone::Muted,
                                )]));
                            }
                        }
                    }
                }
            }
            let _ = full_details;
        }
        let selected = selected.min(nodes.len().saturating_sub(1));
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
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            return Ok(Self::close(renderer));
        }
        if state.process_entries.is_empty() {
            Self::render_view(
                state,
                self.selected,
                &self.expanded_groups,
                &self.expanded_entries,
                &self.collapsed_entries,
                self.scroll,
                renderer,
            );
            return Ok(ModalAction::Continue);
        }
        let nodes = build_visible_nodes(&state.process_entries, &self.expanded_groups);
        let len = nodes.len();
        if len == 0 {
            return Ok(ModalAction::Continue);
        }
        if self.selected >= len {
            self.selected = len - 1;
        }
        let selected_node = nodes.get(self.selected).cloned();
        match code {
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
                match selected_node {
                    Some(VisibleNode::WaitGroupHeader { key, .. }) => {
                        if !self.expanded_groups.insert(key.clone()) {
                            self.expanded_groups.remove(&key);
                        }
                    }
                    Some(VisibleNode::Entry { idx, .. }) => {
                        let expandable = state
                            .process_entries
                            .get(idx)
                            .is_some_and(|entry| !entry.is_wait());
                        if expandable {
                            if state.show_tool_output {
                                if !self.collapsed_entries.insert(idx) {
                                    self.collapsed_entries.remove(&idx);
                                }
                            } else if !self.expanded_entries.insert(idx) {
                                self.expanded_entries.remove(&idx);
                            }
                        }
                    }
                    None => {}
                }
                self.scroll = 0;
            }
            KeyCode::PageDown => {
                let scrollable = match selected_node {
                    Some(VisibleNode::Entry { idx, .. }) => {
                        entry_expanded(state, &self.expanded_entries, &self.collapsed_entries, idx)
                    }
                    _ => false,
                };
                if scrollable {
                    let max = Self::body_scroll_max(state, self.selected_entry_idx(&nodes));
                    self.scroll = (self.scroll + MAX_EXPANDED_LINES).min(max);
                } else {
                    self.selected = (self.selected + 1).min(len - 1);
                    self.scroll = 0;
                }
            }
            KeyCode::PageUp => {
                let scrollable = match selected_node {
                    Some(VisibleNode::Entry { idx, .. }) => {
                        entry_expanded(state, &self.expanded_entries, &self.collapsed_entries, idx)
                    }
                    _ => false,
                };
                if scrollable {
                    self.scroll = self.scroll.saturating_sub(MAX_EXPANDED_LINES);
                } else {
                    self.selected = self.selected.saturating_sub(1);
                    self.scroll = 0;
                }
            }
            _ => {}
        }
        Self::render_view(
            state,
            self.selected,
            &self.expanded_groups,
            &self.expanded_entries,
            &self.collapsed_entries,
            self.scroll,
            renderer,
        );
        Ok(ModalAction::Continue)
    }

    fn draw(&self, _buf: &Buffer, state: &UiState, _ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        Self::render_view(
            state,
            self.selected,
            &self.expanded_groups,
            &self.expanded_entries,
            &self.collapsed_entries,
            self.scroll,
            renderer,
        );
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

impl ProcessModal {
    fn selected_entry_idx(&self, nodes: &[VisibleNode]) -> usize {
        match nodes.get(self.selected) {
            Some(VisibleNode::Entry { idx, .. }) => *idx,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ProcessEntry;

    fn entry(id: &str, kind: ProcessEntryKind, tool_name: Option<&str>) -> ProcessEntry {
        ProcessEntry {
            id: id.to_string(),
            kind,
            tool_name: tool_name.map(str::to_string),
            title: tool_name.unwrap_or(id).to_string(),
            body: String::new(),
            summary: String::new(),
            success: None,
            started_at: None,
            elapsed: None,
        }
    }

    fn wait(id: &str) -> ProcessEntry {
        entry(id, ProcessEntryKind::Tool, Some("wait"))
    }

    fn thinking(id: &str) -> ProcessEntry {
        entry(id, ProcessEntryKind::Thinking, None)
    }

    fn event(id: &str) -> ProcessEntry {
        entry(id, ProcessEntryKind::SystemEvent, None)
    }

    fn other_tool(id: &str) -> ProcessEntry {
        entry(id, ProcessEntryKind::Tool, Some("read"))
    }

    #[test]
    fn single_wait_is_not_grouped() {
        let entries = vec![thinking("t0"), wait("w0"), thinking("t1")];
        assert_eq!(
            build_process_view_nodes(&entries),
            vec![
                ProcessViewNode::Entry(0),
                ProcessViewNode::Entry(1),
                ProcessViewNode::Entry(2),
            ]
        );
    }

    #[test]
    fn consecutive_and_interleaved_waits_group_in_order() {
        let entries = vec![
            wait("w0"),
            wait("w1"),
            wait("w2"),
            thinking("t3"),
            wait("w4"),
        ];
        assert_eq!(
            build_process_view_nodes(&entries),
            vec![ProcessViewNode::WaitGroup {
                key: "wg:w0".to_string(),
                wait_count: 4,
                children: vec![0, 1, 2, 3, 4],
            }]
        );
    }

    #[test]
    fn progress_and_system_events_do_not_break_wait_group() {
        let entries = vec![wait("w0"), event("e1"), wait("w2"), thinking("t3")];
        assert_eq!(
            build_process_view_nodes(&entries),
            vec![ProcessViewNode::WaitGroup {
                key: "wg:w0".to_string(),
                wait_count: 2,
                children: vec![0, 1, 2, 3],
            }]
        );
    }

    #[test]
    fn non_wait_tool_breaks_wait_group_and_lone_wait_stays_flat() {
        let entries = vec![wait("w0"), wait("w1"), other_tool("r2"), wait("w3")];
        assert_eq!(
            build_process_view_nodes(&entries),
            vec![
                ProcessViewNode::WaitGroup {
                    key: "wg:w0".to_string(),
                    wait_count: 2,
                    children: vec![0, 1],
                },
                ProcessViewNode::Entry(2),
                ProcessViewNode::Entry(3),
            ]
        );
    }

    #[test]
    fn full_detail_mode_expands_entries_while_key_details_stays_collapsed() {
        let mut state = UiState::new();
        state.process_entries = vec![thinking("t0")];
        let expanded_entries = HashSet::new();
        let collapsed_entries = HashSet::new();
        state.show_tool_output = false;
        assert!(!entry_expanded(
            &state,
            &expanded_entries,
            &collapsed_entries,
            0
        ));
        state.show_tool_output = true;
        assert!(entry_expanded(
            &state,
            &expanded_entries,
            &collapsed_entries,
            0
        ));
    }
}
