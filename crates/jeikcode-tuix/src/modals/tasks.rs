use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use zeroize::Zeroizing;

use super::{Modal, ModalAction};
use crate::event_loop::{Buffer, LoopCtx};
use crate::i18n::{t, Msg};
use crate::render::{DiffPanelRow, DiffPanelSpan, DiffPanelTone, Renderer, UiLine};
use crate::state::UiState;

const MAX_LOG_TAIL_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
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
        input: Zeroizing<String>,
        /// Character cursor offset inside `input` for full in-line editing.
        cursor: usize,
        status: Option<String>,
        /// Service PTY: detaching with an empty draft hands input back to AI;
        /// a non-empty draft keeps user takeover and is restored on re-attach.
        release_to_agent: bool,
        /// Current authoritative owner (`"user"` | `"agent"`) and epoch.
        input_owner: Option<String>,
        owner_epoch: u64,
        running: bool,
        /// Monotonic live log/state revision used to skip idle `tick()` reads.
        last_log_rev: u64,
        /// Tail output snapshot used to auto-detect password/secret prompts.
        output_tail_for_mask: String,
        /// Optional explicit toggle (`Ctrl+H`) overriding automatic masking.
        mask_override: Option<bool>,
    },
}

pub struct TasksModal {
    view: View,
    selected: usize,
    pending_kill: Option<String>,
    status: Option<String>,
    last_list_sig: Vec<(String, Option<String>, u64)>,
    /// 按 task_id 隔离保存未发送草稿，支持在多个 PTY 终端间用 Tab 无损切换。
    attach_drafts: HashMap<String, Zeroizing<String>>,
}

impl TasksModal {
    pub fn open() -> Self {
        Self {
            view: View::List,
            selected: 0,
            pending_kill: None,
            status: None,
            last_list_sig: Vec::new(),
            attach_drafts: HashMap::new(),
        }
    }

    /// Directly open a specific task's attach view (e.g., clicking a footer task row).
    pub fn open_attach(task_id: &str, state: &UiState) -> Self {
        let mut modal = Self::open();
        if let Some(task) = state.task_board.iter().find(|t| t.task_id == task_id) {
            if task.pty {
                modal.enter_attach_for(task);
            } else {
                let (lines, missing) = Self::read_log_tail(&task.log_path);
                modal.view = View::Log {
                    task_id: task.task_id.clone(),
                    command: task.command.clone(),
                    log_path: task.log_path.clone(),
                    lines,
                    scroll: 0,
                    missing,
                    follow: true,
                };
            }
        }
        modal
    }

    /// Jump straight to the first PTY waiting for user input (e.g., `Ctrl+G`),
    /// otherwise open the task list.
    pub fn open_waiting_pty(state: &UiState) -> Self {
        let waiting = state
            .task_board
            .iter()
            .find(|t| {
                t.pty
                    && (t.kind == jeikcode_kernel::tool::TaskKind::UserHandoff
                        || t.input_owner.as_deref() == Some("user"))
            })
            .or_else(|| state.task_board.iter().find(|t| t.pty));
        if let Some(task) = waiting {
            if task.kind == jeikcode_kernel::tool::TaskKind::UserHandoff
                || task.input_owner.as_deref() == Some("user")
            {
                return Self::open_attach(&task.task_id, state);
            }
        }
        Self::open()
    }

    fn ordered_pty_tasks(
        state: &UiState,
    ) -> Vec<&jeikcode_capabilities::tools::bash_runtime::ActiveBackgroundTask> {
        let mut ptys: Vec<_> = state.task_board.iter().filter(|t| t.pty).collect();
        ptys.sort_by_key(|t| {
            let waiting = t.kind == jeikcode_kernel::tool::TaskKind::UserHandoff
                || t.input_owner.as_deref() == Some("user");
            (!waiting, t.started_at_ms)
        });
        ptys
    }

    fn read_attach_output(
        task_id: &str,
        log_path: &str,
    ) -> (Vec<String>, bool, bool, Option<String>, u64, u64, String) {
        if let Some(snap) = jeikcode_capabilities::tools::bash_runtime::read_live_pty_output(
            task_id,
            MAX_LOG_TAIL_BYTES as usize,
        ) {
            let lines = Self::split_output_lines(&snap.text);
            return (
                lines,
                false,
                snap.running,
                snap.input_owner,
                snap.owner_epoch,
                snap.log_rev,
                snap.output_tail_for_mask,
            );
        }
        let (lines, missing) = Self::read_log_tail(log_path);
        let tail = lines
            .iter()
            .rev()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        (lines, missing, false, None, 0, 0, tail)
    }

    fn split_output_lines(text: &str) -> Vec<String> {
        let normalized = text.replace("\r\n", "\n");
        let mut out = Vec::new();
        for raw_line in normalized.split('\n') {
            // 兼容进度条 CR 覆盖输出，只保留每行最后一段可见帧。
            let visible = raw_line.rsplit('\r').next().unwrap_or(raw_line);
            out.push(visible.to_string());
        }
        if out.len() > 1 && out.last().is_some_and(|last| last.is_empty()) {
            out.pop();
        }
        out
    }

    fn enter_attach_for(
        &mut self,
        task: &jeikcode_capabilities::tools::bash_runtime::ActiveBackgroundTask,
    ) {
        let is_handoff = task.kind == jeikcode_kernel::tool::TaskKind::UserHandoff;
        let input = self
            .attach_drafts
            .get(&task.task_id)
            .cloned()
            .unwrap_or_else(|| Zeroizing::new(String::new()));
        let cursor = input.chars().count();
        let (lines, missing, running, live_owner, live_epoch, log_rev, tail) =
            Self::read_attach_output(&task.task_id, &task.log_path);
        let owner = live_owner.or_else(|| task.input_owner.clone());
        let epoch = if live_epoch > 0 {
            live_epoch
        } else {
            task.owner_epoch
        };
        let status = None;
        self.view = View::Attach {
            task_id: task.task_id.clone(),
            command: task.command.clone(),
            log_path: task.log_path.clone(),
            lines,
            scroll: 0,
            missing,
            follow: true,
            input,
            cursor,
            status,
            release_to_agent: !is_handoff,
            input_owner: owner,
            owner_epoch: epoch,
            running,
            last_log_rev: log_rev,
            output_tail_for_mask: tail,
            mask_override: None,
        };
        self.pending_kill = None;
        self.status = None;
    }

    fn try_close_on_ctrl_g(
        &mut self,
        code: KeyCode,
        mods: KeyModifiers,
        renderer: &mut dyn Renderer,
    ) -> Option<ModalAction> {
        if !crate::input::key_action::is_ctrl_letter(code, mods, 'g') {
            return None;
        }
        if let View::Attach {
            task_id,
            input,
            release_to_agent,
            ..
        } = &self.view
        {
            if *release_to_agent && input.trim().is_empty() {
                use jeikcode_daemon::session_host::{InProcessSessionHost, SessionClient};
                let _ = InProcessSessionHost::new().set_task_input_owner(task_id, false);
                self.attach_drafts.remove(task_id);
            } else if input.is_empty() {
                self.attach_drafts.remove(task_id);
            } else {
                self.attach_drafts.insert(task_id.clone(), input.clone());
            }
        }
        Some(Self::close(renderer))
    }

    fn apply_paste_text(&mut self, text: &str) {
        if let View::Attach {
            input,
            cursor,
            input_owner,
            running,
            ..
        } = &mut self.view
        {
            if !*running || input_owner.as_deref() != Some("user") {
                return;
            }
            let cur = (*cursor).min(input.chars().count());
            let byte_pos = input
                .char_indices()
                .nth(cur)
                .map(|(b, _)| b)
                .unwrap_or(input.len());
            input.insert_str(byte_pos, text);
            *cursor = cur + text.chars().count();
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
                                let label = if task.input_owner.as_deref() == Some("user") {
                                    t(Msg::SystemEventOwnerUser)
                                } else {
                                    t(Msg::SystemEventOwnerAgent)
                                };
                                (label, DiffPanelTone::Warning, "◐ ")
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
                let footer = if let Some(id) = self.pending_kill.as_deref() {
                    t(Msg::TasksKillHint { id }).into_owned()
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
                cursor,
                status: _,
                release_to_agent: _,
                input_owner,
                owner_epoch: _,
                running,
                last_log_rev: _,
                output_tail_for_mask,
                mask_override,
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
                let ptys = Self::ordered_pty_tasks(state);
                if !ptys.is_empty() {
                    let mut tab_spans = Vec::new();
                    for (idx, pty) in ptys.iter().enumerate() {
                        if idx > 0 {
                            tab_spans.push(DiffPanelSpan::new("  ", DiffPanelTone::Muted));
                        }
                        let active = pty.task_id == *task_id;
                        let waiting = pty.kind == jeikcode_kernel::tool::TaskKind::UserHandoff
                            || pty.input_owner.as_deref() == Some("user");
                        let short_id = if pty.task_id.len() > 12 {
                            &pty.task_id[..12]
                        } else {
                            pty.task_id.as_str()
                        };
                        let label = if waiting {
                            format!("[{short_id}:{}]", t(Msg::TasksPtyWaitingBadge))
                        } else {
                            format!("[{short_id}]")
                        };
                        let tone = if active {
                            DiffPanelTone::Highlight
                        } else if waiting {
                            DiffPanelTone::Warning
                        } else {
                            DiffPanelTone::Muted
                        };
                        let span = DiffPanelSpan::new(label, tone);
                        tab_spans.push(if active { span.bold() } else { span });
                    }
                    rows.push(DiffPanelRow::new(tab_spans));
                }
                let input_enabled = *running && input_owner.as_deref() == Some("user");
                let auto_masked = jeikcode_capabilities::tools::bash_pty::looks_sensitive_input(
                    input.as_str(),
                    output_tail_for_mask,
                );
                let masked = mask_override.unwrap_or(auto_masked);
                let composer = if input_enabled {
                    let chars = input.chars().count();
                    let cur = (*cursor).min(chars);
                    let text = if masked {
                        "•".repeat(chars)
                    } else {
                        input.as_str().to_string()
                    };
                    crate::render::ModalComposerBox {
                        text,
                        cursor_char: Some(cur),
                        locked: false,
                    }
                } else {
                    // Agent 接管或进程已退出时禁止输入并隐藏光标。
                    crate::render::ModalComposerBox {
                        text: String::new(),
                        cursor_char: None,
                        locked: true,
                    }
                };
                // 提前估算多行输入框占用行数，与渲染端保持一致，避免换行挤掉最新输出行。
                let max_composer_rows = (win_height as usize)
                    .saturating_sub(6)
                    .clamp(1, crate::render::MAX_INPUT_ROWS);
                let composer_rows = if input_enabled {
                    let (safe, cursor_byte) = crate::render::sanitize_composer_text_and_cursor(
                        &composer.text,
                        composer.cursor_char,
                    );
                    // 按 JediTerm 保守列预算预留尾列，确保任何终端都不裁剪输出末尾。
                    let text_budget = (win_width as usize).saturating_sub(3);
                    let wrapped = if text_budget == 0 {
                        1
                    } else {
                        crate::width::wrap_with_cursor(&safe, text_budget, cursor_byte)
                            .0
                            .len()
                    };
                    wrapped.clamp(1, max_composer_rows)
                } else {
                    1
                };
                let attach_cap = (win_height as usize)
                    .saturating_sub(5 + composer_rows)
                    .max(1);
                let output_cap = attach_cap.saturating_sub(rows.len()).max(1);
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
                    let window = output_cap.saturating_sub(1).max(1);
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
                    if remaining > 0 && rows.len() < attach_cap {
                        rows.push(DiffPanelRow::new(vec![DiffPanelSpan::new(
                            format!("↓ {remaining}"),
                            DiffPanelTone::Muted,
                        )]));
                    }
                }
                let (owner_hint, owner_tone) = if !*running {
                    (t(Msg::TasksPtyExited).into_owned(), DiffPanelTone::Muted)
                } else if input_owner.as_deref() == Some("user") {
                    (
                        t(Msg::SystemEventOwnerUser).into_owned(),
                        DiffPanelTone::Add,
                    )
                } else {
                    (
                        t(Msg::SystemEventOwnerAgent).into_owned(),
                        DiffPanelTone::Warning,
                    )
                };
                let mut status_spans =
                    vec![DiffPanelSpan::new(format!("[{owner_hint}]"), owner_tone).bold()];
                if input_enabled {
                    let mask_label = if masked {
                        t(Msg::TasksPtyMaskOn)
                    } else {
                        t(Msg::TasksPtyMaskOff)
                    };
                    status_spans.push(DiffPanelSpan::new(
                        format!("  {mask_label} · {}", t(Msg::TasksPtyTabHint)),
                        DiffPanelTone::Muted,
                    ));
                } else {
                    status_spans.push(DiffPanelSpan::new(
                        format!("  {}", t(Msg::TasksPtyLockedHint)),
                        DiffPanelTone::Muted,
                    ));
                }
                renderer.render(UiLine::PtyPanel {
                    title,
                    rows,
                    composer,
                    status: DiffPanelRow::new(status_spans),
                    win_width,
                    win_height,
                });
                renderer.flush();
                return;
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
        // Ctrl+G 切换语义：再次按下直接退出终端面板回到主对话界面。
        if let Some(action) = self.try_close_on_ctrl_g(code, _mods, renderer) {
            return Ok(action);
        }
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
                        if let Some(task) = state.task_board.get(self.selected).cloned() {
                            if task.pty {
                                let is_handoff =
                                    task.kind == jeikcode_kernel::tool::TaskKind::UserHandoff;
                                let already_user =
                                    is_handoff || task.input_owner.as_deref() == Some("user");
                                if !already_user {
                                    self.status =
                                        Some(t(Msg::TasksPtyAgentControlled).into_owned());
                                } else {
                                    self.enter_attach_for(&task);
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
                                use jeikcode_daemon::session_host::{
                                    InProcessSessionHost, SessionClient,
                                };
                                let _ = InProcessSessionHost::new()
                                    .kill_task(&ctx.current_session.id, &id);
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
                mut lines,
                mut scroll,
                mut missing,
                mut follow,
                mut input,
                mut cursor,
                mut status,
                release_to_agent,
                mut input_owner,
                mut owner_epoch,
                mut running,
                mut last_log_rev,
                mut output_tail_for_mask,
                mut mask_override,
            } => {
                use jeikcode_daemon::session_host::{
                    InProcessSessionHost, SessionClient, WriteStdinAck,
                };
                let content_cap = (Self::window_size().1 as usize).saturating_sub(6).max(1);
                let page = content_cap.saturating_sub(1).max(1);
                let max_scroll = lines.len().saturating_sub(page);
                let input_enabled = running && input_owner.as_deref() == Some("user");
                let mut back = false;
                let mut switch_target: Option<
                    jeikcode_capabilities::tools::bash_runtime::ActiveBackgroundTask,
                > = None;
                let host = InProcessSessionHost::new();
                let char_len = input.chars().count();
                if cursor > char_len {
                    cursor = char_len;
                }
                let char_to_byte = |s: &str, idx: usize| -> usize {
                    s.char_indices().nth(idx).map(|(b, _)| b).unwrap_or(s.len())
                };
                match code {
                    KeyCode::Esc => {
                        back = true;
                    }
                    KeyCode::Left if input_enabled => {
                        cursor = cursor.saturating_sub(1);
                    }
                    KeyCode::Right if input_enabled => {
                        cursor = (cursor + 1).min(input.chars().count());
                    }
                    KeyCode::Home if input_enabled => {
                        cursor = 0;
                    }
                    KeyCode::End if input_enabled => {
                        cursor = input.chars().count();
                    }
                    KeyCode::Delete if input_enabled => {
                        let len_chars = input.chars().count();
                        if cursor < len_chars {
                            let start = char_to_byte(input.as_str(), cursor);
                            let end = char_to_byte(input.as_str(), cursor + 1);
                            input.replace_range(start..end, "");
                        }
                    }
                    KeyCode::Tab | KeyCode::BackTab => {
                        let ptys = Self::ordered_pty_tasks(state);
                        if ptys.len() > 1 {
                            let cur_idx =
                                ptys.iter().position(|p| p.task_id == task_id).unwrap_or(0);
                            let next_idx = if matches!(code, KeyCode::Tab) {
                                (cur_idx + 1) % ptys.len()
                            } else {
                                (cur_idx + ptys.len() - 1) % ptys.len()
                            };
                            switch_target = Some(ptys[next_idx].clone());
                        }
                    }
                    KeyCode::Up => {
                        scroll = scroll.saturating_sub(1);
                        follow = false;
                    }
                    KeyCode::Down => {
                        let was_follow = follow;
                        scroll = scroll.saturating_add(1).min(max_scroll);
                        follow = scroll >= max_scroll;
                        if !was_follow && follow {
                            let (nl, nm, nr, no, ne, nrev, nt) =
                                Self::read_attach_output(&task_id, &log_path);
                            lines = nl;
                            missing = nm;
                            running = nr;
                            if no.is_some() {
                                input_owner = no;
                            }
                            owner_epoch = ne;
                            last_log_rev = nrev;
                            output_tail_for_mask = nt;
                        }
                    }
                    KeyCode::PageUp => {
                        scroll = scroll.saturating_sub(page);
                        follow = false;
                    }
                    KeyCode::PageDown => {
                        let was_follow = follow;
                        scroll = scroll.saturating_add(page).min(max_scroll);
                        follow = scroll >= max_scroll;
                        if !was_follow && follow {
                            let (nl, nm, nr, no, ne, nrev, nt) =
                                Self::read_attach_output(&task_id, &log_path);
                            lines = nl;
                            missing = nm;
                            running = nr;
                            if no.is_some() {
                                input_owner = no;
                            }
                            owner_epoch = ne;
                            last_log_rev = nrev;
                            output_tail_for_mask = nt;
                        }
                    }
                    KeyCode::Enter if input_enabled && _mods.contains(KeyModifiers::SHIFT) => {
                        let byte_pos = char_to_byte(input.as_str(), cursor);
                        input.insert(byte_pos, '\n');
                        cursor += 1;
                    }
                    KeyCode::Enter
                        if input_enabled
                            && (_mods.contains(KeyModifiers::CONTROL)
                                || _mods.contains(KeyModifiers::SUPER)) =>
                    {
                        match host.set_task_input_owner(&task_id, false) {
                            Ok(owner) => {
                                input_owner = Some(owner.to_string());
                                status = None;
                            }
                            Err(reason) => status = Some(reason),
                        }
                    }
                    KeyCode::F(2) if input_enabled => {
                        match host.set_task_input_owner(&task_id, false) {
                            Ok(owner) => {
                                input_owner = Some(owner.to_string());
                                status = None;
                            }
                            Err(reason) => status = Some(reason),
                        }
                    }
                    KeyCode::Enter if input_enabled => {
                        let mut data = Zeroizing::new(input.as_str().to_string());
                        data.push('\n');
                        match host.write_task_stdin(&task_id, Some(owner_epoch), data.as_str()) {
                            WriteStdinAck::Ok { .. } => {
                                input.clear();
                                cursor = 0;
                                self.attach_drafts.remove(&task_id);
                                status = None;
                                let (nl, nm, nr, no, ne, nrev, nt) =
                                    Self::read_attach_output(&task_id, &log_path);
                                lines = nl;
                                missing = nm;
                                running = nr;
                                if no.is_some() {
                                    input_owner = no;
                                }
                                owner_epoch = ne;
                                last_log_rev = nrev;
                                output_tail_for_mask = nt;
                            }
                            WriteStdinAck::OwnerChanged {
                                current_epoch,
                                current_owner,
                            } => {
                                owner_epoch = current_epoch;
                                input_owner = Some(current_owner);
                                status = None;
                            }
                            WriteStdinAck::LockedByAgent { current_epoch } => {
                                owner_epoch = current_epoch;
                                input_owner = Some("agent".to_string());
                                status = None;
                            }
                            WriteStdinAck::TaskExited => {
                                running = false;
                                status = None;
                            }
                            WriteStdinAck::Failed { reason } => status = Some(reason),
                        }
                    }
                    KeyCode::Backspace if input_enabled => {
                        if cursor > 0 {
                            let start = char_to_byte(input.as_str(), cursor - 1);
                            let end = char_to_byte(input.as_str(), cursor);
                            input.replace_range(start..end, "");
                            cursor -= 1;
                        }
                    }
                    KeyCode::Char(c) if _mods.contains(KeyModifiers::CONTROL) => {
                        if c.eq_ignore_ascii_case(&'c') && input_enabled {
                            match host.write_task_stdin(&task_id, Some(owner_epoch), "\u{3}") {
                                WriteStdinAck::Ok {
                                    owner_epoch: new_epoch,
                                } => {
                                    owner_epoch = new_epoch;
                                    status = Some("^C sent".to_string());
                                }
                                WriteStdinAck::OwnerChanged {
                                    current_epoch,
                                    current_owner,
                                } => {
                                    owner_epoch = current_epoch;
                                    input_owner = Some(current_owner);
                                    status = None;
                                }
                                WriteStdinAck::LockedByAgent { current_epoch } => {
                                    owner_epoch = current_epoch;
                                    input_owner = Some("agent".to_string());
                                    status = None;
                                }
                                WriteStdinAck::TaskExited => {
                                    running = false;
                                    status = None;
                                }
                                WriteStdinAck::Failed { reason } => status = Some(reason),
                            }
                        } else if c.eq_ignore_ascii_case(&'h') && input_enabled {
                            let auto_masked =
                                jeikcode_capabilities::tools::bash_pty::looks_sensitive_input(
                                    input.as_str(),
                                    &output_tail_for_mask,
                                );
                            let cur = mask_override.unwrap_or(auto_masked);
                            mask_override = Some(!cur);
                        }
                    }
                    KeyCode::Char(c)
                        if input_enabled
                            && crate::input::key_action::typable_char(code, _mods) == Some(c) =>
                    {
                        let byte_pos = char_to_byte(input.as_str(), cursor);
                        input.insert(byte_pos, c);
                        cursor += 1;
                    }
                    _ => {}
                }
                if let Some(target) = switch_target {
                    if input.is_empty() {
                        self.attach_drafts.remove(&task_id);
                    } else {
                        self.attach_drafts.insert(task_id.clone(), input);
                    }
                    self.enter_attach_for(&target);
                } else if back {
                    if release_to_agent {
                        if input.trim().is_empty() {
                            let _ = host.set_task_input_owner(&task_id, false);
                            self.attach_drafts.remove(&task_id);
                        } else {
                            self.attach_drafts.insert(task_id.clone(), input);
                        }
                    } else if input.is_empty() {
                        self.attach_drafts.remove(&task_id);
                    } else {
                        self.attach_drafts.insert(task_id.clone(), input);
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
                        cursor,
                        status,
                        release_to_agent,
                        input_owner,
                        owner_epoch,
                        running,
                        last_log_rev,
                        output_tail_for_mask,
                        mask_override,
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
            view: self.view.clone(),
            selected: self.selected,
            pending_kill: self.pending_kill.clone(),
            status: self.status.clone(),
            last_list_sig: self.last_list_sig.clone(),
            attach_drafts: self.attach_drafts.clone(),
        };
        copy.redraw(state, renderer);
    }

    fn active_log_task_id(&self) -> Option<&str> {
        match &self.view {
            View::Attach { task_id, .. } | View::Log { task_id, .. } => Some(task_id.as_str()),
            View::List => None,
        }
    }

    fn tick(&mut self, state: &UiState, _ctx: &LoopCtx) -> bool {
        match &mut self.view {
            View::List => {
                let sig: Vec<(String, Option<String>, u64)> = state
                    .task_board
                    .iter()
                    .map(|task| {
                        (
                            task.task_id.clone(),
                            task.input_owner.clone(),
                            task.owner_epoch,
                        )
                    })
                    .collect();
                if sig == self.last_list_sig {
                    return false;
                }
                self.last_list_sig = sig;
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
            View::Attach {
                task_id,
                log_path,
                lines,
                scroll,
                missing,
                follow,
                status,
                input_owner,
                owner_epoch,
                running,
                last_log_rev,
                output_tail_for_mask,
                ..
            } => {
                // 先比对 live 签名；输出、归属、epoch 与运行状态均未变时直接跳过读取与拆分。
                if let Some((sig_rev, sig_epoch, sig_running, sig_owner)) =
                    jeikcode_capabilities::tools::bash_runtime::live_task_signature(task_id)
                {
                    if sig_rev == *last_log_rev
                        && sig_epoch == *owner_epoch
                        && sig_running == *running
                        && sig_owner == *input_owner
                    {
                        return false;
                    }
                }
                let (new_lines, new_missing, new_running, new_owner, new_epoch, new_rev, new_tail) =
                    Self::read_attach_output(task_id, log_path);
                let mut changed = false;
                if new_rev != *last_log_rev {
                    *last_log_rev = new_rev;
                }
                if new_running != *running {
                    *running = new_running;
                    changed = true;
                    if !new_running {
                        // 退出状态已由左侧徽标展示，不再追加重复的黄色说明文字。
                        *status = None;
                    }
                }
                if new_owner != *input_owner || new_epoch != *owner_epoch {
                    *input_owner = new_owner;
                    *owner_epoch = new_epoch;
                    changed = true;
                    // 控制权切换已由左侧 [用户]/[Agent] 徽标体现，同时清空旧状态提示。
                    *status = None;
                }
                if new_tail != *output_tail_for_mask {
                    *output_tail_for_mask = new_tail;
                    changed = true;
                }
                if *follow && (new_lines != *lines || new_missing != *missing) {
                    *lines = new_lines;
                    *missing = new_missing;
                    let content_cap = (Self::window_size().1 as usize).saturating_sub(6).max(1);
                    let page = content_cap.saturating_sub(1).max(1);
                    *scroll = lines.len().saturating_sub(page);
                    changed = true;
                }
                changed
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
        self.apply_paste_text(text);
        Ok(ModalAction::Continue)
    }

    fn captures_all_keys(&self) -> bool {
        true
    }

    fn allows_ctrl_c(&self) -> bool {
        matches!(self.view, View::Attach { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Renderer;
    use std::sync::{Arc, Mutex};

    #[derive(Default, Clone)]
    struct CaptureRenderer(Arc<Mutex<Vec<UiLine>>>);

    impl Renderer for CaptureRenderer {
        fn render(&mut self, line: UiLine) {
            self.0.lock().unwrap().push(line);
        }
        fn flush(&mut self) {}
        fn shutdown(&mut self) {}
        fn reset(&mut self) {}
        fn clear_screen(&mut self) {}
        fn suspend_for_external(&mut self) {}
        fn resume_from_external(&mut self) {}
        fn flush_deferred(&mut self) {}
    }

    #[test]
    fn ctrl_g_closes_modal_from_list_and_attach() {
        let mut renderer = CaptureRenderer::default();

        let mut list = TasksModal::open();
        let action =
            list.try_close_on_ctrl_g(KeyCode::Char('g'), KeyModifiers::CONTROL, &mut renderer);
        assert!(matches!(action, Some(ModalAction::Close)));
        let raw_action =
            list.try_close_on_ctrl_g(KeyCode::Char('\x07'), KeyModifiers::NONE, &mut renderer);
        assert!(
            matches!(raw_action, Some(ModalAction::Close)),
            "raw ASCII BEL encoding for Ctrl+G must also close TasksModal"
        );

        let mut attach = TasksModal::open();
        attach.view = View::Attach {
            task_id: "job_test_ctrlg".into(),
            command: "python calc.py".into(),
            log_path: String::new(),
            lines: Vec::new(),
            scroll: 0,
            missing: false,
            follow: true,
            input: Zeroizing::new("draft".into()),
            cursor: 5,
            status: None,
            release_to_agent: false,
            input_owner: Some("user".into()),
            owner_epoch: 1,
            running: true,
            last_log_rev: 0,
            output_tail_for_mask: String::new(),
            mask_override: None,
        };
        let action =
            attach.try_close_on_ctrl_g(KeyCode::Char('g'), KeyModifiers::CONTROL, &mut renderer);
        assert!(matches!(action, Some(ModalAction::Close)));
        assert_eq!(
            attach
                .attach_drafts
                .get("job_test_ctrlg")
                .map(|s| s.as_str()),
            Some("draft")
        );
    }

    #[test]
    fn attach_locks_input_and_paste_when_agent_owns_pty_and_hides_redundant_status() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(crate::i18n::Locale::ZhCn);
        let state = UiState::new();
        let mut renderer = CaptureRenderer::default();

        let mut modal = TasksModal::open();
        modal.view = View::Attach {
            task_id: "job_agent".into(),
            command: "python game.py".into(),
            log_path: String::new(),
            lines: vec!["ready".into()],
            scroll: 0,
            missing: false,
            follow: true,
            input: Zeroizing::new(String::new()),
            cursor: 0,
            status: None,
            release_to_agent: true,
            input_owner: Some("agent".into()),
            owner_epoch: 2,
            running: true,
            last_log_rev: 0,
            output_tail_for_mask: String::new(),
            mask_override: None,
        };
        modal.apply_paste_text("pasted");
        modal.redraw(&state, &mut renderer);

        let View::Attach { input, status, .. } = &modal.view else {
            panic!("expected View::Attach");
        };
        assert!(input.is_empty(), "agent-owned PTY must reject paste");
        assert!(
            status.is_none(),
            "agent-owned PTY must not append duplicate Agent-controlled status text"
        );
        let emitted = renderer.0.lock().unwrap();
        let panel = emitted
            .iter()
            .rev()
            .find_map(|line| match line {
                UiLine::PtyPanel {
                    composer, status, ..
                } => Some((composer, status)),
                _ => None,
            })
            .expect("expected PtyPanel render");
        assert!(panel.0.locked);
        assert!(panel.0.cursor_char.is_none());
        let status_text: String = panel.1.spans.iter().map(|s| s.text.as_str()).collect();
        assert!(status_text.contains("[Agent]"));
        assert!(!status_text.contains("Agent 正在接管"));
        assert!(!status_text.contains("输入 ("));
        drop(emitted);
        if let View::Attach { status, .. } = &mut modal.view {
            *status = Some("write failed".into());
        }
        modal.redraw(&state, &mut renderer);
        let emitted = renderer.0.lock().unwrap();
        let panel = emitted
            .iter()
            .rev()
            .find_map(|line| match line {
                UiLine::PtyPanel { status, .. } => Some(status),
                _ => None,
            })
            .expect("expected PtyPanel render");
        let status_text: String = panel.spans.iter().map(|s| s.text.as_str()).collect();
        assert!(
            !status_text.contains("write failed"),
            "View::Attach status bar must not render trailing yellow status text: {status_text:?}"
        );
    }

    #[test]
    fn enter_attach_for_agent_owned_pty_does_not_seed_agent_controlled_status() {
        let mut modal = TasksModal::open();
        let task = jeikcode_capabilities::tools::bash_runtime::ActiveBackgroundTask {
            task_id: "job_owned_by_agent".into(),
            command: "python calc.py".into(),
            log_path: String::new(),
            uptime_secs: 3,
            started_at_ms: 1,
            hard_limit_secs: 0,
            pid: 0,
            pty: true,
            kind: jeikcode_kernel::tool::TaskKind::DetachedService,
            input_owner: Some("agent".into()),
            owner_epoch: 1,
        };
        modal.enter_attach_for(&task);
        let View::Attach {
            status,
            input_owner,
            ..
        } = &modal.view
        else {
            panic!("expected View::Attach");
        };
        assert_eq!(input_owner.as_deref(), Some("agent"));
        assert!(
            !status
                .as_deref()
                .is_some_and(|s| s.contains("Agent") && s.contains("接管")),
            "enter_attach_for must not duplicate ownership text in status: {status:?}"
        );
    }
}
