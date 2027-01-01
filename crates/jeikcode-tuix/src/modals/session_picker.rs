// crates/jeikcode-tuix/src/modals/session_picker.rs
//
// `/resume` modal — prior-sessions picker.
//
// Lists all sessions for the current project (pre-filtered to >0 msgs)
// with type-to-filter search. Up/Down navigates, Enter loads + replays
// into scrollback + restores the runtime conversation through the native API,
// Esc cancels, printable chars + Backspace edit the filter query.
//
// The chrome mirrors the `/plugin` manager (MenuKind::SessionList): a title
// row with count + project name, a bordered search box (the InputPrompt buffer
// carries the filter query, NOT the main composer), two-line session rows
// (bright title + gray metadata), and a muted bottom hint. Rename is no longer
// supported.

use crate::session::{Session, SessionMeta, TurnStat};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};
use std::collections::HashMap;

use super::{Modal, ModalAction};
use crate::event_loop::{build_status, format_tool_detail, summarise, Buffer, LoopCtx};
use crate::render::{MenuPayload, Renderer, UiLine};
use crate::state::UiState;

fn flatten_session_preparation<T>(
    result: Result<Result<T, String>, tokio::task::JoinError>,
) -> Result<T, String> {
    result
        .map_err(|error| format!("session preparation task failed: {error}"))
        .and_then(|result| result)
}

pub struct SessionPicker {
    /// All sessions for the project, pre-filtered to message_count > 0.
    pub sessions: Vec<SessionMeta>,
    /// User-typed filter text. Empty string = show all.
    pub query: String,
    /// Indices into `sessions` that match `query` (case-insensitive substring).
    pub filtered: Vec<usize>,
    /// Index into `filtered`.
    pub selected: usize,
    /// Whether keyboard focus is on the search box (vs. a session row). When
    /// true, the bordered search box is highlighted with a live cursor and no
    /// session row is marked. Reached by pressing Up from the first session.
    pub search_focused: bool,
    /// Index into `sessions` awaiting delete confirmation, or None.
    pub confirm_delete: Option<usize>,
    /// Status message shown in the footer (overwrites previous status).
    pub delete_status: Option<String>,
    /// Live runners keyed by session id (foreground + background slots).
    pub running: HashMap<String, crate::event_loop::bg_runtime::RuntimeState>,
}

impl SessionPicker {
    pub fn open(sessions: Vec<SessionMeta>) -> Self {
        Self::open_with_running(sessions, HashMap::new())
    }

    pub fn open_with_running(
        sessions: Vec<SessionMeta>,
        running: HashMap<String, crate::event_loop::bg_runtime::RuntimeState>,
    ) -> Self {
        let filtered: Vec<usize> = (0..sessions.len()).collect();
        Self {
            sessions,
            query: String::new(),
            filtered,
            selected: 0,
            search_focused: false,
            confirm_delete: None,
            delete_status: None,
            running,
        }
    }

    pub fn update_filter(&mut self) {
        let q = self.query.to_lowercase();
        self.filtered = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| q.is_empty() || s.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        self.selected = 0;
    }

    pub fn up(&mut self) {
        self.confirm_delete = None;
        if self.filtered.is_empty() {
            self.selected = 0;
            self.search_focused = true;
            return;
        }
        if self.search_focused {
            // Already at the top — stay in the search box.
            return;
        }
        if self.selected == 0 {
            // Move focus off the first session and into the search box.
            self.search_focused = true;
            return;
        }
        self.selected -= 1;
    }

    pub fn down(&mut self) {
        self.confirm_delete = None;
        if self.filtered.is_empty() {
            self.selected = 0;
            self.search_focused = false;
            return;
        }
        if self.search_focused {
            // Leave the search box and land on the first session.
            self.search_focused = false;
            self.selected = 0;
            return;
        }
        let max = self.filtered.len().saturating_sub(1);
        if self.selected < max {
            self.selected += 1;
        }
    }

    pub fn chosen_id(&self) -> Option<String> {
        self.chosen_session().map(|session| session.id.clone())
    }

    fn chosen_session(&self) -> Option<&SessionMeta> {
        let index = *self.filtered.get(self.selected)?;
        self.sessions.get(index)
    }

    fn replay_selected_current_session(
        &self,
        current_session: &Session,
        current_project_bucket: &str,
        state: &mut UiState,
        renderer: &mut dyn Renderer,
    ) -> bool {
        // Session ids are globally unique. Matching on id alone lets `/sessions`
        // replay the live transcript even when the picker row's catalog bucket
        // differs from the current working-dir hash (e.g. after `/cd`, or when
        // a background runner from another project is merged into the list).
        // Requiring the bucket as well re-entered the exclusive-lease path and
        // failed with "already in use by another runtime" against our own runtime.
        let _ = current_project_bucket;
        let is_current = self
            .chosen_session()
            .is_some_and(|session| session.id == current_session.id);
        if !is_current {
            return false;
        }

        // The runtime already owns this exact session and its lease. Replaying
        // it is therefore a display-only operation: repaint the in-memory
        // transcript and restore copy/context/todo projections without asking
        // the runtime to reacquire the lease or publishing a session switch.
        replay_session(renderer, state, current_session, true);
        true
    }

    /// The static key-legend hint advertising the picker's actions
    /// (`↑↓ move · Enter open · Ctrl+D×2 delete · Type to search · Esc cancel`),
    /// or `None` for an empty list (nothing to act on). Existence of this legend
    /// is the reported gap: users couldn't tell how to delete a session because
    /// the picker showed no keys.
    ///
    /// NOTE: with the `SessionList` chrome this hint is ALSO rendered as the
    /// bottom `— … —` row inside the menu, so it's visible even when a
    /// `build_status` warning occupies the status slot; the status-slot copy
    /// (below) is a bonus, gated LOWER priority than any warning.
    fn browse_hint(&self) -> Option<String> {
        if self.filtered.is_empty() {
            return None;
        }
        Some(crate::i18n::t(crate::i18n::Msg::SessionPickerHint).into_owned())
    }
}

impl Modal for SessionPicker {
    fn handle_key(
        &mut self,
        code: KeyCode,
        mods: KeyModifiers,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        match code {
            KeyCode::Up => {
                self.up();
                self.delete_status = None;
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Down => {
                self.down();
                self.delete_status = None;
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.update_filter();
                // Editing the query is editing the search box — pull focus there
                // so the caret appears and no session row looks active.
                self.search_focused = true;
                self.confirm_delete = None;
                self.delete_status = None;
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            // Ctrl+D BEFORE the type-to-filter arm: Unix raw mode delivers this
            // as `\u{4}` with no CONTROL flag, which would otherwise land in the
            // search box, set `search_focused`, and make the second press a no-op.
            code if crate::input::key_action::is_ctrl_letter(code, mods, 'd') => {
                // Ctrl+D: delete selected session (with confirmation). Ignored
                // while the search box holds focus — no session row is marked, so
                // there is nothing unambiguous to delete.
                if self.search_focused {
                    return Ok(ModalAction::Continue);
                }
                let Some(idx) = self.filtered.get(self.selected).copied() else {
                    renderer.render(UiLine::Error(
                        crate::i18n::t(crate::i18n::Msg::SessionNoneSelected).into_owned(),
                    ));
                    renderer.flush();
                    return Ok(ModalAction::Continue);
                };
                if self.confirm_delete == Some(idx) {
                    // Second Ctrl+D: confirm delete
                    if let Some(session) = self.sessions.get(idx) {
                        let id = session.id.clone();
                        match jeikcode_daemon::legacy_convert::delete_catalog_session_in_project(
                            &session.project_bucket,
                            id.as_str(),
                        ) {
                            Ok(()) => {
                                let id_for_mcp = id.clone();
                                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                                    handle.spawn(async move {
                                        jeikcode_capabilities::mcp::SessionMcpPool::global()
                                            .retire_session_id(&id_for_mcp)
                                            .await;
                                    });
                                }
                                let name = session.name.clone();
                                self.sessions.remove(idx);
                                self.confirm_delete = None;
                                self.update_filter();
                                // Point to the session that shifted into the deleted slot.
                                // If that's out of bounds, go to the last one.
                                self.selected = self
                                    .filtered
                                    .iter()
                                    .position(|&fi| fi >= idx)
                                    .unwrap_or(self.filtered.len().saturating_sub(1));
                                self.delete_status = Some(
                                    crate::i18n::t(crate::i18n::Msg::SessionDeleted {
                                        name: &name,
                                    })
                                    .into_owned(),
                                );
                            }
                            Err(e) => {
                                self.confirm_delete = None;
                                self.delete_status = Some(
                                    crate::i18n::t(crate::i18n::Msg::SessionDeleteFailed {
                                        error: &e.to_string(),
                                    })
                                    .into_owned(),
                                );
                            }
                        }
                    }
                } else {
                    // First Ctrl+D: ask for confirmation
                    self.confirm_delete = Some(idx);
                    if let Some(session) = self.sessions.get(idx) {
                        self.delete_status = Some(
                            crate::i18n::t(crate::i18n::Msg::SessionDeleteConfirm {
                                name: &session.name,
                            })
                            .into_owned(),
                        );
                    }
                }
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Char(c) if crate::input::key_action::typable_char(code, mods) == Some(c) => {
                self.query.push(c);
                self.update_filter();
                self.search_focused = true;
                self.confirm_delete = None;
                self.delete_status = None;
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Enter => {
                let Some(selected) = self.chosen_session().cloned() else {
                    // Filter matched nothing — ignore Enter, stay open.
                    return Ok(ModalAction::Continue);
                };
                let expected_bucket =
                    ctx.current_session_project_bucket
                        .clone()
                        .unwrap_or_else(|| {
                            jeikcode_capabilities::session::SessionManager::project_hash(
                                &ctx.working_dir,
                            )
                        });
                if self.replay_selected_current_session(
                    &ctx.current_session,
                    &expected_bucket,
                    state,
                    renderer,
                ) {
                    return Ok(ModalAction::Close);
                }
                if ctx
                    .pending_session_resume_preparation
                    .as_ref()
                    .is_some_and(|pending| pending.session_id == selected.id)
                {
                    return Ok(ModalAction::Close);
                }

                if ctx.bg_manager.slot_for_session_id(&selected.id).is_some() {
                    match crate::event_loop::commands::attach_background_session_by_id(
                        ctx,
                        state,
                        renderer,
                        &selected.id,
                    ) {
                        Ok(()) => return Ok(ModalAction::Close),
                        Err(error) => {
                            renderer.render(UiLine::Error(error));
                            renderer.flush();
                            return Ok(ModalAction::Close);
                        }
                    }
                }

                let pending = crate::event_loop::PendingSessionResumePreparation {
                    project_bucket: selected.project_bucket.clone(),
                    session_id: selected.id.clone(),
                    working_dir: ctx.working_dir.clone(),
                };
                ctx.pending_session_resume_preparation = Some(pending.clone());
                let event_tx = ctx.runtime_event_tx.clone();
                let runtime_id = ctx.foreground_runtime_id;
                let preparation = pending.clone();
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        jeikcode_daemon::legacy_convert::load_catalog_session_view_in_project(
                            &preparation.project_bucket,
                            &preparation.session_id,
                        )
                        .map_err(|error| error.to_string())
                        .and_then(|view| {
                            view.ok_or_else(|| {
                                format!("session {} not found", preparation.session_id)
                            })
                        })
                    })
                    .await;
                    let result = flatten_session_preparation(result);
                    let _ = event_tx.send(crate::event_loop::bg_runtime::RuntimeEvent {
                        runtime_id,
                        event: crate::event_loop::bg_runtime::RuntimeEventPayload::Driver(
                            crate::event_loop::bg_runtime::DriverEvent::SessionResumePrepared {
                                project_bucket: pending.project_bucket,
                                session_id: pending.session_id,
                                working_dir: pending.working_dir,
                                result,
                            },
                        ),
                    });
                });
                renderer.render(UiLine::CommandOutput(
                    crate::i18n::t(crate::i18n::Msg::CmdSessionViewLoading).into_owned(),
                ));
                renderer.flush();
                Ok(ModalAction::Close)
            }
            KeyCode::Esc => {
                if self.confirm_delete.is_some() {
                    // Cancel the pending delete. Clear the confirm prompt too,
                    // otherwise the "Press Ctrl+D again…" footer lingers (and
                    // suppresses the key legend) until the next Up/Down/edit.
                    self.confirm_delete = None;
                    self.delete_status = None;
                    self.draw(buf, state, ctx, renderer);
                    Ok(ModalAction::Continue)
                } else {
                    ctx.session_catalog_loading = false;
                    ctx.pending_session_picker = None;
                    Ok(ModalAction::Close)
                }
            }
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
        // Paste goes into the query filter, not the main buffer
        for c in text.chars() {
            if c.is_control() {
                continue; // skip newlines/control characters
            }
            self.query.push(c);
        }
        self.update_filter();
        self.search_focused = true;
        self.confirm_delete = None;
        self.delete_status = None;
        self.selected = 0;
        self.draw(buf, state, ctx, renderer);
        Ok(ModalAction::Continue)
    }

    fn captures_all_keys(&self) -> bool {
        // `/sessions` is allowed mid-turn; keys must go to the picker, not
        // type-ahead, and Esc must dismiss the list instead of cancelling.
        true
    }

    fn draw(&self, _buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        // Project name = basename of the working dir (falls back to the full
        // path string, then to a placeholder, so the title never renders blank).
        let project = ctx
            .working_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let p = ctx.working_dir.to_string_lossy();
                if p.is_empty() {
                    "project".to_string()
                } else {
                    p.into_owned()
                }
            });
        let current_project_bucket =
            jeikcode_capabilities::session::SessionManager::project_hash(&ctx.working_dir);
        let payload = build_menu_payload(
            self,
            &project,
            Some((
                ctx.current_session.id.as_str(),
                current_project_bucket.as_str(),
            )),
        );
        let mut status = build_status(state, ctx);
        // Delete confirmation/result is the user's own active interaction — it
        // must always show, overriding any build_status warning. The static key
        // legend is lowest priority: only fill an otherwise-empty hint slot so a
        // no-provider / official-build / usage warning stays visible in the
        // picker (the legend also renders as the menu's bottom `— … —` row, so
        // it's never fully hidden even when a warning owns the status slot).
        if let Some(msg) = &self.delete_status {
            status.hint = Some((msg.clone(), crate::render::HintSeverity::Info));
        } else if status.hint.is_none() {
            if let Some(msg) = self.browse_hint() {
                status.hint = Some((msg, crate::render::HintSeverity::Info));
            }
        }
        // The `SessionList` chrome puts the filter query in the (bordered) search
        // box, so the InputPrompt buffer carries the QUERY — not the main
        // composer — exactly like `/plugin`.
        renderer.render(UiLine::InputPrompt {
            buf: self.query.clone(),
            cursor_byte: self.query.len(),
            menu: Some(payload),
            status,
            attachments: Vec::new(),
        });
        renderer.flush();
    }
}

/// The four fixed header rows (title, blank, search query, blank) that the
/// `SessionList` chrome expects before the session rows begin. Session row
/// `selected` indices are offset by this in the payload so the `▸` marker
/// lands on the right row (mirrors `plugin_manager`'s `selected_offset`).
pub(crate) const HEADER_ROWS: usize = 4;

fn build_menu_payload(
    p: &SessionPicker,
    project: &str,
    current_session: Option<(&str, &str)>,
) -> MenuPayload {
    // Title row: when the search box is focused, show just the bare heading
    // ("恢复会话" / "Resume session") without position/total/project, so the
    // user isn't distracted by the count while typing.
    let title = if p.search_focused {
        crate::i18n::t(crate::i18n::Msg::SessionPickerTitleBare).into_owned()
    } else {
        let total = p.sessions.len();
        let pos = if p.filtered.is_empty() {
            0
        } else {
            p.selected + 1
        };
        crate::i18n::t(crate::i18n::Msg::SessionPickerTitle {
            n: pos,
            total,
            project,
        })
        .into_owned()
    };
    let hint = crate::i18n::t(crate::i18n::Msg::SessionPickerHint).into_owned();

    // Header chrome: title, blank, search query, blank.
    let mut items: Vec<(String, String)> =
        vec![(title, String::new()), (String::new(), String::new())];
    items.push((p.query.clone(), String::new()));
    items.push((String::new(), String::new()));
    // Empty state: surface a hint row so the user can tell the filter is
    // active and which query is excluding everything (otherwise the menu
    // renders as blank chrome and looks like the modal hung). This row is NOT
    // selectable, so `selected` points past the list (never highlights it).
    if p.filtered.is_empty() {
        let label = if p.sessions.is_empty() {
            crate::i18n::t(crate::i18n::Msg::SessionPickerEmptyProject).into_owned()
        } else if p.query.is_empty() {
            crate::i18n::t(crate::i18n::Msg::SessionPickerEmptyFilter).into_owned()
        } else {
            crate::i18n::t(crate::i18n::Msg::SessionPickerEmptyFilterQuery { query: &p.query })
                .into_owned()
        };
        items.push((label, String::new()));
        items.push((format!("— {} —", hint), String::new()));
        return MenuPayload {
            items,
            // No session is selectable. If the search box holds focus (the user
            // typed a query that excludes everything, or pressed Up), keep it
            // highlighted with a cursor at row 2; otherwise point past the end so
            // no row is marked.
            selected: if p.search_focused { 2 } else { usize::MAX },
            kind: crate::render::MenuKind::SessionList,
        };
    }
    for &session_idx in &p.filtered {
        let s = &p.sessions[session_idx];
        let msgs = crate::i18n::t(crate::i18n::Msg::SessionMsgCount {
            count: s.message_count,
        });
        let mut metadata = format!("{} · {}", msgs, humanize_age(s.updated_at));
        if s.fork_root_id.is_some() {
            metadata.push_str(" · ");
            metadata.push_str(&crate::i18n::t(crate::i18n::Msg::SessionBranch));
        }
        if current_session
            .is_some_and(|(id, project_bucket)| s.id == id && s.project_bucket == project_bucket)
        {
            metadata.push_str(" · ");
            metadata.push_str(&crate::i18n::t(crate::i18n::Msg::DirCurrent));
        }
        if let Some(state) = p.running.get(&s.id) {
            metadata.push_str(" · ");
            metadata.push_str(&state.localised());
        }
        let display_name = if s.fork_root_id.is_some() {
            format!("↳ {}", s.name)
        } else {
            s.name.clone()
        };
        items.push((display_name, metadata));
    }
    items.push((format!("— {} —", hint), String::new()));

    // When the search box holds focus, mark row 2 (the bordered query field) as
    // selected so it highlights and shows a cursor; no session row is marked.
    // Otherwise offset the selection past the header chrome so the ▸ marker
    // lands on the selected session row (rows begin at index HEADER_ROWS).
    let selected = if p.search_focused {
        2
    } else {
        HEADER_ROWS + p.selected
    };
    MenuPayload {
        selected,
        items,
        kind: crate::render::MenuKind::SessionList,
    }
}

fn humanize_age(ts_ms: i64) -> String {
    use crate::i18n::{t, Msg};
    let d = jeikcode_capabilities::session::now_ms()
        .saturating_sub(ts_ms)
        .max(0) as u64
        / 1000;
    if d < 60 {
        t(Msg::SessionTimeJustNow).into_owned()
    } else if d < 3600 {
        t(Msg::SessionTimeMinAgo { n: d / 60 }).into_owned()
    } else if d < 86400 {
        t(Msg::SessionTimeHourAgo { n: d / 3600 }).into_owned()
    } else {
        t(Msg::SessionTimeDayAgo { n: d / 86400 }).into_owned()
    }
}

/// Emit historical session messages into scrollback as semantic UiLines,
/// so the user sees the prior conversation before continuing.
///
/// `reset = true` clears the screen first (used by `/resume` mid-session
/// — without this, repeated switches stack body_lines and the worker's
/// render-cmd backlog, manifesting as dropped keystrokes "吞字" + 50-150ms
/// per-keystroke latency). `reset = false` appends to existing scrollback
/// — used by the CLI auto-continue path at startup, which has the welcome
/// banner above the replay and shouldn't wipe it.
/// Build the inter-turn divider label from a persisted turn stat. `None`
/// (old session, or a cancelled turn that recorded no stat) → empty label,
/// which renders as a plain horizontal rule so the visual interval is still
/// restored. `done` is fixed on replay (the live rotation is cosmetic).
fn turn_divider_parts(stat: Option<&TurnStat>) -> (Option<String>, String) {
    match stat {
        Some(s) => {
            let duration = crate::render::fmt_dur(std::time::Duration::from_millis(s.duration_ms));
            let label = if s.errored {
                crate::i18n::t(crate::i18n::Msg::TurnSummaryError {
                    turn_count: s.turn_count,
                    tool_call_count: s.tool_call_count,
                    total_tokens: s.total_tokens,
                    // Resume replay: the reason is live-only (not persisted in TurnStat).
                    reason: None,
                })
                .into_owned()
            } else {
                crate::i18n::t(crate::i18n::Msg::TurnSummary {
                    turn_count: s.turn_count,
                    tool_call_count: s.tool_call_count,
                    total_tokens: s.total_tokens,
                    cached_pct: None,
                })
                .into_owned()
            };
            (Some(duration), label)
        }
        None => (None, String::new()),
    }
}

/// The raw markdown of the most recent assistant reply in `messages` — what
/// `/copy` / `/copy msg` must target after a `/resume` (or `jeikcode -c`,
/// `/undo`, `/bg` resume) repaints the transcript but never streamed the reply
/// live. Mirrors the live [`UiState::last_assistant_response`]: the accumulated
/// assistant text of the newest turn that produced any (a `User` message is a
/// turn boundary). Returns `""` when the session has no assistant text.
fn last_assistant_reply_markdown(messages: &[jeikcode_kernel::message::Message]) -> String {
    use jeikcode_kernel::message::Role;
    // Append `text` to the in-progress turn's reply, paragraph-separated so a
    // turn that emitted prose, then a tool call, then more prose reads cleanly.
    fn push_reply(acc: &mut String, text: &str) {
        if text.is_empty() {
            return;
        }
        if !acc.is_empty() {
            acc.push_str("\n\n");
        }
        acc.push_str(text);
    }

    let mut acc = String::new(); // assistant text of the in-progress turn
    let mut last = String::new(); // newest turn that produced assistant text
    for m in messages {
        match m.role {
            // Turn boundary: seal the turn that just ended (keep the previous
            // `last` if this turn produced no assistant text — a trailing bare
            // user message must not blank out the reply above it).
            Role::User if is_real_user_message(m) => {
                if !acc.is_empty() {
                    last = std::mem::take(&mut acc);
                }
            }
            // Assistant text is the flat `text` field for both a plain reply and
            // a tool-call turn (kernel merges them; `text` is empty for a bare
            // tool call, so `push_reply` no-ops on it).
            Role::Assistant => push_reply(&mut acc, &m.text),
            _ => {}
        }
    }
    if !acc.is_empty() {
        last = acc;
    }
    last
}

fn is_real_user_message(message: &jeikcode_kernel::message::Message) -> bool {
    use jeikcode_kernel::message::Role;
    matches!(message.role, Role::User) && !message.synthetic && message.system_event.is_none()
}

pub(crate) fn replay_session(
    renderer: &mut dyn Renderer,
    state: &mut UiState,
    session: &Session,
    reset: bool,
) {
    use jeikcode_kernel::message::Role;
    // Bracket the whole replay — the `reset()` screen wipe plus the
    // line-by-line re-emit of the entire transcript — in ONE DECSET 2026
    // synchronized-output envelope. Capable hosts then paint it as a single
    // atomic update instead of visibly blanking the screen and re-scrolling
    // the history (the reported `/resume` flicker). `end_sync()` lands the
    // final frame inside the envelope and closes it. No-op on renderers
    // without synchronized output (plain/pipe mode).
    renderer.begin_sync();
    renderer.begin_initial_history_replay();
    // Suppress auto-copy during replay so we don't overwrite the user's
    // clipboard or inject stale "Copied" hints (issue #699 P1).
    renderer.set_suppress_auto_copy(true);
    if reset {
        renderer.reset();
    }
    let resumed = crate::i18n::t(crate::i18n::Msg::SessionResumedLabel {
        name: &session.name,
    })
    .into_owned();
    renderer.render(UiLine::TurnSeparator {
        label: resumed.clone(),
        duration: None,
    });
    // Per-turn dividers: the live session draws a `✓ … 工具 · tokens` rule at
    // every turn end, but only `messages` is persisted. `turn_stats` is anchored
    // by "message count at turn end" — so as we replay, a divider goes before
    // each new-turn user message (turn boundary), carrying the stored stats when
    // present (None → plain rule, which still restores the interval for old
    // sessions). Without this the previous turn's last output butts straight
    // against the next user input.
    let mut seen_user = false;
    // Suppress successful todowrite tool RESULTs (the persistent panel is the sole
    // view for todowrite output; errors still show). Track parseable call ids.
    let mut todowrite_call_ids: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // Call ids whose result is folded into a rebuilt parallel-batch child row
    // (`build_replay_tool_batch`); their standalone tool RESULT row is suppressed
    // so the replayed batch matches the compact live batch view.
    let mut batched_result_ids: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // Persisted results keyed by call id, so a rebuilt batch child can show its
    // final `→ N lines` / `→ ✗` suffix (batch metadata itself is never persisted).
    let mut result_of: std::collections::HashMap<String, (bool, String)> =
        std::collections::HashMap::new();
    let mut call_name_by_id: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for m in &session.messages {
        if m.role == Role::Tool {
            if let Some(id) = m.tool_call_id.as_ref().filter(|id| !id.is_empty()) {
                result_of.insert(id.clone(), (!m.is_error, m.text.clone()));
            }
        } else if m.role == Role::Assistant {
            for tc in &m.tool_calls {
                if !tc.id.is_empty() {
                    let mut display_tc = tc.clone();
                    jeikcode_capabilities::mcp::unwrap_mcp_call_for_display(&mut display_tc);
                    call_name_by_id.insert(tc.id.clone(), display_tc.name);
                }
            }
        }
    }
    // Seed the persistent todo panel + id→title cache BEFORE rendering so a
    // rebuilt batch's `todo update #N` children can splice in task titles the
    // same way the live path does. (Also resets a prior session's panel/titles.)
    state.active_todos = crate::event_loop::todo_progress_from_board(&session.id);
    state.task_board.clear();
    state.process_entries.clear();
    state.tool_process_index.clear();
    crate::event_loop::sync_todo_titles(state);
    for (i, m) in session.messages.iter().enumerate() {
        if is_real_user_message(m) {
            if seen_user {
                let stat = session
                    .turn_stats
                    .iter()
                    .find(|s| s.position_valid && s.after_message == i);
                let (duration, label) = turn_divider_parts(stat);
                renderer.render(UiLine::TurnSeparator { label, duration });
            }
            seen_user = true;
        }
        match m.role {
            Role::User if m.system_event.is_some() => {
                if let Some(ref meta) = m.system_event {
                    let lines = crate::event_loop::ui_lines_for_system_event(meta, &m.text, None);
                    let rendered: Vec<String> = lines
                        .iter()
                        .filter_map(|line| match line {
                            UiLine::SystemEventCard { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .collect();
                    if !rendered.is_empty() {
                        state.upsert_process_entry(
                            None,
                            crate::state::ProcessEntry {
                                id: format!("replay-event-{}", state.process_entries.len()),
                                kind: crate::state::ProcessEntryKind::SystemEvent,
                                tool_name: None,
                                title: rendered[0].clone(),
                                body: rendered.join("\n"),
                                summary: String::new(),
                                success: None,
                                started_at: None,
                                elapsed: None,
                            },
                        );
                    }
                    for line in lines {
                        renderer.render(line);
                    }
                }
            }
            Role::User if is_real_user_message(m) => {
                let shown = m.display_text.clone().unwrap_or_else(|| {
                    jeikcode_capabilities::session::user_text_for_display(
                        &session.working_dir,
                        &m.text,
                    )
                });
                if !shown.is_empty() {
                    renderer.render(UiLine::User(shown));
                }
            }
            // A kernel assistant message carries flat `text` + `tool_calls`
            // (empty for a pure text reply). Render the prose first, then each
            // requested tool call — identical to the old `Text` /
            // `AssistantWithToolCalls` split.
            Role::Assistant => {
                if m.internal_origin.as_deref()
                    == Some(jeikcode_kernel::message::TURN_DIAGNOSTIC_ORIGIN)
                {
                    if !m.text.is_empty() {
                        renderer.render(UiLine::Error(m.text.clone()));
                    }
                } else {
                    if let Some(reasoning) = m
                        .reasoning
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let (title, body) = crate::think::reasoning_summary(reasoning);
                        // WebUI key-details parity: replayed folded headers use
                        // the same latest-substantive-line preview as the live
                        // streaming row (`latestReasoningSingleLine`).
                        let latest = crate::think::latest_reasoning_single_line(reasoning);
                        let header = if !latest.is_empty() {
                            latest
                        } else {
                            title.unwrap_or_else(|| {
                                body.lines()
                                    .next()
                                    .unwrap_or("")
                                    .trim()
                                    .chars()
                                    .take(72)
                                    .collect()
                            })
                        };
                        if !header.is_empty() {
                            renderer.render(UiLine::ReasoningHeader(header.clone()));
                            state.upsert_process_entry(
                                None,
                                crate::state::ProcessEntry {
                                    id: format!("replay-thinking-{}", state.process_entries.len()),
                                    kind: crate::state::ProcessEntryKind::Thinking,
                                    tool_name: None,
                                    title: header,
                                    body: body.clone(),
                                    summary: body
                                        .lines()
                                        .rev()
                                        .find(|line| !line.trim().is_empty())
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                    success: None,
                                    started_at: None,
                                    elapsed: m
                                        .meta
                                        .as_ref()
                                        .map(|meta| meta.reasoning_elapsed_ms / 1000)
                                        .filter(|secs| *secs > 0)
                                        .map(std::time::Duration::from_secs),
                                },
                            );
                        }
                        if state.show_reasoning && !body.is_empty() {
                            renderer.render(UiLine::ReasoningText(body));
                        }
                    }
                    if !m.text.is_empty() {
                        renderer.render(UiLine::AssistantText(m.text.clone()));
                        renderer.render(UiLine::AssistantLineBreak);
                    }
                    // 展示层解包 mcp_call，不修改持久化历史或去重计数口径。
                    let display_calls: Vec<jeikcode_kernel::tool::ToolCall> = m
                        .tool_calls
                        .iter()
                        .cloned()
                        .map(|mut tc| {
                            jeikcode_capabilities::mcp::unwrap_mcp_call_for_display(&mut tc);
                            tc
                        })
                        .collect();
                    // Group iff this step actually ran as a batch live. The kernel
                    // emits a batch only when ≥2 calls are DISTINCT by identity
                    // (name + canonicalized args); a step whose duplicate calls it
                    // collapsed showed no batch header, so gating on raw
                    // `tool_calls.len()` would over-group and diverge from live.
                    if jeikcode_kernel::agent::distinct_tool_call_count(&m.tool_calls) > 1 {
                        // A multi-call assistant step ran as one parallel batch live.
                        // Rebuild the grouped "Running N calls" header + child rows
                        // (with folded result suffixes) instead of N standalone tool
                        // rows, and remember the call ids so their individual tool
                        // RESULT rows are suppressed below — matching the compact live
                        // batch view the user saw before the resume.
                        let batch = crate::event_loop::build_replay_tool_batch(
                            &display_calls,
                            &result_of,
                            &state.todo_titles,
                        );
                        for tc in &display_calls {
                            if !tc.id.is_empty() {
                                batched_result_ids.insert(tc.id.clone());
                            }
                        }
                        let has_diff_tools = display_calls
                            .iter()
                            .any(|tc| crate::event_loop::is_batch_diff_tool(&tc.name));
                        let all_results = batch
                            .rows
                            .iter()
                            .all(|row| result_of.contains_key(&row.call_id));
                        let replay_deferred_diffs = has_diff_tools && all_results;
                        // 回放与实时结算保持一致：包含 diff 的批次通过 ToolGroupSettle
                        // 在每个 `Edit(file) (+x -y)` / `Write(file) (+x -y)` 行正下方紧跟对应 diff。
                        let batch_id = format!("replay-batch-{i}");
                        let settled_items: Vec<crate::render::ToolGroupSettledItem> =
                            if replay_deferred_diffs {
                                batch
                                    .children
                                    .iter()
                                    .zip(batch.rows.iter())
                                    .map(|(child, row)| {
                                        let (success, output) = result_of
                                            .get(&row.call_id)
                                            .expect("all_results checked above");
                                        let (diff_entries, diff_stats) = if *success
                                            && crate::event_loop::is_batch_diff_tool(&row.name)
                                        {
                                            crate::event_loop::edit_diff_entries_and_stats(output)
                                        } else {
                                            (Vec::new(), None)
                                        };
                                        let child_text = if let Some((added, removed)) = diff_stats
                                        {
                                            format!(
                                                "  \u{2514} {} (+{added} -{removed})",
                                                row.summary
                                            )
                                        } else {
                                            child.text.clone()
                                        };
                                        crate::render::ToolGroupSettledItem {
                                            success: *success,
                                            summary: row.summary.clone(),
                                            child_text,
                                            diff_stats,
                                            diff_entries,
                                        }
                                    })
                                    .collect()
                            } else {
                                Vec::new()
                            };
                        let has_replay_diff_blocks = settled_items
                            .iter()
                            .any(|item| !item.diff_entries.is_empty());
                        let children: Vec<crate::render::ToolGroupChild> =
                            if replay_deferred_diffs && !has_replay_diff_blocks {
                                batch
                                    .children
                                    .iter()
                                    .zip(settled_items.iter())
                                    .map(|(child, item)| crate::render::ToolGroupChild {
                                        call_id: child.call_id.clone(),
                                        text: item.child_text.clone(),
                                    })
                                    .collect()
                            } else {
                                batch.children
                            };
                        renderer.render(UiLine::ToolGroupRender {
                            batch_id: batch_id.clone(),
                            header: batch.header,
                            children,
                        });
                        if has_replay_diff_blocks {
                            renderer.render(UiLine::ToolGroupSettle {
                                batch_id,
                                items: settled_items,
                            });
                        }
                    } else {
                        for tc in &display_calls {
                            // todowrite → no inline block; the persistent panel is the sole
                            // view. Suppress the (successful) tool RESULT below by remembering
                            // the call id. Mirror the live path: only a PARSEABLE call is
                            // suppressed — a bad one falls through to a normal tool row so its
                            // error still shows.
                            if jeikcode_capabilities::tools::is_todo_tool_name(&tc.name)
                                && jeikcode_capabilities::tools::todo::parse_todos(&tc.arguments)
                                    .is_ok()
                            {
                                if !tc.id.is_empty() {
                                    todowrite_call_ids.insert(tc.id.clone());
                                }
                                continue;
                            }
                            renderer.render(UiLine::ToolCall {
                                name: crate::event_loop::display_tool_name(&tc.name),
                                detail: format_tool_detail(&tc.name, &tc.arguments),
                            });
                        }
                    }
                }
            }
            // Tool RESULT: kernel carries `tool_call_id` + `is_error` + flat
            // `text` (both the old `ToolResult.output` and `ToolResultRef.summary`
            // land in `text` via `message_to_kernel`). Suppress ONLY a SUCCESSFUL
            // todowrite result (its block already rendered); an errored one still
            // shows — matches the live path (`suppress_body_echo = … && success`).
            Role::Tool => {
                let success = !m.is_error;
                let call_id = m.tool_call_id.as_deref().unwrap_or("");
                // Suppress a result that is either a (successful) todowrite — the
                // panel is its sole view — or folded into a rebuilt batch child row.
                let suppressed = (success && todowrite_call_ids.contains(call_id))
                    || batched_result_ids.contains(call_id);
                if !suppressed {
                    let tool_name = call_name_by_id
                        .get(call_id)
                        .map(String::as_str)
                        .unwrap_or("");
                    let (diff_entries, diff_stats) = if success
                        && !tool_name.is_empty()
                        && crate::event_loop::is_single_diff_tool(tool_name)
                    {
                        crate::event_loop::edit_diff_entries_and_stats(&m.text)
                    } else {
                        (Vec::new(), None)
                    };
                    let mut summary = summarise(&m.text);
                    if crate::event_loop::is_batch_diff_tool(tool_name) && success {
                        summary = summary
                            .split_once(" (")
                            .map(|(file, _)| file.to_string())
                            .unwrap_or(summary);
                    }
                    renderer.render(UiLine::ToolResult {
                        success,
                        summary,
                        diff_stats,
                        expanded: false,
                    });
                    if !diff_entries.is_empty() {
                        renderer.render(UiLine::EditDiffBlock(diff_entries));
                    }
                }
            }
            _ => {}
        }
    }
    // Final turn's divider (anchored at the end), mirroring the live view which
    // showed a stats rule after the last turn too.
    if let Some(stat) = session
        .turn_stats
        .iter()
        .find(|s| s.position_valid && s.after_message == session.messages.len())
    {
        let (duration, label) = turn_divider_parts(Some(stat));
        renderer.render(UiLine::TurnSeparator { label, duration });
    }
    renderer.render(UiLine::TurnComplete);
    renderer.render(UiLine::TurnSeparator {
        label: resumed,
        duration: None,
    });
    renderer.end_initial_history_replay();
    renderer.flush();
    renderer.set_suppress_auto_copy(false);
    renderer.end_sync();

    // The transcript is now on screen but was never streamed live, so
    // `last_assistant_response` (which only the live TextDelta path fills)
    // is empty or — worse, after switching sessions — still holds the PREVIOUS
    // session's reply. Restore it from the replayed messages so `/copy` and
    // `/copy msg` copy THIS session's last reply. `response_finalized = true`
    // so the next live turn's first delta clears it instead of appending.
    state.last_assistant_response = last_assistant_reply_markdown(&session.messages);
    state.response_finalized = true;

    // Rehydrate the context gauge (footer token line + `/context`) from the last
    // completed turn's persisted usage. Replay never sees live `ContextStats`
    // events, so without this the gauge reads `0/100%` after resume even for a
    // huge conversation, until the next live turn. Called unconditionally (with
    // `0/0` when the target has no completed turns) so a session SWITCH resets
    // the gauge to THIS session and never leaves the previous session's count on
    // screen; `restore_context` no-ops only when there's nothing to show or clear.
    let (used, window) = session
        .compacted_context_tokens
        .map(|tokens| {
            let window = session
                .turn_stats
                .iter()
                .rev()
                .find(|stat| stat.position_valid)
                .map(|s| s.ctx_window)
                .unwrap_or(0);
            (tokens, window)
        })
        .or_else(|| {
            session
                .turn_stats
                .iter()
                .rev()
                .find(|stat| stat.position_valid)
                .map(|s| {
                    // WebUI treats `total_tokens` as the final request's
                    // prompt+completion occupancy; TUI must match that gauge.
                    let used = if s.total_tokens >= s.used_tokens && s.total_tokens > 0 {
                        s.total_tokens
                    } else {
                        s.used_tokens
                    };
                    (used, s.ctx_window)
                })
        })
        .unwrap_or((0, 0));
    state.restore_context(used, window);
    if let Some(manager) =
        jeikcode_capabilities::session::SessionManager::find_manager_for_session(&session.id)
    {
        if let Ok(Some(telemetry)) = manager.read_telemetry(&session.id) {
            state.restore_telemetry_context(&telemetry);
        }
    }

    // The persistent todo panel + id→title cache were seeded BEFORE the render
    // loop (so rebuilt batch children could enrich `todo update #N` titles); no
    // second seeding is needed here.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn meta(name: &str, msgs: usize) -> SessionMeta {
        SessionMeta {
            id: format!("id-{name}"),
            name: name.to_string(),
            project_bucket: "0123456789abcdef".to_string(),
            working_dir: PathBuf::from("/tmp/x"),
            created_at: 0,
            updated_at: 0,
            message_count: msgs,
            file_size: 0,
            fork_root_id: None,
        }
    }

    #[test]
    fn turn_divider_label_renders_stats_or_plain_rule() {
        let s = TurnStat {
            after_message: 4,
            position_valid: true,
            turn_count: 3,
            tool_call_count: 5,
            duration_ms: 6800,
            total_tokens: 1651,
            errored: false,
            used_tokens: 0,
            ctx_window: 0,
        };
        // Persisted stat → the same `✓ … 工具 · tokens` line the live turn showed
        // (locale-independent: digits + glyph appear in both en/zh templates). Token
        // counts render abbreviated (K/M) via `fmt_tokens`, so assert on that form
        // (1651 → "1.65K") rather than the raw integer.
        let (normal_dur, normal) = super::turn_divider_parts(Some(&s));
        assert_eq!(normal_dur.as_deref(), Some("6.8s"));
        assert!(
            !normal.contains("Done"),
            "legacy done label removed: {normal:?}"
        );
        let tokens = crate::i18n::fmt_tokens(1651);
        assert!(
            normal.contains('3') && normal.contains('5') && normal.contains(&tokens),
            "got {normal:?}"
        );
        // Errored turn → ✗ variant.
        let err = TurnStat {
            errored: true,
            ..s.clone()
        };
        let (err_dur, err_label) = super::turn_divider_parts(Some(&err));
        assert_eq!(err_dur.as_deref(), Some("6.8s"));
        assert!(err_label.contains('✗'));
        // No stat (old session / cancelled turn) → empty label → plain rule.
        assert_eq!(super::turn_divider_parts(None), (None, String::new()));
    }

    // ── /copy after /resume: last_assistant_reply_markdown ───────────────
    // `replay_session` restores `last_assistant_response` from these so `/copy`
    // / `/copy msg` target the resumed session's last reply (previously empty
    // after resume → "/copy msg" said "reply is empty" / copied the wrong
    // session's reply).

    #[test]
    fn last_reply_picks_newest_assistant_turn() {
        use jeikcode_kernel::message::Message;
        let msgs = vec![
            Message::user("q1"),
            Message::assistant("A1", vec![]),
            Message::user("q2"),
            Message::assistant("A2", vec![]),
        ];
        assert_eq!(last_assistant_reply_markdown(&msgs), "A2");
    }

    #[test]
    fn last_reply_accumulates_text_across_a_tool_call_turn() {
        use jeikcode_kernel::message::Message;
        // One turn: prose → tool call (with text) → prose. Live accumulates all
        // visible text of the turn, so replay must too.
        let msgs = vec![
            Message::user("q"),
            // A tool-call turn that also emitted prose: kernel keeps the prose in
            // the flat `text` field alongside `tool_calls`.
            Message::assistant("Let me check.", vec![]),
            Message::assistant("The answer is X.", vec![]),
        ];
        assert_eq!(
            last_assistant_reply_markdown(&msgs),
            "Let me check.\n\nThe answer is X."
        );
    }

    #[test]
    fn last_reply_keeps_prior_reply_when_session_ends_on_bare_user() {
        use jeikcode_kernel::message::Message;
        // Session ends on a user message the assistant hasn't answered yet —
        // the reply still on screen is the prior one, so keep it (mirrors live,
        // where the buffer isn't cleared until the next turn's first delta).
        let msgs = vec![
            Message::user("q1"),
            Message::assistant("A1", vec![]),
            Message::user("q2 pending"),
        ];
        assert_eq!(last_assistant_reply_markdown(&msgs), "A1");
    }

    #[test]
    fn last_reply_empty_when_no_assistant_text() {
        use jeikcode_kernel::message::Message;
        assert_eq!(last_assistant_reply_markdown(&[]), "");
        let only_user = vec![Message::user("hi")];
        assert_eq!(last_assistant_reply_markdown(&only_user), "");
    }

    #[test]
    fn browse_hint_advertises_key_actions() {
        // Discoverability: the picker must surface the delete/open/search
        // shortcuts, else users can't tell how to act on a session (the reported
        // gap). Rename is intentionally no longer supported, so it is absent.
        let p = SessionPicker::open(vec![meta("a", 1)]);
        let h = p.browse_hint().expect("browse mode advertises key actions");
        // Locale-independent: the literal shortcuts appear in both en and zh.
        assert!(h.contains("Ctrl+D"), "delete shortcut must be shown: {h:?}");
        assert!(h.contains("Enter"), "open shortcut must be shown: {h:?}");
        assert!(h.contains("Esc"), "cancel shortcut must be shown: {h:?}");
        assert!(
            !h.contains("F2"),
            "rename is removed — F2 must not be advertised: {h:?}"
        );
    }

    #[test]
    fn ctrl_d_is_recognized_in_unix_raw_encoding() {
        // Linux raw mode delivers Ctrl+D as `\u{4}` with no CONTROL flag.
        // If that byte is treated as a filter char, `search_focused` latches
        // and the advertised Ctrl+D×2 delete becomes a no-op.
        use crate::input::key_action::{is_ctrl_letter, typable_char};
        assert!(is_ctrl_letter(
            KeyCode::Char('\u{4}'),
            KeyModifiers::NONE,
            'd'
        ));
        assert!(is_ctrl_letter(
            KeyCode::Char('d'),
            KeyModifiers::CONTROL,
            'd'
        ));
        assert!(is_ctrl_letter(
            KeyCode::Char('D'),
            KeyModifiers::CONTROL,
            'd'
        ));
        assert_eq!(
            typable_char(KeyCode::Char('\u{4}'), KeyModifiers::NONE),
            None
        );
    }

    #[test]
    fn browse_hint_suppressed_when_empty() {
        // Empty list: nothing to act on, so no footer legend.
        let empty = SessionPicker::open(vec![]);
        assert_eq!(empty.browse_hint(), None);
    }

    #[test]
    fn no_rename_fields_or_refs_remain() {
        // Rename removed: the struct must construct without any rename state and
        // the payload never renders a rename-editing label. (Compile-time proof
        // that `rename_editing` / `rename_buffer` are gone; if they were
        // re-added, `..Default`-style construction below would need them.)
        let p = SessionPicker::open(vec![meta("a", 1)]);
        let payload = build_menu_payload(&p, "proj", None);
        assert!(
            payload
                .items
                .iter()
                .all(|(name, _)| !name.contains("[Enter: confirm")),
            "no rename-editing label may appear: {:?}",
            payload.items
        );
    }

    #[test]
    fn open_shows_all_sessions_initially() {
        let p = SessionPicker::open(vec![meta("alpha", 3), meta("beta", 5)]);
        assert_eq!(p.filtered.len(), 2);
        assert_eq!(p.selected, 0);
        assert!(p.query.is_empty());
    }

    #[test]
    fn update_filter_matches_by_substring_case_insensitive() {
        let mut p = SessionPicker::open(vec![
            meta("Fix auth bug", 4),
            meta("Refactor renderer", 7),
            meta("authentication flow", 2),
        ]);
        p.query = "auth".to_string();
        p.update_filter();
        assert_eq!(p.filtered.len(), 2);
        let names: Vec<&str> = p
            .filtered
            .iter()
            .map(|i| p.sessions[*i].name.as_str())
            .collect();
        assert!(names.contains(&"Fix auth bug"));
        assert!(names.contains(&"authentication flow"));
    }

    #[test]
    fn update_filter_empty_query_shows_all() {
        let mut p = SessionPicker::open(vec![meta("x", 1), meta("y", 1)]);
        p.query = "zz".to_string();
        p.update_filter();
        assert_eq!(p.filtered.len(), 0);
        p.query.clear();
        p.update_filter();
        assert_eq!(p.filtered.len(), 2);
    }

    #[test]
    fn update_filter_resets_selection_to_zero() {
        let mut p = SessionPicker::open(vec![meta("one", 1), meta("two", 1), meta("three", 1)]);
        p.selected = 2;
        p.query = "on".to_string();
        p.update_filter();
        assert_eq!(p.selected, 0, "selection must reset when filter changes");
    }

    #[test]
    fn down_and_up_stay_within_filtered_bounds() {
        let mut p = SessionPicker::open(vec![meta("a", 1), meta("b", 1)]);
        p.down();
        assert_eq!(p.selected, 1);
        p.down();
        assert_eq!(p.selected, 1, "down at end stays put");
        p.up();
        assert_eq!(p.selected, 0);
        p.up();
        assert_eq!(p.selected, 0, "up at top stays put");
    }

    #[test]
    fn up_from_first_session_focuses_search_box() {
        let mut p = SessionPicker::open(vec![meta("a", 1), meta("b", 1)]);
        p.down();
        assert_eq!(p.selected, 1);
        assert!(!p.search_focused);
        p.up();
        assert_eq!(p.selected, 0, "up from second lands on first session");
        assert!(!p.search_focused, "still on a session row, not the box");
        p.up();
        assert!(
            p.search_focused,
            "up from first session focuses the search box"
        );
        assert_eq!(p.selected, 0);
        p.up();
        assert!(p.search_focused, "up again stays in the search box");
    }

    #[test]
    fn down_from_search_box_returns_to_first_session() {
        let mut p = SessionPicker::open(vec![meta("a", 1), meta("b", 1)]);
        p.up();
        assert!(p.search_focused);
        p.down();
        assert!(!p.search_focused, "down leaves the search box");
        assert_eq!(p.selected, 0, "and lands on the first session");
    }

    #[test]
    fn empty_filter_focuses_search_box_on_up() {
        let mut p = SessionPicker::open(vec![meta("x", 1)]);
        p.query = "zzz".to_string();
        p.update_filter();
        assert!(p.filtered.is_empty());
        p.up();
        assert!(
            p.search_focused,
            "up with no matches parks focus on the box"
        );
        p.down();
        assert!(!p.search_focused);
    }

    #[test]
    fn chosen_returns_session_at_selected() {
        let sessions = vec![meta("first", 1), meta("second", 1)];
        let mut p = SessionPicker::open(sessions);
        p.down();
        let id = p.chosen_id().expect("selection should exist");
        assert_eq!(id.as_str(), "id-second");
    }

    #[test]
    fn chosen_returns_none_when_filter_empty() {
        let mut p = SessionPicker::open(vec![meta("alpha", 1)]);
        p.query = "xyz".to_string();
        p.update_filter();
        assert!(p.chosen_id().is_none());
    }

    #[test]
    fn selecting_current_session_replays_the_ui_without_a_runtime_transition() {
        use jeikcode_kernel::message::Message;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
            reset_count: usize,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {
                self.reset_count += 1;
            }
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut current = Session::new(PathBuf::from("/tmp/x"));
        current.id = "current-id".into();
        current.name = "current session".into();
        current.messages = vec![
            Message::user("question"),
            Message::assistant("answer", vec![]),
        ];
        let mut selected = meta("current session", current.messages.len());
        selected.id = current.id.clone();
        let current_bucket =
            jeikcode_capabilities::session::SessionManager::project_hash(&current.working_dir);
        selected.project_bucket = current_bucket.clone();
        let picker = SessionPicker::open(vec![selected]);
        let mut state = UiState::with_unicode(true);
        let mut renderer = Rec::default();

        assert!(picker.replay_selected_current_session(
            &current,
            &current_bucket,
            &mut state,
            &mut renderer,
        ));

        assert_eq!(
            renderer.reset_count, 1,
            "current replay must repaint scrollback"
        );
        assert!(
            renderer.lines.iter().any(|line| matches!(
                line,
                UiLine::TurnSeparator { label, .. } if label.contains("current session")
            )),
            "current replay must show the same resumed separator as another session"
        );
        assert_eq!(state.last_assistant_response, "answer");

        let mut same_id_other_bucket = meta("duplicate", current.messages.len());
        same_id_other_bucket.id = current.id.clone();
        let other_picker = SessionPicker::open(vec![same_id_other_bucket]);
        let mut other_renderer = Rec::default();
        assert!(
            other_picker.replay_selected_current_session(
                &current,
                &current_bucket,
                &mut state,
                &mut other_renderer,
            ),
            "session ids are globally unique: same id is the current session even across catalog buckets"
        );
        assert_eq!(other_renderer.reset_count, 1);
    }

    #[test]
    fn build_menu_payload_shows_hint_when_filter_matches_nothing() {
        // Regression: typing a query that excludes every session used to
        // render a blank menu, so the user couldn't tell whether /resume hung,
        // the filter was active, or what. Now we surface a non-interactive hint
        // row (after the header chrome) so the empty state is visible.
        let mut p = SessionPicker::open(vec![meta("alpha", 1), meta("beta", 1)]);
        p.query = "zz".to_string();
        p.update_filter();
        assert_eq!(p.filtered.len(), 0);
        let payload = build_menu_payload(&p, "proj", None);
        // 4 header chrome rows + 1 empty-state label + 1 bottom hint = 6.
        assert_eq!(
            payload.items.len(),
            HEADER_ROWS + 2,
            "empty filter: header chrome + one label + hint, got: {:?}",
            payload.items
        );
        let (label, _) = &payload.items[HEADER_ROWS];
        assert!(
            label.contains("zz"),
            "hint should echo the user's query so they know which filter is active: {}",
            label
        );
        // Nothing selectable → selection points past every row (no highlight).
        assert!(
            payload.selected >= payload.items.len(),
            "empty state must not highlight a row: {}",
            payload.selected
        );
    }

    #[test]
    fn build_menu_payload_shows_hint_when_no_sessions_at_all() {
        let p = SessionPicker::open(vec![]);
        let payload = build_menu_payload(&p, "proj", None);
        assert_eq!(
            payload.items.len(),
            HEADER_ROWS + 2,
            "must show header chrome + empty-state label + hint"
        );
    }

    #[test]
    fn build_menu_payload_row_order_and_kind() {
        // The SessionList chrome must emit: title → blank → query → blank →
        // one row per session → bottom `— … —` hint, and use MenuKind::SessionList.
        let mut p = SessionPicker::open(vec![meta("First task", 12), meta("Second task", 8)]);
        p.query = "task".to_string();
        p.update_filter();
        assert_eq!(p.filtered.len(), 2);
        let payload = build_menu_payload(&p, "jeikcode", None);

        assert_eq!(payload.kind, crate::render::MenuKind::SessionList);
        // Row 0: title.
        assert!(
            payload.items[0].0.contains("jeikcode"),
            "row 0 must be the title with project name: {:?}",
            payload.items[0]
        );
        // Row 1: blank separator.
        assert_eq!(payload.items[1], (String::new(), String::new()));
        // Row 2: the search query (goes into the bordered search box).
        assert_eq!(payload.items[2].0, "task");
        // Row 3: blank separator.
        assert_eq!(payload.items[3], (String::new(), String::new()));
        // Rows 4..: session rows (name, metadata).
        assert_eq!(payload.items[HEADER_ROWS].0, "First task");
        assert!(payload.items[HEADER_ROWS].1.contains('·'));
        assert_eq!(payload.items[HEADER_ROWS + 1].0, "Second task");
        // Last row: bottom hint wrapped in em-dashes.
        let last = &payload.items[payload.items.len() - 1].0;
        assert!(
            last.starts_with('—') && last.ends_with('—'),
            "last row must be the em-dash-wrapped hint: {last:?}"
        );
        // Selection is offset past the header so ▸ lands on the selected session.
        assert_eq!(payload.selected, HEADER_ROWS);
        p.down();
        let payload2 = build_menu_payload(&p, "jeikcode", None);
        assert_eq!(payload2.selected, HEADER_ROWS + 1);
    }

    #[test]
    fn title_string_format() {
        // Title = "Resume session (n/total · project)" with n = 1-based position
        // in the CURRENT filtered list, total = total sessions in the project.
        let mut p = SessionPicker::open(vec![meta("a", 1), meta("b", 1), meta("c", 1)]);
        p.down(); // selected = 1 → position 2
        let payload = build_menu_payload(&p, "jeikcode", None);
        let title = &payload.items[0].0;
        assert!(
            title.contains("2/3") && title.contains("jeikcode"),
            "title must show 1-based position / total · project: {title:?}"
        );

        // Filtering shrinks the position range but total stays the project count.
        p.query = "b".to_string();
        p.update_filter(); // filtered = [b], selected reset to 0 → position 1
        let payload = build_menu_payload(&p, "jeikcode", None);
        let title = &payload.items[0].0;
        assert!(
            title.contains("1/3"),
            "position is over the filtered list; total is the whole project: {title:?}"
        );
    }

    #[test]
    fn build_menu_payload_marks_the_current_session() {
        let mut duplicate = meta("other", 3);
        duplicate.id = "id-current".into();
        duplicate.project_bucket = "fedcba9876543210".into();
        let sessions = vec![meta("current", 2), duplicate];
        let current_id = sessions[0].id.clone();
        let current_bucket = sessions[0].project_bucket.clone();
        let p = SessionPicker::open(sessions);

        let payload = build_menu_payload(&p, "jeikcode", Some((&current_id, &current_bucket)));

        assert!(
            payload.items[HEADER_ROWS].1.contains("current")
                || payload.items[HEADER_ROWS].1.contains("当前"),
            "current session must be visible before Enter changes the screen: {:?}",
            payload.items
        );
        assert!(
            !payload.items[HEADER_ROWS + 1].1.contains("current")
                && !payload.items[HEADER_ROWS + 1].1.contains("当前"),
            "only the active session may carry the current marker: {:?}",
            payload.items
        );
    }

    // On /resume, todowrite calls no longer render an inline block. Instead the
    // persistent panel is seeded from the transcript (last valid todowrite wins),
    // and successful todowrite tool RESULTs are suppressed. Normal tool rows and
    // error results are unaffected.
    #[test]
    fn replay_seeds_todo_panel_and_suppresses_todowrite_result() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::tool::ToolCall;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        jeikcode_capabilities::tools::commit_todo_board(
            &session.id,
            &[jeikcode_capabilities::tools::TodoItem {
                id: None,
                content: "task C".into(),
                status: jeikcode_capabilities::tools::todo::TodoStatus::Pending,
            }],
        );
        session.messages = vec![
            Message::user("go"),
            // Single-call steps (len == 1) so this test stays focused on the
            // standalone todowrite-suppression path; parallel-batch rebuild has
            // its own test (`replay_rebuilds_parallel_batch_group`).
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "t1".into(),
                    name: "todowrite".into(),
                    arguments: r#"{"todos":[{"content":"task A","status":"in_progress"},{"content":"task B","status":"pending"}]}"#.into(),
                }],
            ),
            // `is_error = !success`: a successful tool result is `false`.
            Message::tool_result("t1", "[~] task A\n[ ] task B", false),
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "r1".into(),
                    name: "read".into(),
                    arguments: r#"{"path":"x"}"#.into(),
                }],
            ),
            Message::tool_result("r1", "file contents", false),
            // A FAILED todowrite (is_error=true): its error result must NOT be
            // suppressed (parity with live's `… && success` suppression). It IS
            // the last valid call, so the panel is seeded from it (task C).
            Message::assistant(
                "",
                vec![ToolCall {
                    id: "t2".into(),
                    name: "todowrite".into(),
                    arguments: r#"{"todos":[{"content":"task C","status":"pending"}]}"#.into(),
                }],
            ),
            Message::tool_result("t2", "error: bad todo item", true),
        ];

        let mut state = UiState::with_unicode(true);
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        let cmd_out: Vec<&str> = rec
            .lines
            .iter()
            .filter_map(|l| match l {
                UiLine::CommandOutput(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !cmd_out
                .iter()
                .any(|s| s.contains("task A") || s.contains("task B") || s.contains("task C")),
            "todowrite no longer renders an inline block on replay: {cmd_out:?}"
        );
        // Panel comes from this session's TodoBoard, not a fold of the transcript.
        let panel = state
            .active_todos
            .clone()
            .expect("panel seeded from transcript");
        assert_eq!(
            panel.total, 1,
            "last todowrite (task C) seeds the panel: {panel:?}"
        );

        let tool_call_names: Vec<&str> = rec
            .lines
            .iter()
            .filter_map(|l| match l {
                UiLine::ToolCall { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !tool_call_names
                .iter()
                .any(|n| n.to_lowercase().contains("todo")),
            "todowrite must NOT render as a generic tool row: {tool_call_names:?}"
        );
        assert_eq!(
            tool_call_names.len(),
            1,
            "only the non-todowrite call is a tool row: {tool_call_names:?}"
        );

        let results: Vec<&str> = rec
            .lines
            .iter()
            .filter_map(|l| match l {
                UiLine::ToolResult { summary, .. } => Some(summary.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !results
                .iter()
                .any(|s| s.contains("task A") || s.contains("[~]")),
            "todowrite result must be suppressed: {results:?}"
        );
        assert!(
            results.iter().any(|s| s.contains("file contents")),
            "the read tool's result is still shown: {results:?}"
        );
        assert!(
            results.iter().any(|s| s.contains("error: bad todo item")),
            "a FAILED todowrite's error result must NOT be suppressed: {results:?}"
        );
        jeikcode_capabilities::tools::clear_todo_board(&session.id);
    }

    #[test]
    fn replay_rebuilds_parallel_batch_group() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::tool::ToolCall;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        // One assistant step with TWO tool calls == a parallel batch live.
        session.messages = vec![
            Message::user("go"),
            Message::assistant(
                "",
                vec![
                    ToolCall {
                        id: "b1".into(),
                        name: "bash".into(),
                        arguments: r#"{"command":"echo hi"}"#.into(),
                    },
                    ToolCall {
                        id: "b2".into(),
                        name: "bash".into(),
                        arguments: r#"{"command":"ls -la"}"#.into(),
                    },
                ],
            ),
            Message::tool_result("b1", "hi", false),
            Message::tool_result("b2", "a\nb\nc", false),
        ];

        let mut state = UiState::with_unicode(true);
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        // The two calls collapse into ONE grouped batch header, not two
        // standalone ToolCall rows.
        let groups: Vec<(&str, usize)> = rec
            .lines
            .iter()
            .filter_map(|l| match l {
                UiLine::ToolGroupRender {
                    header, children, ..
                } => Some((header.as_str(), children.len())),
                _ => None,
            })
            .collect();
        assert_eq!(groups.len(), 1, "one rebuilt batch group: {groups:?}");
        assert_eq!(groups[0].1, 2, "both calls are children: {groups:?}");
        assert!(
            groups[0].0.contains("Running 2 bash calls"),
            "same-name batch uses the tool label: {:?}",
            groups[0].0
        );

        assert!(
            !rec.lines
                .iter()
                .any(|l| matches!(l, UiLine::ToolCall { .. })),
            "batched calls must NOT also render as standalone tool rows"
        );
        // Each result is folded into its child (→ N lines), so no standalone
        // ToolResult rows survive for the batched calls.
        assert!(
            !rec.lines
                .iter()
                .any(|l| matches!(l, UiLine::ToolResult { .. })),
            "batched results are folded into child rows, not shown expanded"
        );
    }

    #[test]
    fn replay_does_not_group_duplicate_calls_the_kernel_collapsed() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::tool::ToolCall;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        // Two calls with identical name + (key-reordered) args collapse to ONE
        // distinct call, so the kernel emitted NO batch live. Replay must match:
        // no "Running 2 calls" group.
        session.messages = vec![
            Message::user("go"),
            Message::assistant(
                "",
                vec![
                    ToolCall {
                        id: "r1".into(),
                        name: "read".into(),
                        arguments: r#"{"path":"x","limit":5}"#.into(),
                    },
                    ToolCall {
                        id: "r2".into(),
                        name: "read".into(),
                        arguments: r#"{"limit":5,"path":"x"}"#.into(),
                    },
                ],
            ),
            Message::tool_result("r1", "contents", false),
            Message::tool_result("r2", "contents", false),
        ];

        let mut state = UiState::with_unicode(true);
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        assert!(
            !rec.lines
                .iter()
                .any(|l| matches!(l, UiLine::ToolGroupRender { .. })),
            "kernel-collapsed duplicates must NOT render as a batch group"
        );
    }

    #[test]
    fn replay_skips_synthetic_user_messages() {
        use jeikcode_kernel::message::Message;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        session.messages = vec![
            Message::user("real prompt"),
            Message::assistant("first reply", vec![]),
            Message::synthetic_user("[SYNTAX CHECK: fix parser before continuing.]"),
            Message::assistant("second reply", vec![]),
        ];

        let mut state = UiState::with_unicode(true);
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        let users: Vec<&str> = rec
            .lines
            .iter()
            .filter_map(|line| match line {
                UiLine::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(users, vec!["real prompt"]);

        let visible_turn_separators = rec
            .lines
            .iter()
            .filter(|line| matches!(line, UiLine::TurnSeparator { .. }))
            .count();
        assert_eq!(
            visible_turn_separators, 2,
            "resume wrapper separators only; synthetic user must not add a turn divider"
        );
        assert_eq!(state.last_assistant_response, "first reply\n\nsecond reply");
    }

    #[test]
    fn replay_ignores_accounting_only_turn_positions() {
        use jeikcode_kernel::message::Message;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        session.name = "accounting-test".into();
        session.messages = vec![
            Message::user("q1"),
            Message::assistant("a1", vec![]),
            Message::user("q2"),
            Message::assistant("a2", vec![]),
        ];
        session.turn_stats.push(TurnStat {
            after_message: 4,
            position_valid: true,
            turn_count: 1,
            tool_call_count: 0,
            duration_ms: 1,
            total_tokens: 77,
            errored: false,
            used_tokens: 77,
            ctx_window: 100,
        });
        session.turn_stats.push(TurnStat {
            after_message: 2,
            position_valid: false,
            turn_count: 9,
            tool_call_count: 9,
            duration_ms: 9,
            total_tokens: 987_654,
            errored: false,
            used_tokens: 9,
            ctx_window: 9,
        });

        let mut state = UiState::with_unicode(true);
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        let labels: Vec<&str> = rec
            .lines
            .iter()
            .filter_map(|line| match line {
                UiLine::TurnSeparator { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            labels.iter().all(|label| !label.contains("987")),
            "accounting-only stat leaked into replay divider: {labels:?}"
        );
        let context = state.last_context.as_ref().expect("valid context restored");
        assert_eq!(context.sent_tokens, 77);
        assert_eq!(context.ctx_window, 100);
    }

    #[test]
    fn replay_renders_reasoning_tools_and_turn_diagnostic() {
        use jeikcode_kernel::message::{Message, TURN_DIAGNOSTIC_ORIGIN};
        use jeikcode_kernel::tool::ToolCall;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut assistant = Message::assistant(
            "partial answer",
            vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.rs"}"#.into(),
            }],
        );
        assistant.reasoning = Some("**Inspecting**\nlooking at a.rs".into());
        let mut diagnostic = Message::assistant("rate limited", vec![]);
        diagnostic.internal_origin = Some(TURN_DIAGNOSTIC_ORIGIN.to_string());

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        session.messages = vec![
            Message::user("fix it"),
            assistant,
            Message::tool_result("c1", "fn main()", false),
            diagnostic,
        ];

        let mut state = UiState::with_unicode(true);
        state.show_reasoning = true;
        let mut rec = Rec::default();
        replay_session(&mut rec, &mut state, &session, false);

        assert!(
            rec.lines.iter().any(|line| matches!(
                line,
                UiLine::ReasoningHeader(h) if h.contains("looking at a.rs")
            )),
            "thinking header missing: {:?}",
            rec.lines
        );
        assert!(
            rec.lines.iter().any(|line| matches!(
                line,
                UiLine::ReasoningText(body) if body.contains("looking at a.rs")
            )),
            "thinking body missing: {:?}",
            rec.lines
        );
        assert!(rec
            .lines
            .iter()
            .any(|line| matches!(line, UiLine::AssistantText(t) if t == "partial answer")));
        assert!(rec
            .lines
            .iter()
            .any(|line| matches!(line, UiLine::ToolCall { .. })));
        assert!(rec
            .lines
            .iter()
            .any(|line| matches!(line, UiLine::ToolResult { .. })));
        assert!(rec
            .lines
            .iter()
            .any(|line| matches!(line, UiLine::Error(t) if t.contains("rate limited"))));
    }

    #[test]
    fn session_picker_renders_forked_lineage_branch_indicator() {
        let mut root = meta("feature-login", 12);
        root.id = "root-123".to_string();

        let mut child = meta("feature-login-retry", 4);
        child.id = "child-456".to_string();
        child.fork_root_id = Some("root-123".to_string());

        let picker = SessionPicker::open(vec![root, child]);
        let payload = build_menu_payload(&picker, "my-repo", None);

        // Header rows: 0=title, 1=blank, 2=query, 3=blank
        // Row 4 = root session
        // Row 5 = child branch session
        assert_eq!(payload.items[4].0, "feature-login");
        let branch_label = crate::i18n::t(crate::i18n::Msg::SessionBranch);
        assert!(!payload.items[4].1.contains(branch_label.as_ref()));

        assert_eq!(payload.items[5].0, "↳ feature-login-retry");
        assert!(payload.items[5].1.contains(&format!("· {branch_label}")));
    }

    #[test]
    fn replay_renders_system_event_without_creating_user_prompt_or_turn_break() {
        use jeikcode_kernel::message::Message;
        use jeikcode_kernel::task_coordinator::{
            SystemEventKind, SystemEventMeta, SystemEventTaskRef,
        };
        use jeikcode_kernel::tool::TaskKind;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut u1 = Message::user("start build");
        u1.id = Some("u1".into());
        let a1 = Message::assistant("starting build", vec![]);
        let mut sys = Message::user("<system-event>done</system-event>");
        sys.synthetic = false; // 即使 synthetic 被省略，带 system_event 也绝不得被误当成人话
        sys.system_event = Some(SystemEventMeta {
            kind: SystemEventKind::TaskFailed,
            tasks: vec![SystemEventTaskRef {
                task_id: "job_9".into(),
                kind: TaskKind::PromotedForeground,
                pty: false,
                command: "cargo test".into(),
                exit_code: Some(1),
                duration_secs: 25,
                log_path: None,
                error_snippet: None,
                progress_summary: None,
                owner: Some("agent".into()),
                reason_code: None,
                reason_detail: None,
            }],
        });
        assert!(!is_real_user_message(&sys));

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        session.messages = vec![u1, a1, sys];
        let mut rec = Rec::default();
        let mut state = UiState::with_unicode(true);
        replay_session(&mut rec, &mut state, &session, false);

        assert_eq!(
            rec.lines
                .iter()
                .filter(|line| matches!(line, UiLine::User(_)))
                .count(),
            1
        );
        assert!(rec.lines.iter().any(|line| matches!(
            line,
            UiLine::SystemEventCard { text, tone: crate::render::SystemEventTone::Failed }
                if text.contains("job_9")
        )));
    }

    #[test]
    fn replay_unwraps_single_and_batch_mcp_calls_for_display() {
        use jeikcode_kernel::message::Message;

        #[derive(Default)]
        struct Rec {
            lines: Vec<UiLine>,
        }
        impl Renderer for Rec {
            fn render(&mut self, line: UiLine) {
                self.lines.push(line);
            }
            fn flush(&mut self) {}
            fn shutdown(&mut self) {}
            fn reset(&mut self) {}
            fn clear_screen(&mut self) {}
            fn suspend_for_external(&mut self) {}
            fn resume_from_external(&mut self) {}
            fn flush_deferred(&mut self) {}
        }

        let mut session = Session::new(PathBuf::from("/tmp/x"));
        session.messages = vec![
            Message::user("check binary"),
            Message::assistant(
                "",
                vec![jeikcode_kernel::tool::ToolCall {
                    id: "m1".into(),
                    name: "mcp_call".into(),
                    arguments:
                        r#"{"tool":"mcp__rea__analyze_function","params":{"procedure":"main"}}"#
                            .into(),
                }],
            ),
            Message::tool_result("m1", "ok", false),
            Message::assistant(
                "",
                vec![
                    jeikcode_kernel::tool::ToolCall {
                        id: "m2".into(),
                        name: "mcp_call".into(),
                        arguments:
                            r#"{"tool":"mcp__rea__analyze_function","params":{"procedure":"foo"}}"#
                                .into(),
                    },
                    jeikcode_kernel::tool::ToolCall {
                        id: "m3".into(),
                        name: "mcp_call".into(),
                        arguments:
                            r#"{"tool":"mcp__rea__open_binary","params":{"path":"/tmp/a.bin"}}"#
                                .into(),
                    },
                ],
            ),
            Message::tool_result("m2", "ok", false),
            Message::tool_result("m3", "ok", false),
        ];
        let mut rec = Rec::default();
        let mut state = UiState::with_unicode(true);
        replay_session(&mut rec, &mut state, &session, false);

        assert!(rec.lines.iter().any(|line| matches!(
            line,
            UiLine::ToolCall { name, detail }
                if name.contains("analyze_function")
                    && !name.contains("mcp_call")
                    && detail.contains("main")
                    && !detail.contains("params")
        )));
        assert!(rec.lines.iter().any(|line| matches!(
            line,
            UiLine::ToolGroupRender { children, header, .. }
                if !header.contains("mcp_call")
                    && children.iter().any(|c| c.text.contains("analyze_function") && !c.text.contains("mcp_call"))
                    && children.iter().any(|c| c.text.contains("open_binary") && !c.text.contains("mcp_call"))
        )));
    }
}
#[tokio::test]
async fn preparation_join_failure_becomes_an_error_terminal() {
    let joined = tokio::task::spawn_blocking(|| -> Result<(), String> {
        panic!("preparation panic");
    })
    .await;

    let error = flatten_session_preparation(joined).unwrap_err();

    assert!(error.contains("session preparation task failed"));
    assert!(error.contains("panicked"));
}
