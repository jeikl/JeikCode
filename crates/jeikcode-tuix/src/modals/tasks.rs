use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{DiffPanelRow, DiffPanelSpan, DiffPanelTone, Renderer, UiLine};
use crate::state::UiState;

const MAX_LOG_TAIL_BYTES: u64 = 64 * 1024;

enum View {
    List,
    Log {
        task_id: String,
        command: String,
        log_path: String,
        lines: Vec<String>,
        scroll: usize,
        missing: bool,
        /// Auto-follow appended log lines while the viewer stays pinned at the
        /// bottom; scrolling up pauses follow, End / PageDown-to-bottom resumes.
        follow: bool,
    },
    Attach {
        task_id: String,
        command: String,
        log_path: String,
        lines: Vec<String>,
        scroll: usize,
        missing: bool,
        follow: bool,
        input: String,
        status: Option<String>,
        /// Service PTY: detaching with an empty draft hands input back to AI;
        /// a non-empty draft keeps user takeover and is restored on re-attach.
        release_to_agent: bool,
    },
}

pub struct TasksModal {
    view: View,
    selected: usize,
    pending_kill: Option<String>,
    status: Option<String>,
    last_list_ids: Vec<String>,
    attach_draft: Option<(String, String)>,
}

impl TasksModal {
    pub fn open() -> Self {
        Self {
            view: View::List,
            selected: 0,
            pending_kill: None,
            status: None,
            last_list_ids: Vec::new(),
            attach_draft: None,
        }
    }

    fn close(renderer: &mut dyn Renderer) -> ModalAction {
        renderer.render(UiLine::ModalOverlayClear);
        renderer.flush();
        ModalAction::Close
    }

    fn read_log_tail(path: &str) -> (Vec<String>, bool) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return (Vec::new(), true);
        }
        let mut file = match File::open(trimmed) {
            Ok(file) => file,
            Err(_) => return (Vec::new(), true),
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut bytes = Vec::new();
        if len > MAX_LOG_TAIL_BYTES {
            let _ = file.seek(SeekFrom::Start(len - MAX_LOG_TAIL_BYTES));
        }
        let _ = file.take(MAX_LOG_TAIL_BYTES + 1).read_to_end(&mut bytes);
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if len > MAX_LOG_TAIL_BYTES {
            if let Some(first_newline) = text.find('\n') {
                text = text[first_newline + 1..].to_string();
            }
        }
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.trim_end_matches('\r').to_string())
            .collect();
        if lines.is_empty() {
            (Vec::new(), false)
        } else {
            (lines, false)
        }
    }

    fn window_size() -> (u16, u16) {
        let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
        (w, h.saturating_sub(1).max(8))
    }

    fn redraw(&mut self, state: &UiState, renderer: &mut dyn Renderer) {
        let (win_width, win_height) = Self::window_size();
        let content_cap = (win_height as usize).saturating_sub(4).max(1);
        let (title, rows, footer) = match &mut self.view {
            View::List => {
                let title = DiffPanelRow::new(vec![DiffPanelSpan::new(
                    t(Msg::TasksModalTitle),
                    DiffPanelTone::Default,
                )
                .bold()]);
                let mut rows = Vec::new();
                if state.task_board.is_empty() {
                    rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                        t(Msg::TasksModalEmpty),
                        DiffPanelTone::Muted,
                    )]));
                } else {
                    let total = state.task_board.len();
                    let max_rows = content_cap;
                    let start = if self.selected >= max_rows {
                        self.selected + 1 - max_rows
                    } else {
                        0
                    };
                    if start > 0 {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↑ {start}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                    for (idx, task) in state.task_board.iter().enumerate().skip(start) {
                        if rows.len() >= max_rows {
                            break;
                        }
                        let selected = idx == self.selected;
                        let (kind_label, kind_tone, kind_glyph) = match task.kind {
                            jeikcode_kernel::tool::TaskKind::PromotedForeground => {
                                (t(Msg::TaskKindPromoted), DiffPanelTone::Brand, "● ")
                            }
                            jeikcode_kernel::tool::TaskKind::DetachedService if task.pty => {
                                (std::borrow::Cow::Borrowed("PTY"), DiffPanelTone::Add, "◆ ")
                            }
                            jeikcode_kernel::tool::TaskKind::DetachedService => {
                                (t(Msg::TaskKindDetached), DiffPanelTone::Add, "◆ ")
                            }
                            jeikcode_kernel::tool::TaskKind::UserHandoff => {
                                (t(Msg::TaskKindHandoff), DiffPanelTone::Warning, "◐ ")
                            }
                        };
                        let marker = if selected { "› " } else { "  " };
                        let tone = if selected {
                            DiffPanelTone::Highlight
                        } else {
                            DiffPanelTone::Default
                        };
                        let dur = crate::render::fmt_dur(std::time::Duration::from_secs(
                            task.uptime_secs,
                        ));
                        let mut spans = vec![
                            DiffPanelSpan::new(marker.to_string(), tone).bold(),
                            DiffPanelSpan::new(kind_glyph.to_string(), kind_tone),
                            DiffPanelSpan::new(format!("{kind_label} "), kind_tone),
                            DiffPanelSpan::new(
                                crate::width::truncate_with_ellipsis(
                                    &task.command.replace('\n', " "),
                                    64,
                                ),
                                tone,
                            ),
                            DiffPanelSpan::new(format!("  {dur}"), DiffPanelTone::Muted),
                        ];
                        if !task.task_id.is_empty() {
                            spans.push(DiffPanelSpan::new(
                                format!("  {}", task.task_id),
                                DiffPanelTone::Muted,
                            ));
                        }
                        if !task.log_path.is_empty() {
                            spans.push(DiffPanelSpan::new(
                                format!("  {}", task.log_path),
                                DiffPanelTone::Muted,
                            ));
                        }
                        rows.push(DiffPanelRow::new(spans));
                    }
                    if total > start + rows.len() {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↓ {}", total - (start + rows.len())),
                            DiffPanelTone::Muted,
                        )]));
                    }
                }
                let selected_kind = state.task_board.get(self.selected).map(|task| task.kind);
                let footer = if let Some(id) = self.pending_kill.as_deref() {
                    if selected_kind == Some(jeikcode_kernel::tool::TaskKind::UserHandoff) {
                        t(Msg::TasksKillHandoffHint { id }).into_owned()
                    } else {
                        t(Msg::TasksKillHint { id }).into_owned()
                    }
                } else if let Some(status) = self.status.as_deref() {
                    format!("{status} · {}", t(Msg::TasksModalHint))
                } else {
                    t(Msg::TasksModalHint).into_owned()
                };
                (title, rows, footer)
            }
            View::Log {
                task_id,
                command,
                log_path: _,
                lines,
                scroll,
                missing,
                follow,
            } => {
                let title = DiffPanelRow::new(vec![
                    DiffPanelSpan::new(
                        t(Msg::TasksLogTitle {
                            id: task_id.as_str(),
                        }),
                        DiffPanelTone::Default,
                    )
                    .bold(),
                    DiffPanelSpan::new(
                        format!("  {}", crate::width::truncate_with_ellipsis(command, 60)),
                        DiffPanelTone::Muted,
                    ),
                ]);
                let mut rows = Vec::new();
                if *missing {
                    rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                        t(Msg::TasksLogMissing),
                        DiffPanelTone::Warning,
                    )]));
                } else if lines.is_empty() {
                    rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                        "—",
                        DiffPanelTone::Muted,
                    )]));
                } else {
                    let window = content_cap.saturating_sub(1).max(1);
                    let max_scroll = lines.len().saturating_sub(window);
                    if *follow {
                        *scroll = max_scroll;
                    } else {
                        *scroll = (*scroll).min(max_scroll);
                    }
                    if *scroll > 0 {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↑ {scroll}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                    for (offset, line) in lines.iter().skip(*scroll).take(window).enumerate() {
                        rows.push(DiffPanelRow::new(vec![
                            DiffPanelSpan::new(
                                format!("{:>5} ", *scroll + offset + 1),
                                DiffPanelTone::Muted,
                            ),
                            DiffPanelSpan::new(line.clone(), DiffPanelTone::Default),
                        ]));
                    }
                    let remaining = lines.len().saturating_sub(*scroll + window);
                    if remaining > 0 && rows.len() < content_cap {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↓ {remaining}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                }
                (title, rows, t(Msg::TasksLogHint).into_owned())
            }
            View::Attach {
                task_id,
                command,
                log_path: _,
                lines,
                scroll,
                missing,
                follow,
                input,
                status,
                release_to_agent: _,
            } => {
                let title = DiffPanelRow::new(vec![
                    DiffPanelSpan::new(
                        t(Msg::TasksAttachTitle {
                            id: task_id.as_str(),
                        }),
                        DiffPanelTone::Warning,
                    )
                    .bold(),
                    DiffPanelSpan::new(
                        format!("  {}", crate::width::truncate_with_ellipsis(command, 60)),
                        DiffPanelTone::Muted,
                    ),
                ]);
                let mut rows = Vec::new();
                if *missing {
                    rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                        t(Msg::TasksLogMissing),
                        DiffPanelTone::Warning,
                    )]));
                } else if lines.is_empty() {
                    rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                        "—",
                        DiffPanelTone::Muted,
                    )]));
                } else {
                    let window = content_cap.saturating_sub(1).max(1);
                    let max_scroll = lines.len().saturating_sub(window);
                    if *follow {
                        *scroll = max_scroll;
                    } else {
                        *scroll = (*scroll).min(max_scroll);
                    }
                    if *scroll > 0 {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↑ {scroll}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                    for (offset, line) in lines.iter().skip(*scroll).take(window).enumerate() {
                        rows.push(DiffPanelRow::new(vec![
                            DiffPanelSpan::new(
                                format!("{:>5} ", *scroll + offset + 1),
                                DiffPanelTone::Muted,
                            ),
                            DiffPanelSpan::new(line.clone(), DiffPanelTone::Default),
                        ]));
                    }
                    let remaining = lines.len().saturating_sub(*scroll + window);
                    if remaining > 0 && rows.len() < content_cap {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↓ {remaining}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                }
                let mut footer = format!(
                    "{}: {}_  {}",
                    t(Msg::TasksAttachInputLabel),
                    input,
                    t(Msg::TasksAttachHint)
                );
                if let Some(status) = status.as_deref().filter(|s| !s.trim().is_empty()) {
                    footer.push_str(" · ");
                    footer.push_str(status);
                }
                (title, rows, footer)
            }
        };
        renderer.render(UiLine::DiffPanel {
            title,
            rows,
            footer,
            win_width,
            win_height,
        });
        renderer.flush();
    }
}

impl Modal for TasksModal {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        _buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        if matches!(code, KeyCode::Char('q')) && !matches!(&self.view, View::Attach { .. }) {
            return Ok(Self::close(renderer));
        }
        // Pull the authoritative snapshot every time the user interacts so the
        // list reflects a kill/exit that happened while the panel was open.
        crate::event_loop::refresh_task_board(state, ctx);
        let current = std::mem::replace(&mut self.view, View::List);
        match current {
            View::List => {
                let len = state.task_board.len();
                if self.selected >= len {
                    self.selected = len.saturating_sub(1);
                }
                match code {
                    KeyCode::Up => {
                        self.selected = self.selected.saturating_sub(1);
                        self.pending_kill = None;
                    }
                    KeyCode::Down => {
                        self.selected = self.selected.saturating_add(1).min(len.saturating_sub(1));
                        self.pending_kill = None;
                    }
                    KeyCode::Home | KeyCode::Char('g') => {
                        self.selected = 0;
                        self.pending_kill = None;
                    }
                    KeyCode::End | KeyCode::Char('G') => {
                        self.selected = len.saturating_sub(1);
                        self.pending_kill = None;
                    }
                    KeyCode::Enter if len > 0 => {
                        if let Some(task) = state.task_board.get(self.selected) {
                            let (lines, missing) = Self::read_log_tail(&task.log_path);
                            self.view = View::Log {
                                task_id: task.task_id.clone(),
                                command: task.command.clone(),
                                log_path: task.log_path.clone(),
                                lines,
                                scroll: 0,
                                missing,
                                follow: true,
                            };
                            self.pending_kill = None;
                            self.status = None;
                        }
                    }
                    KeyCode::Char('t') if len > 0 => {
                        if let Some(task) = state.task_board.get(self.selected) {
                            if task.pty {
                                let is_handoff =
                                    task.kind == jeikcode_kernel::tool::TaskKind::UserHandoff;
                                let already_user =
                                    is_handoff || task.input_owner.as_deref() == Some("user");
                                let mut unlocked = true;
                                if !already_user {
                                    if let Err(error) = jeikcode_capabilities::tools::bash_runtime::set_user_input_takeover_for_task(
                                        &task.task_id,
                                        true,
                                    ) {
                                        self.status = Some(error);
                                        unlocked = false;
                                    }
                                }
                                if unlocked {
                                    let input = self
                                        .attach_draft
                                        .as_ref()
                                        .filter(|(id, _)| id == &task.task_id)
                                        .map(|(_, draft)| draft.clone())
                                        .unwrap_or_default();
                                    let (lines, missing) = Self::read_log_tail(&task.log_path);
                                    self.view = View::Attach {
                                        task_id: task.task_id.clone(),
                                        command: task.command.clone(),
                                        log_path: task.log_path.clone(),
                                        lines,
                                        scroll: 0,
                                        missing,
                                        follow: true,
                                        input,
                                        status: None,
                                        release_to_agent: !is_handoff,
                                    };
                                    self.pending_kill = None;
                                    self.status = None;
                                }
                            } else {
                                self.status = Some(t(Msg::TasksAttachUnavailable).into_owned());
                            }
                        }
                    }
                    KeyCode::Char('k') if len > 0 => {
                        if let Some(task) = state.task_board.get(self.selected) {
                            let id = task.task_id.clone();
                            if self.pending_kill.as_deref() == Some(id.as_str()) {
                                let _ = jeikcode_capabilities::tools::bash_runtime::cancel_tasks_for_session(
                                    &ctx.current_session.id,
                                    jeikcode_kernel::task_coordinator::CancelScope::SingleTask(
                                        id.clone(),
                                    ),
                                );
                                crate::event_loop::refresh_task_board(state, ctx);
                                let still_there =
                                    state.task_board.iter().any(|task| task.task_id == id);
                                self.status = Some(if still_there {
                                    t(Msg::TasksKilling { id: id.as_str() }).into_owned()
                                } else {
                                    t(Msg::TasksKilled { id: id.as_str() }).into_owned()
                                });
                                self.pending_kill = None;
                                if self.selected >= state.task_board.len() {
                                    self.selected = state.task_board.len().saturating_sub(1);
                                }
                            } else {
                                self.pending_kill = Some(id);
                                self.status = None;
                            }
                        }
                    }
                    KeyCode::Esc => return Ok(Self::close(renderer)),
                    _ => {}
                }
            }
            View::Attach {
                task_id,
                command,
                log_path,
                lines,
                mut scroll,
                missing,
                mut follow,
                mut input,
                mut status,
                release_to_agent,
            } => {
                let content_cap = (Self::window_size().1 as usize).saturating_sub(4).max(1);
                let page = content_cap.saturating_sub(1).max(1);
                let max_scroll = lines.len().saturating_sub(page);
                let mut back = false;
                match code {
                    KeyCode::Esc => {
                        back = true;
                    }
                    KeyCode::Up => {
                        scroll = scroll.saturating_sub(1);
                        follow = false;
                    }
                    KeyCode::Down => {
                        scroll = scroll.saturating_add(1).min(max_scroll);
                        follow = scroll >= max_scroll;
                    }
                    KeyCode::PageUp => {
                        scroll = scroll.saturating_sub(page);
                        follow = false;
                    }
                    KeyCode::PageDown => {
                        scroll = scroll.saturating_add(page).min(max_scroll);
                        follow = scroll >= max_scroll;
                    }
                    KeyCode::Enter => {
                        let mut data = input.clone();
                        data.push('\n');
                        match jeikcode_capabilities::tools::bash_runtime::write_user_stdin_for_task(
                            &task_id, &data,
                        ) {
                            Ok(()) => {
                                input.clear();
                                status = None;
                            }
                            Err(error) => status = Some(error),
                        }
                    }
                    KeyCode::Backspace => {
                        input.pop();
                    }
                    KeyCode::Char(c) if _mods.contains(KeyModifiers::CONTROL) => {
                        if c.eq_ignore_ascii_case(&'c') {
                            match jeikcode_capabilities::tools::bash_runtime::write_user_stdin_for_task(
                                &task_id, "\u{3}",
                            ) {
                                Ok(()) => status = Some("^C sent".to_string()),
                                Err(error) => status = Some(error),
                            }
                        }
                    }
                    KeyCode::Char(c) => {
                        input.push(c);
                    }
                    _ => {}
                }
                if back {
                    if release_to_agent {
                        if input.trim().is_empty() {
                            let _ = jeikcode_capabilities::tools::bash_runtime::set_user_input_takeover_for_task(
                                &task_id, false,
                            );
                            if self
                                .attach_draft
                                .as_ref()
                                .is_some_and(|(id, _)| id == &task_id)
                            {
                                self.attach_draft = None;
                            }
                        } else {
                            self.attach_draft = Some((task_id.clone(), input.clone()));
                        }
                    }
                    self.view = View::List;
                } else {
                    self.view = View::Attach {
                        task_id,
                        command,
                        log_path,
                        lines,
                        scroll,
                        missing,
                        follow,
                        input,
                        status,
                        release_to_agent,
                    };
                }
            }
            View::Log {
                task_id,
                command,
                log_path,
                lines,
                mut scroll,
                missing,
                mut follow,
            } => {
                let content_cap = (Self::window_size().1 as usize).saturating_sub(4).max(1);
                let page = content_cap.saturating_sub(1).max(1);
                let max_scroll = lines.len().saturating_sub(page);
                let mut back = false;
                match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        scroll = scroll.saturating_sub(1);
                        follow = false;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        scroll = scroll.saturating_add(1).min(max_scroll);
                        follow = scroll >= max_scroll;
                    }
                    KeyCode::PageUp => {
                        scroll = scroll.saturating_sub(page);
                        follow = false;
                    }
                    KeyCode::PageDown => {
                        scroll = scroll.saturating_add(page).min(max_scroll);
                        follow = scroll >= max_scroll;
                    }
                    KeyCode::Home | KeyCode::Char('g') => {
                        scroll = 0;
                        follow = false;
                    }
                    KeyCode::End | KeyCode::Char('G') => {
                        scroll = max_scroll;
                        follow = true;
                    }
                    KeyCode::Esc | KeyCode::Left => {
                        back = true;
                    }
                    _ => {}
                }
                if back {
                    self.view = View::List;
                } else {
                    self.view = View::Log {
                        task_id,
                        command,
                        log_path,
                        lines,
                        scroll,
                        missing,
                        follow,
                    };
                }
            }
        }
        self.redraw(state, renderer);
        Ok(ModalAction::Continue)
    }

    fn draw(&self, _buf: &Buffer, state: &UiState, _ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        let mut copy = Self {
            view: match &self.view {
                View::List => View::List,
                View::Attach {
                    task_id,
                    command,
                    log_path,
                    lines,
                    scroll,
                    missing,
                    follow,
                    input,
                    status,
                    release_to_agent,
                } => View::Attach {
                    task_id: task_id.clone(),
                    command: command.clone(),
                    log_path: log_path.clone(),
                    lines: lines.clone(),
                    scroll: *scroll,
                    missing: *missing,
                    follow: *follow,
                    input: input.clone(),
                    status: status.clone(),
                    release_to_agent: *release_to_agent,
                },
                View::Log {
                    task_id,
                    command,
                    log_path,
                    lines,
                    scroll,
                    missing,
                    follow,
                } => View::Log {
                    task_id: task_id.clone(),
                    command: command.clone(),
                    log_path: log_path.clone(),
                    lines: lines.clone(),
                    scroll: *scroll,
                    missing: *missing,
                    follow: *follow,
                },
            },
            selected: self.selected,
            pending_kill: self.pending_kill.clone(),
            status: self.status.clone(),
            last_list_ids: self.last_list_ids.clone(),
            attach_draft: self.attach_draft.clone(),
        };
        copy.redraw(state, renderer);
    }

    fn tick(&mut self, state: &UiState, _ctx: &LoopCtx) -> bool {
        match &mut self.view {
            View::List => {
                let ids: Vec<String> = state
                    .task_board
                    .iter()
                    .map(|task| task.task_id.clone())
                    .collect();
                if ids == self.last_list_ids {
                    return false;
                }
                self.last_list_ids = ids;
                if self.selected >= state.task_board.len() {
                    self.selected = state.task_board.len().saturating_sub(1);
                }
                true
            }
            View::Log {
                log_path,
                lines,
                scroll,
                missing,
                follow,
                ..
            }
            | View::Attach {
                log_path,
                lines,
                scroll,
                missing,
                follow,
                ..
            } => {
                if !*follow {
                    return false;
                }
                let (new_lines, new_missing) = Self::read_log_tail(log_path);
                if new_lines == *lines && new_missing == *missing {
                    return false;
                }
                *lines = new_lines;
                *missing = new_missing;
                let content_cap = (Self::window_size().1 as usize).saturating_sub(4).max(1);
                let page = content_cap.saturating_sub(1).max(1);
                *scroll = lines.len().saturating_sub(page);
                true
            }
        }
    }

    fn handle_paste(
        &mut self,
        text: &str,
        _buf: &mut Buffer,
        _state: &mut UiState,
        _ctx: &mut LoopCtx,
        _renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        if let View::Attach { input, .. } = &mut self.view {
            input.push_str(text);
        }
        Ok(ModalAction::Continue)
    }

    fn captures_all_keys(&self) -> bool {
        true
    }
}
