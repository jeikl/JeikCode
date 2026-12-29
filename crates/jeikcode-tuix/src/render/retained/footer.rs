use super::*;

impl<W: Write + Send> RetainedRenderer<W> {
    pub(super) fn build_status_row(
        &self,
        status: &StatusLine,
        rule_width: usize,
        shell: bool,
    ) -> Vec<Cell> {
        let mut row = Vec::new();
        let pad = CellStyle::default();
        push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);

        // Status row carries load-bearing info (model / cwd / token count)
        // and live hints. Use the explicit high-contrast cool slate-blue `Hint`
        // role rather than SGR-2 faint on the default fg: faint turns the meta
        // text near-black on dark consoles and loses legibility.
        let secondary = self.style_for(Role::Hint);
        let error = self.style_for(Role::Error);
        let brand = self.style_for(Role::Brand);

        // Left mode badge — a single left-aligned badge covers all non-default
        // modes. The badge (`ModeBadge`) carries both its label and its colour
        // slot (`BadgeColour`), so the renderer just maps the slot to a
        // `CellStyle` — no per-mode `if/else if` branch needed.
        // `!` shell mode takes the slot over all mode badges: a `!` line runs
        // in the shell (bypassing the agent), so the agent mode is momentarily
        // moot — the `shell` badge (brand-purple, sibling of PLAN/auto) is
        // what matters.
        let (left_badge, left_badge_style): (Option<String>, CellStyle) = if shell {
            (Some("shell".to_string()), self.style_for(Role::Shell))
        } else if let Some(badge) = status.mode_indicator.as_ref() {
            let style = match badge.colour {
                crate::render::BadgeColour::Mode => self.style_for(Role::Mode),
                crate::render::BadgeColour::Plan => self.style_for(Role::Plan),
                crate::render::BadgeColour::Secondary => secondary.clone(),
            };
            (Some(badge.label.clone()), style)
        } else if let Some(b) = status.bypass_indicator.as_ref() {
            (Some(b.clone()), self.style_for(Role::Warning))
        } else {
            (None, brand.clone())
        };
        // The badge is followed by " · " (space · middot · space = width 3).
        // This constant must match the separator emitted in `push_badge` below.
        const BADGE_SEP_W: usize = 3;
        let mode_badge_w = left_badge
            .as_ref()
            .map(|s| crate::width::display_width(s) + BADGE_SEP_W)
            .unwrap_or(0);

        // Hint right-alignment math must reserve space for the mode badge
        // so it never collides with the right-aligned hint when wide.
        let max = rule_width.max(1);
        let right_reserved = mode_badge_w;
        let left_max = max.saturating_sub(right_reserved);

        let provider_str = if !status.provider.is_empty() {
            scrub_controls(&status.provider)
        } else {
            String::new()
        };
        let model_str = if !status.model.is_empty() {
            let mut s = scrub_controls(&status.model);
            if let Some(ref effort) = status.reasoning_effort {
                use std::fmt::Write;
                let _ = write!(s, " [{}]", effort);
            }
            s
        } else {
            String::new()
        };
        let ctx_str = if status.ctx_used > 0 || status.ctx_window > 0 {
            format_ctx_usage(status.ctx_used, status.ctx_window)
        } else {
            String::new()
        };
        let hint_data = status.hint.as_ref().map(|(raw, severity)| {
            (
                scrub_controls(raw),
                *severity,
                match severity {
                    crate::render::HintSeverity::Warning => error.clone(),
                    crate::render::HintSeverity::Info => secondary.clone(),
                    // `!` shell-mode affordance — brand purple, matching the box/badge.
                    crate::render::HintSeverity::Shell => self.style_for(Role::Shell),
                },
            )
        });
        let hint_fits = hint_data
            .as_ref()
            .is_some_and(|(hint, _, _)| crate::width::display_width(hint) + 1 < left_max);
        let left_fit_max = if hint_fits {
            let hint_w = hint_data
                .as_ref()
                .map(|(hint, _, _)| crate::width::display_width(hint))
                .unwrap_or(0);
            left_max.saturating_sub(hint_w + 1)
        } else {
            left_max
        };

        // Fit the left run by priority: context is load-bearing and must
        // survive narrow terminals; model/effort next; then provider; cwd is
        // hidden FIRST (and only shown when enough columns remain to be useful).
        // Display order stays Provider · Model · cwd · Context.
        let mut ctx_out = ctx_str;
        if !ctx_out.is_empty() && crate::width::display_width(&ctx_out) > left_fit_max {
            ctx_out = crate::width::truncate_to_width(&ctx_out, left_fit_max);
        }
        let mut used = crate::width::display_width(&ctx_out);
        let mut model_out = String::new();
        if !model_str.is_empty() {
            let sep = usize::from(used > 0) * 3;
            if used + sep < left_fit_max {
                let avail = left_fit_max - used - sep;
                model_out = if crate::width::display_width(&model_str) <= avail {
                    model_str
                } else {
                    crate::width::truncate_to_width(&model_str, avail)
                };
                if !model_out.is_empty() {
                    used += sep + crate::width::display_width(&model_out);
                }
            }
        }
        let mut provider_out = String::new();
        if !provider_str.is_empty() {
            let sep = usize::from(used > 0) * 3;
            if used + sep < left_fit_max {
                let avail = left_fit_max - used - sep;
                provider_out = if crate::width::display_width(&provider_str) <= avail {
                    provider_str
                } else {
                    crate::width::truncate_to_width(&provider_str, avail)
                };
                if !provider_out.is_empty() {
                    used += sep + crate::width::display_width(&provider_out);
                }
            }
        }
        let mut cwd_out = String::new();
        if !status.cwd.is_empty() {
            const MIN_CWD_BUDGET: usize = 10;
            let sep = usize::from(used > 0) * 3;
            let remaining = left_fit_max.saturating_sub(used + sep);
            if remaining >= MIN_CWD_BUDGET {
                let cwd_full = scrub_controls(&status.cwd);
                cwd_out = crate::width::truncate_path(&cwd_full, remaining);
            }
        }
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if !provider_out.is_empty() {
            parts.push(provider_out);
        }
        if !model_out.is_empty() {
            parts.push(model_out);
        }
        if !cwd_out.is_empty() {
            parts.push(cwd_out);
        }
        if !ctx_out.is_empty() {
            parts.push(ctx_out);
        }
        // NOTE: the goal indicator is NOT appended here any more — it lives on
        // its own dedicated footer row (`build_goal_row`) so it can't be the
        // first thing truncated off this line under a hint / narrow terminal.
        let left = parts.join(" · ");

        // Helper: emit the badge (with trailing space) then the rest, so
        // the mode indicator is always at column 0 (after PAD_COL) and
        // both hint / no-hint branches share the same prefix.
        let push_badge = |row: &mut Vec<Cell>| {
            if let Some(badge) = &left_badge {
                push_str_cells(row, badge, &left_badge_style);
                push_str_cells(row, " · ", &secondary);
            }
        };

        if let Some((hint, _severity, hint_style)) = hint_data.filter(|_| hint_fits) {
            let hint_w = crate::width::display_width(&hint);
            let left_w = crate::width::display_width(&left);
            let pad_w = max.saturating_sub(right_reserved + left_w + hint_w);
            push_badge(&mut row);
            push_str_cells(&mut row, &left, &secondary);
            push_str_cells(&mut row, &" ".repeat(pad_w), &pad);
            push_str_cells(&mut row, &hint, &hint_style);
        } else {
            let truncated = crate::width::truncate_to_width(&left, left_max);
            push_badge(&mut row);
            push_str_cells(&mut row, &truncated, &secondary);
        }
        row
    }

    /// Emit one dedicated footer row from its three width-fitted segments,
    /// with the calm shared hierarchy of the goal/loop/todo rows: `marker` in
    /// `Brand` (a small accent), `mid` in normal text, `meta` in `Muted` gray.
    /// Callers produce the tuple via the matching `*_row_parts` fn.
    pub(super) fn build_marker_row(&self, marker: &str, mid: &str, meta: &str) -> Vec<Cell> {
        let mut row = Vec::new();
        push_str_cells(&mut row, marker, &self.style_for(Role::Brand));
        push_str_cells(&mut row, mid, &CellStyle::default());
        push_str_cells(&mut row, meta, &self.style_for(Role::Muted));
        row
    }

    /// Build the dedicated goal row (one full-width line, shown while a `/goal`
    /// is Pursuing, PausedAtCap, or Satisfied). Three badge states drive the
    /// marker and text via `goal_row_parts_phase`.
    pub(super) fn build_goal_row(
        &self,
        goal: &crate::render::GoalStatus,
        rule_width: usize,
    ) -> Vec<Cell> {
        let (marker, body, meta) = goal_row_parts_phase(
            &scrub_controls(&goal.condition),
            goal.round,
            goal.elapsed_secs,
            rule_width.max(1),
            self.caps.unicode_symbols,
            goal.phase,
        );
        self.build_marker_row(marker, &body, &meta)
    }

    /// Effective panel height cap: `MAX_TODO_PANEL_ROWS`, clamped so the panel
    /// never claims more than the screen can spare (rules + one input + status).
    pub(super) fn todo_panel_cap(&self) -> usize {
        let h = self.screen.height() as usize;
        MAX_TODO_PANEL_ROWS.min(h.saturating_sub(4)).max(1)
    }

    /// Number of rows the footer process panel will occupy (0 when empty).
    pub(super) fn task_panel_row_count(&self, view: &TasksPanelView) -> usize {
        if view.rows.is_empty() {
            return 0;
        }
        let shown = view.rows.len().min(Self::MAX_TASK_PANEL_ROWS);
        1 + shown + usize::from(view.rows.len() > shown)
    }

    /// WebUI RunningTasksPanel equivalent: compact header with foreground /
    /// background counts + one line per active task with semantic kind colour.
    pub(super) fn build_task_rows(
        &self,
        view: &TasksPanelView,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        if view.rows.is_empty() {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let pad = CellStyle::default();
        let header = crate::i18n::t(crate::i18n::Msg::TasksPanelHeader {
            foreground: view.promoted,
            background: view.detached,
        })
        .into_owned();
        let mut head = Vec::new();
        push_str_cells(&mut head, "  ", &pad);
        push_str_cells(
            &mut head,
            if self.caps.unicode_symbols {
                "● "
            } else {
                "* "
            },
            &self.style_bold(Role::Brand),
        );
        push_str_cells(&mut head, &header, &self.style_bold(Role::ProcessMeta));
        let waiting_pty_count = view
            .rows
            .iter()
            .filter(|task| task.pty && task.input_owner.as_deref() == Some("user"))
            .count();
        if waiting_pty_count > 0 {
            let hint = crate::i18n::t(crate::i18n::Msg::TasksPtyWaitingHint {
                count: waiting_pty_count,
            })
            .into_owned();
            push_str_cells(&mut head, "  ·  ", &self.style_for(Role::FoldMuted));
            push_str_cells(&mut head, &hint, &self.style_bold(Role::Warning));
        }
        rows.push(head);

        let shown = view.rows.len().min(Self::MAX_TASK_PANEL_ROWS);
        let max_start = view.rows.len().saturating_sub(shown);
        let start = (self.status.tasks_scroll.max(0) as usize).min(max_start);
        let has_scrollbar = view.rows.len() > shown;
        let track_rows = shown;
        let thumb_len = if has_scrollbar && track_rows > 0 {
            ((track_rows * shown) / view.rows.len())
                .max(1)
                .min(track_rows)
        } else {
            0
        };
        let thumb_pos = if max_start > 0 && track_rows > thumb_len {
            start * (track_rows - thumb_len) / max_start
        } else {
            0
        };
        let scrollbar_track_style = CellStyle {
            faint: true,
            ..self.style_for(Role::Muted)
        };
        let scrollbar_thumb_style = self.style_bold(Role::Brand);
        for (row_idx, task) in view.rows.iter().skip(start).take(shown).enumerate() {
            let tone = if task.promoted {
                Role::TaskPromoted
            } else {
                Role::TaskDetached
            };
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", &pad);
            push_str_cells(
                &mut row,
                if self.caps.unicode_symbols {
                    "● "
                } else {
                    "o "
                },
                &self.style_bold(tone),
            );
            let meta = task.meta.trim();
            let waiting_user = task.pty && task.input_owner.as_deref() == Some("user");
            let badge = if waiting_user {
                format!(
                    " [{}]",
                    crate::i18n::t(crate::i18n::Msg::TasksPtyWaitingBadge)
                )
            } else {
                String::new()
            };
            let badge_w = crate::width::display_width(&badge);
            let meta_w = crate::width::display_width(meta);
            let cmd_budget = rule_width
                .saturating_sub(PAD_COL + 4 + meta_w + badge_w + 2)
                .max(8);
            let cmd =
                crate::width::truncate_with_ellipsis(&task.command.replace('\n', " "), cmd_budget);
            push_str_cells(&mut row, &cmd, &self.style_for(Role::FoldFg));
            if waiting_user {
                push_str_cells(&mut row, &badge, &self.style_bold(Role::Warning));
            }
            if !meta.is_empty() {
                push_str_cells(&mut row, "  ", &pad);
                push_str_cells(&mut row, meta, &self.style_for(Role::ProcessMeta));
            }
            if has_scrollbar {
                let used: usize = row.iter().map(|c| c.width as usize).sum();
                let target = rule_width.saturating_sub(1);
                if used < target {
                    push_str_cells(&mut row, &" ".repeat(target - used), &pad);
                }
                let on_thumb = row_idx >= thumb_pos && row_idx < thumb_pos + thumb_len;
                let glyph = if self.caps.unicode_symbols {
                    if on_thumb {
                        "█"
                    } else {
                        "│"
                    }
                } else if on_thumb {
                    "#"
                } else {
                    "|"
                };
                let style = if on_thumb {
                    &scrollbar_thumb_style
                } else {
                    &scrollbar_track_style
                };
                push_str_cells(&mut row, glyph, style);
            }
            rows.push(row);
        }
        if view.rows.len() > shown {
            let more = crate::i18n::t(crate::i18n::Msg::TasksPanelMore {
                count: view.rows.len() - shown,
            })
            .into_owned();
            let mut row = Vec::new();
            push_str_cells(&mut row, "    ", &pad);
            push_str_cells(&mut row, &more, &self.style_for(Role::FoldMuted));
            rows.push(row);
        }
        rows
    }

    /// WebUI `.chat-bottom-dock.has-both` parity: when the todo list and the
    /// background-task panel are both active, split the available rule width
    /// 50/50 with a 3-column divider (` │ `) instead of stacking them
    /// vertically. Returns `None` (stacked fallback) when either panel is
    /// absent/hidden or the terminal is too narrow for two readable columns.
    pub(super) fn todo_task_side_by_side_widths(
        &self,
        rule_width: usize,
    ) -> Option<(usize, usize)> {
        if self.status.subtasks.is_some() || self.modal_panel_rows() > 0 {
            return None;
        }
        let todo = self.status.todo.as_ref()?;
        let tasks = self.status.tasks.as_ref()?;
        if todo.items.is_empty() || tasks.rows.is_empty() {
            return None;
        }
        const GAP: usize = 3; // " │ "
        const MIN_COL: usize = 28;
        if rule_width < MIN_COL * 2 + GAP {
            return None;
        }
        let avail = rule_width - GAP;
        let left = avail / 2;
        Some((left, avail - left))
    }

    /// Height of the combined todo + background-task dock: side-by-side uses
    /// `max` (keeping the todo panel's leading spacer), stacked uses `sum`.
    fn combined_todo_task_rows(todo_rows: usize, task_rows: usize, side_by_side: bool) -> usize {
        if side_by_side {
            let spacer = usize::from(todo_rows >= 2);
            spacer + (todo_rows - spacer).max(task_rows)
        } else {
            todo_rows + task_rows
        }
    }

    /// Height contribution of the todo + background-task dock, mirroring
    /// `paint_footer` for both stacked and side-by-side layouts.
    pub(super) fn todo_task_panel_row_count(&self) -> usize {
        let rule_width = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        let todo_rows = if self.status.subtasks.is_none() {
            self.status
                .todo
                .as_ref()
                .map(|t| self.todo_panel_row_count(t))
                .unwrap_or(0)
        } else {
            0
        };
        let task_rows = if self.modal_panel_rows() == 0 {
            self.status
                .tasks
                .as_ref()
                .map(|view| self.task_panel_row_count(view))
                .unwrap_or(0)
        } else {
            0
        };
        let side_by_side = self.todo_task_side_by_side_widths(rule_width).is_some();
        Self::combined_todo_task_rows(todo_rows, task_rows, side_by_side)
    }

    /// Compose the todo panel (left) and background-task panel (right) into
    /// one 50/50 row band separated by ` │ `. The todo panel's leading spacer
    /// stays a full-width row above both columns so their headers align.
    pub(super) fn build_todo_task_side_by_side_rows(
        &self,
        todo: &crate::render::TodoProgress,
        tasks: &crate::render::TasksPanelView,
        left_width: usize,
        right_width: usize,
    ) -> Vec<Vec<Cell>> {
        let mut todo_rows = self.build_todo_rows(todo, left_width);
        let leading_spacer = todo_rows.first().is_some_and(|row| row.is_empty());
        if leading_spacer {
            todo_rows.remove(0);
        }
        let task_rows = self.build_task_rows(tasks, right_width);
        let body_len = todo_rows.len().max(task_rows.len());
        let mut out = Vec::with_capacity(body_len + usize::from(leading_spacer));
        if leading_spacer {
            out.push(Vec::new());
        }
        let divider_style = self.style_for(Role::Muted);
        let pad_style = CellStyle::default();
        for i in 0..body_len {
            let mut left = todo_rows.get(i).cloned().unwrap_or_default();
            clamp_cell_row(&mut left, left_width);
            Self::pad_row_to_width(&mut left, left_width, pad_style.clone());
            push_str_cells(&mut left, " │ ", &divider_style);
            let mut right = task_rows.get(i).cloned().unwrap_or_default();
            clamp_cell_row(&mut right, right_width);
            left.extend(right);
            out.push(left);
        }
        out
    }

    /// Number of rows the todo panel will occupy — mirrors `build_todo_rows`'
    /// row count without building cells (used by the footer height math).
    pub(super) fn todo_panel_row_count(&self, todo: &crate::render::TodoProgress) -> usize {
        todo_panel_rows(
            &todo.items,
            todo.completed,
            todo.in_progress,
            todo.total,
            self.todo_panel_cap(),
            self.status.todo_scroll,
        )
        .len()
    }

    pub(super) fn subtask_panel_cap(&self) -> usize {
        let h = self.screen.height() as usize;
        let hide_input_box = self.menu.as_ref().is_some_and(|menu| {
            matches!(
                menu.kind,
                crate::render::MenuKind::Plugin
                    | crate::render::MenuKind::Marketplace
                    | crate::render::MenuKind::PluginInfo
                    | crate::render::MenuKind::ProviderEndpoints
                    | crate::render::MenuKind::ModelPicker
                    | crate::render::MenuKind::SessionList
                    | crate::render::MenuKind::DirectoryList
            )
        });
        let status_rows = usize::from(
            !self.status.provider.is_empty()
                || !self.status.model.is_empty()
                || !self.status.cwd.is_empty()
                || self.status.hint.is_some(),
        );
        let goal_rows = usize::from(self.status.goal.is_some());
        let input_chrome = if hide_input_box {
            1 // shared top rule
        } else {
            3 + status_rows // top rule + one input row + bottom rule + status
        };
        let reserved = 1 // keep at least one body row visible
            + input_chrome
            + self.input_attachments.len()
            + self.max_menu_rows(h, 0)
            + goal_rows
            + self.build_command_output_rows().len();
        MAX_SUBTASK_PANEL_ROWS.min(h.saturating_sub(reserved))
    }

    pub(super) fn subtask_panel_row_count(
        &self,
        subtasks: &crate::render::SubtaskProgress,
    ) -> usize {
        let cap = self.subtask_panel_cap();
        if cap == 0 {
            return 0;
        }
        let running = subtasks
            .items
            .iter()
            .filter(|item| item.status == crate::render::SubtaskStatus::Running)
            .count();
        let failed = subtasks
            .items
            .iter()
            .filter(|item| item.status == crate::render::SubtaskStatus::Failed)
            .count();
        let pending = subtasks
            .items
            .iter()
            .filter(|item| item.status == crate::render::SubtaskStatus::Pending)
            .count();
        let needs_summary = failed > 0 || pending > 0 || running > MAX_VISIBLE_RUNNING_SUBTASKS;
        let spacer_rows = usize::from(cap >= 2);
        let summary_rows = usize::from(needs_summary && cap >= spacer_rows + 2);
        let visible_running = running
            .min(MAX_VISIBLE_RUNNING_SUBTASKS)
            .min(cap.saturating_sub(spacer_rows + 1 + summary_rows));
        spacer_rows + 1 + visible_running + summary_rows
    }

    /// Build the fixed Task fan-out panel. Only running children own detailed
    /// rows; pending and terminal children fold into the header/summary so they
    /// cannot displace current work. None of these rows enter scrollback.
    pub(super) fn build_subtask_rows(
        &self,
        subtasks: &crate::render::SubtaskProgress,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        use crate::render::SubtaskStatus;

        let cap = self.subtask_panel_cap();
        if cap == 0 {
            return Vec::new();
        }
        let mut rows = Vec::new();
        // Keep the transient task panel visually separate from the conversation
        // above it. On very short terminals the single available row remains
        // the header, so cosmetic spacing never displaces useful status.
        if cap >= 2 {
            rows.push(Vec::new());
        }

        let bold = CellStyle {
            bold: true,
            ..CellStyle::default()
        };
        let detail = self.style_for(Role::Secondary);
        let mut header = Vec::new();
        let marker = if self.caps.unicode_symbols {
            "\u{25cf}"
        } else {
            "*"
        };
        push_str_cells(&mut header, marker, &self.style_for(Role::Brand));
        push_str_cells(&mut header, " Subtasks", &bold);
        let failed = subtasks
            .items
            .iter()
            .filter(|item| item.status == SubtaskStatus::Failed)
            .count();
        let running = subtasks
            .items
            .iter()
            .filter(|item| item.status == SubtaskStatus::Running)
            .collect::<Vec<_>>();
        let pending = subtasks
            .items
            .iter()
            .filter(|item| item.status == SubtaskStatus::Pending)
            .collect::<Vec<_>>();
        let finished = subtasks.completed.saturating_add(failed);
        push_str_cells(
            &mut header,
            &format!(
                " \u{b7} {finished}/{} finished \u{b7} {} running \u{b7} {pending} pending",
                subtasks.total,
                running.len(),
                pending = pending.len()
            ),
            &detail,
        );
        rows.push(header);

        let needs_summary =
            failed > 0 || !pending.is_empty() || running.len() > MAX_VISIBLE_RUNNING_SUBTASKS;
        let summary_rows = usize::from(needs_summary && cap >= rows.len() + 1);
        let visible_running = running
            .len()
            .min(MAX_VISIBLE_RUNNING_SUBTASKS)
            .min(cap.saturating_sub(rows.len() + summary_rows));
        for item in running.iter().take(visible_running).copied() {
            let glyph = "\u{25cf}";
            let glyph = if self.caps.unicode_symbols {
                glyph
            } else {
                "[>]"
            };
            let mut identity = if item.description.is_empty() {
                item.label.clone()
            } else {
                format!("{} \u{b7} {}", item.label, item.description)
            };
            if !item.model.is_empty() {
                let label_len = item.label.len();
                let remainder = identity.split_off(label_len);
                identity.push_str(&format!(" \u{b7} {}{}", item.model, remainder));
            }
            let elapsed = item
                .started_at
                .map(|started_at| started_at.elapsed().as_secs())
                .unwrap_or(0);
            let elapsed = if elapsed >= 60 {
                format!("{}m{}s", elapsed / 60, elapsed % 60)
            } else {
                format!("{elapsed}s")
            };
            let activity = if item.activity.is_empty() {
                "analyzing task"
            } else {
                item.activity.as_str()
            };
            let content = format!("{} \u{b7} {activity}", scrub_controls(&identity));
            let glyph_width = crate::width::display_width(glyph);
            let content_width = rule_width.saturating_sub(2 + glyph_width + 1);
            let fitted =
                format_subtask_progress(&content, &elapsed, item.output_tokens, content_width);
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", &CellStyle::default());
            push_str_cells(&mut row, glyph, &self.style_for(Role::Brand));
            push_str_cells(&mut row, " ", &CellStyle::default());
            push_str_cells(&mut row, &fitted, &self.style_for(Role::Secondary));
            rows.push(row);
        }
        if needs_summary && rows.len() < cap {
            let mut parts = Vec::new();
            let hidden_running = running.len().saturating_sub(visible_running);
            let expands_single_pending = pending.len() == 1 && hidden_running == 0 && failed == 0;
            if hidden_running > 0 {
                parts.push(format!("{hidden_running} running"));
            }
            if expands_single_pending {
                let item = pending[0];
                let mut identity = if item.description.is_empty() {
                    item.label.clone()
                } else {
                    format!("{} \u{b7} {}", item.label, item.description)
                };
                if !item.model.is_empty() {
                    let label_len = item.label.len();
                    let remainder = identity.split_off(label_len);
                    identity.push_str(&format!(" \u{b7} {}{}", item.model, remainder));
                }
                parts.push(format!("{} \u{b7} pending", scrub_controls(&identity)));
            } else if !pending.is_empty() {
                parts.push(format!("{} pending", pending.len()));
            }
            if failed > 0 {
                parts.push(format!("{failed} failed"));
            }
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", &CellStyle::default());
            push_str_cells(
                &mut row,
                &format!(
                    "{} {}",
                    if expands_single_pending && self.caps.unicode_symbols {
                        "\u{25cb}"
                    } else if expands_single_pending {
                        "[ ]"
                    } else if self.caps.unicode_symbols {
                        "\u{2026}"
                    } else {
                        "..."
                    },
                    parts.join(" \u{b7} ")
                ),
                &self.style_for(Role::Muted),
            );
            rows.push(row);
        }
        for row in &mut rows {
            clamp_cell_row(row, rule_width);
        }
        rows
    }

    /// Build the multi-line todo panel: a header row (`Tasks (N done, M open)`)
    /// followed by collapsed rows — `✔ N done` fold, then `☐ #k content` items
    /// (in-progress bold, pending muted), then a `+N more…` fold. Pinned at the top
    /// of the footer. Theme-safe and COLORLESS — hierarchy is by weight. Checkbox
    /// glyphs downgrade to `[ ]`/`[x]` on non-unicode terminals.
    pub(super) fn build_todo_rows(
        &self,
        todo: &crate::render::TodoProgress,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        use jeikcode_capabilities::tools::todo::TodoStatus;
        let unicode = self.caps.unicode_symbols;
        let cap = self.todo_panel_cap();
        let rows = todo_panel_rows(
            &todo.items,
            todo.completed,
            todo.in_progress,
            todo.total,
            cap,
            self.status.todo_scroll,
        );
        let body_budget = cap.saturating_sub(if cap >= 2 { 2 } else { 1 });
        let item_count = todo.items.len();
        let scrollbar = if item_count > body_budget && body_budget > 0 {
            let window = todo_window(
                item_count,
                todo_anchor(&todo.items),
                body_budget,
                self.status.todo_scroll,
            );
            let visible = window.end.saturating_sub(window.start);
            let track_rows = visible + usize::from(window.hidden_below > 0);
            if track_rows > 0 {
                let thumb_len = ((track_rows * visible) / item_count).max(1).min(track_rows);
                let max_start = item_count.saturating_sub(visible);
                let thumb_pos = if max_start > 0 {
                    window.start * (track_rows - thumb_len) / max_start
                } else {
                    0
                };
                Some((track_rows, thumb_pos, thumb_len))
            } else {
                None
            }
        } else {
            None
        };
        let scrollbar_track_style = CellStyle {
            faint: true,
            ..self.style_for(Role::Muted)
        };
        let scrollbar_thumb_style = self.style_bold(Role::Brand);
        // Checkbox glyphs (Tasks-panel style): ☐ open, ✔ done. Emit the ASCII form
        // directly on non-unicode terminals so the cell backstop never has to guess.
        let open_glyph = if unicode { "\u{2610}" } else { "[ ]" };
        // U+25A0 black square (filled) for the in-progress checkbox — the solid
        // fill with brand colour makes the active task stand out from pending's
        // empty outline.
        let filled_glyph = if unicode { "\u{25a0}" } else { "[#]" };
        // U+2713 (light check) not U+2714 (heavy) — the heavy one triggers emoji
        // presentation on many terminals (renders green + width-2, leaking a stray cell).
        let done_glyph = if unicode { "\u{2713}" } else { "[√]" };
        let ellipsis = if unicode { "\u{2026}" } else { "..." };

        let scrollbar_reserve = usize::from(scrollbar.is_some()) * 2;
        // An indented item line: `  <glyph> <content>` (content width-fitted).
        let item_line = |glyph: &str,
                         body: &str,
                         glyph_style: &CellStyle,
                         body_style: &CellStyle|
         -> Vec<Cell> {
            let mut row = Vec::new();
            let gw = crate::width::display_width(glyph);
            let budget = rule_width.saturating_sub(2 + gw + 1 + scrollbar_reserve);
            let fitted = crate::width::truncate_with_ellipsis(&scrub_controls(body), budget);
            push_str_cells(&mut row, "  ", &CellStyle::default());
            push_str_cells(&mut row, glyph, glyph_style);
            push_str_cells(&mut row, " ", &CellStyle::default());
            push_str_cells(&mut row, &fitted, body_style);
            row
        };

        let mut body_row_idx = 0usize;
        rows.into_iter()
            .map(|r| {
                let is_body_row =
                    matches!(r, TodoPanelRow::Item { .. } | TodoPanelRow::More { .. });
                let mut cells = match r {
                    // Blank spacer: empty cell list — paint_footer pads it to width.
                    TodoPanelRow::Spacer => Vec::new(),
                    TodoPanelRow::Header {
                        completed,
                        in_progress,
                        total,
                    } => {
                        // `Tasks` in bold default fg, `(N done, M in progress, K open)` in
                        // detail colour (default fg, no bold) — the label is the anchor,
                        // the counts are subordinate metadata. English regardless of locale.
                        // `open` = pure pending count (total − completed − in_progress).
                        // Previously this included in-progress (total − completed); the
                        // semantic changed when the header grew the `in progress` counter,
                        // so `open` now answers "how many haven't been touched yet".
                        let open = total.saturating_sub(completed + in_progress);
                        let bold = CellStyle {
                            bold: true,
                            ..CellStyle::default()
                        };
                        let detail = self.style_for(Role::Secondary);
                        let mut row = Vec::new();
                        push_str_cells(&mut row, "Tasks ", &bold);
                        push_str_cells(
                            &mut row,
                            &format!("({completed} done, {in_progress} in progress, {open} open)"),
                            &detail,
                        );
                        row
                    }
                    TodoPanelRow::Item {
                        index,
                        status,
                        content,
                    } => {
                        let (glyph, glyph_style, body_style) = match status {
                            // Brand magenta + bold for the filled checkbox; bold default fg for the text.
                            TodoStatus::InProgress => (
                                filled_glyph,
                                CellStyle {
                                    bold: true,
                                    ..self.style_for(Role::Brand)
                                },
                                CellStyle {
                                    bold: true,
                                    ..CellStyle::default()
                                },
                            ),
                            // Completed items are normally folded; render defensively if one slips through.
                            TodoStatus::Completed => {
                                let s = CellStyle {
                                    faint: true,
                                    ..self.style_for(Role::Muted)
                                };
                                (done_glyph, s.clone(), s)
                            }
                            // Pending items use the same colour as tool detail (default fg) so
                            // three states are visually distinct: muted+faint done, bold accent,
                            // plain pending.
                            TodoStatus::Pending => {
                                let s = self.style_for(Role::Secondary);
                                (open_glyph, s.clone(), s)
                            }
                        };
                        item_line(
                            glyph,
                            &format!("#{}  {}", index + 1, content),
                            &glyph_style,
                            &body_style,
                        )
                    }
                    TodoPanelRow::More { hidden } => {
                        // Fold indicator, not a task — no checkbox, just an indented muted+faint note.
                        let style = CellStyle {
                            faint: true,
                            ..self.style_for(Role::Muted)
                        };
                        let mut row = Vec::new();
                        push_str_cells(&mut row, &format!("  +{hidden} more{ellipsis}"), &style);
                        row
                    }
                };
                if let Some((_track_rows, thumb_pos, thumb_len)) = scrollbar {
                    if is_body_row {
                        let on_thumb =
                            body_row_idx >= thumb_pos && body_row_idx < thumb_pos + thumb_len;
                        let glyph = match (unicode, on_thumb) {
                            (true, true) => "█",
                            (true, false) => "│",
                            (false, true) => "#",
                            (false, false) => "|",
                        };
                        let style = if on_thumb {
                            &scrollbar_thumb_style
                        } else {
                            &scrollbar_track_style
                        };
                        let used: usize = cells.iter().map(|c| c.width as usize).sum();
                        let target = rule_width.saturating_sub(1);
                        if used < target {
                            push_str_cells(
                                &mut cells,
                                &" ".repeat(target - used),
                                &CellStyle::default(),
                            );
                        }
                        push_str_cells(&mut cells, glyph, style);
                        body_row_idx += 1;
                    }
                }
                cells
            })
            .collect()
    }

    /// Rows the approval panel occupies — one per option. The compact panel drops
    /// the header/detail/hint: the command is already shown in the `▸ Tool(detail)`
    /// body row above, so the panel is just the selectable choices.
    pub(super) fn approval_panel_row_count(
        &self,
        panel: &crate::render::ApprovalPanelView,
    ) -> usize {
        // 1 header row ("Allow Tool(detail)?") + N option rows + 1 hint row.
        panel.options.len() + 2
    }

    /// Build the compact footer approval panel: numbered selectable options
    /// followed by a muted hint row.
    ///
    /// Layout per option row: `<marker><n>. <label>` padded to `rule_width`.
    ///   - Selected row: `▸ ` + `{n}. ` + label, reverse-highlighted and padded
    ///     with reverse-styled spaces to `rule_width` (full-width, no jump).
    ///   - Unselected: `  ` + `{n}. ` + label in `Role::Secondary`.
    ///
    /// After the option rows: a muted hint row `  ↑↓ select · Enter confirm · Esc cancel`
    /// (localized + glyph-downgraded on non-unicode terminals).
    pub(super) fn build_approval_rows(
        &self,
        panel: &crate::render::ApprovalPanelView,
        rule_width: usize,
        screen_width: usize,
    ) -> Vec<Vec<Cell>> {
        let unicode = self.caps.unicode_symbols;
        let mut out: Vec<Vec<Cell>> = Vec::new();

        // Header row: name what is being approved. The `▸ Tool(detail)` scrollback row
        // can scroll off / be separated by the todo panel, so restate it here. The DETAIL
        // is truncated (not the whole line) so the "Allow Tool(…)?" frame — tool name +
        // closing ")?" — stays visible; a final width-truncate is the hard one-line backstop.
        {
            let tool_w = crate::width::display_width(&panel.tool);
            // Reserve for the localized frame ("Allow " + "(" + ")?") + the 2-col indent.
            let detail_budget = rule_width.saturating_sub(tool_w + 12);
            let detail =
                crate::width::truncate_with_ellipsis(&scrub_controls(&panel.detail), detail_budget);
            let raw = crate::i18n::t(crate::i18n::Msg::ApprovalHeader {
                tool: &panel.tool,
                detail: &detail,
            });
            let header = crate::glyph::downgrade_glyphs(&raw, unicode);
            let header_trunc =
                crate::width::truncate_with_ellipsis(&header, rule_width.saturating_sub(2));
            let style = CellStyle {
                bold: true,
                ..CellStyle::default()
            };
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", &style);
            push_str_cells(&mut row, &header_trunc, &style);
            out.push(row);
        }

        // option rows: `<marker><n>. <label>` (selected: ▸ + reverse padded to screen_width)
        for (i, label) in panel.options.iter().enumerate() {
            let mut row = Vec::new();
            let selected = i == panel.selected;
            let marker = if selected {
                if unicode {
                    "\u{25b8} "
                } else {
                    "> "
                } // ▸
            } else {
                "  "
            };
            // marker is 2 cols; number prefix `{n}. ` is up to 3 cols (e.g. "1. ")
            let num_prefix = format!("{}. ", i + 1);
            let num_prefix_width = crate::width::display_width(&num_prefix);
            let style = if selected {
                CellStyle {
                    reverse: true,
                    ..CellStyle::default()
                }
            } else {
                self.style_for(Role::Secondary)
            };
            let budget = rule_width.saturating_sub(2 + num_prefix_width);
            let lbl = crate::width::truncate_with_ellipsis(&scrub_controls(label), budget);
            push_str_cells(&mut row, marker, &style);
            push_str_cells(&mut row, &num_prefix, &style);
            push_str_cells(&mut row, &lbl, &style);
            // Full-width selected highlight: pad with reverse spaces to screen_width so
            // the entire terminal row is highlighted (no bare-background gap on the right).
            if selected {
                let current_width: usize = row.iter().map(|c| c.width as usize).sum();
                let pad = screen_width.saturating_sub(current_width);
                if pad > 0 {
                    push_str_cells(&mut row, &" ".repeat(pad), &style);
                }
            }
            out.push(row);
        }

        // Hint row: `  <localized hint>` in muted style, glyph-downgraded, truncated.
        let hint_raw = crate::i18n::t(crate::i18n::Msg::ApprovalHint);
        let hint = crate::glyph::downgrade_glyphs(&hint_raw, unicode);
        let hint_budget = rule_width.saturating_sub(2);
        let hint_truncated = crate::width::truncate_with_ellipsis(&hint, hint_budget);
        let hint_style = if crate::highlight::theme::is_light_for_render() {
            self.style_for(Role::Muted)
        } else {
            self.style_faint(Role::Muted)
        };
        let mut hint_row = Vec::new();
        push_str_cells(&mut hint_row, "  ", &hint_style);
        push_str_cells(&mut hint_row, &hint_truncated, &hint_style);
        out.push(hint_row);

        out
    }

    /// Keep an oversized question panel usable on short terminals. The active
    /// option stays in a moving window and omitted rows are counted explicitly.
    pub(super) fn fit_user_input_rows(
        &self,
        built: UserInputRows,
        screen_height: usize,
        scroll_offset: isize,
    ) -> Vec<Vec<Cell>> {
        let UserInputRows { rows, active } = built;
        let max_rows = screen_height.saturating_sub(1);
        if max_rows == 0 {
            return Vec::new();
        }
        if rows.len() <= max_rows {
            return rows;
        }

        let hint = rows.last().cloned().unwrap_or_default();
        let content_len = rows.len().saturating_sub(1);
        let active_start = active.start.min(content_len.saturating_sub(1));
        let active_end = active.end.max(active_start + 1).min(content_len);
        if max_rows < 4 {
            let mut compact = vec![rows[active_start].clone()];
            if max_rows > 1 {
                compact.push(hint);
            }
            compact.truncate(max_rows);
            return compact;
        }

        let body_budget = max_rows.saturating_sub(3).max(1);
        let active_len = active_end.saturating_sub(active_start);
        let automatic_start = if active_len >= body_budget {
            active_start
        } else {
            active_start.saturating_sub((body_budget - active_len) / 2)
        }
        .min(content_len.saturating_sub(body_budget));
        let max_start = content_len.saturating_sub(body_budget);
        let mut start = if scroll_offset < 0 {
            automatic_start.saturating_sub(scroll_offset.unsigned_abs())
        } else {
            automatic_start.saturating_add(scroll_offset as usize)
        };
        start = start.min(max_start);
        let end = (start + body_budget).min(content_len);
        let style = self.style_faint(Role::Muted);
        let indicator = |direction: &str, hidden: usize| {
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", &style);
            push_str_cells(
                &mut row,
                &format!("{direction} {hidden} hidden lines · PgUp/PgDn"),
                &style,
            );
            row
        };

        let mut fitted = Vec::with_capacity(max_rows);
        if start > 0 {
            fitted.push(indicator("\u{2191}", start));
        }
        fitted.extend(rows[start..end].iter().cloned());
        if end < content_len {
            fitted.push(indicator("\u{2193}", content_len - end));
        }
        fitted.push(hint);
        fitted
    }

    /// Build the compact footer `request_user_input` panel.
    ///   - Single / Multiple: a header chip, the question, then numbered options
    ///     each with an optional faint description line, and a final inline
    ///     custom-answer row (faint placeholder when empty, typed text + cursor
    ///     indicator when non-empty / active). The cursor row is marked `❯`;
    ///     multiple adds `[x]`/`[ ]` checkboxes; the cursor label is emphasized
    ///     in the orange highlight colour.
    ///   - Text: a single `> {buffer}` input row.
    /// The caller measures returned rows directly because wrapping makes height
    /// dependent on terminal width.
    pub(super) fn build_user_input_rows(
        &self,
        panel: &crate::render::UserInputPanelView,
        rule_width: usize,
        screen_width: usize,
    ) -> UserInputRows {
        use jeikcode_capabilities::tools::request_user_input::UserInputMode;
        let unicode = self.caps.unicode_symbols;
        let mut out: Vec<Vec<Cell>> = Vec::new();
        let mut active = 0..1;

        // A blank spacer row (empty cells).
        let blank_row = |out: &mut Vec<Vec<Cell>>| out.push(Vec::new());
        // Emit display-width wrapped text; terminal autowrap is unreliable in
        // a retained footer and previously made the rest silently disappear.
        let push_line = |out: &mut Vec<Vec<Cell>>, text: &str, style: &CellStyle| {
            let raw = crate::glyph::downgrade_glyphs(text, unicode);
            let safe = scrub_controls(&raw);
            for body in wrap_prompt_text(&safe, rule_width.saturating_sub(2)) {
                let mut row = Vec::new();
                push_str_cells(&mut row, "  ", style);
                push_str_cells(&mut row, &body, style);
                out.push(row);
            }
        };

        match panel.mode {
            UserInputMode::Single | UserInputMode::Multiple => {
                let multiple = matches!(panel.mode, UserInputMode::Multiple);

                // Header CHIP: a short bold label in the orange highlight colour.
                push_line(&mut out, &panel.header, &self.style_bold(Role::Plan));
                blank_row(&mut out);
                // Question line (bold, terminal-default fg).
                push_line(&mut out, &panel.question, &self.style_bold(Role::Secondary));
                blank_row(&mut out);

                // Styles for the option description lines: readable slate-blue
                // `Hint` instead of SGR-2 faint (which goes near-black on dark).
                let desc_style = self.style_for(Role::Hint);

                let other_index = panel.options.len();
                // Emit one navigable option row (label) + optional description.
                // `number` is the 1-based display index; `label`/`desc` its text.
                let emit_option = |out: &mut Vec<Vec<Cell>>,
                                   active: &mut std::ops::Range<usize>,
                                   idx: usize,
                                   number: usize,
                                   label: &str,
                                   desc: Option<&str>,
                                   checked: bool| {
                    let on_cursor = idx == panel.cursor;
                    let option_start = out.len();
                    // Marker: `❯ ` on the cursor row, else two spaces.
                    let marker = if on_cursor {
                        if unicode {
                            "\u{276f} "
                        } else {
                            "> "
                        } // ❯
                    } else {
                        "  "
                    };
                    // Multiple mode prepends a checkbox.
                    let checkbox = if multiple {
                        if checked {
                            "[x] "
                        } else {
                            "[ ] "
                        }
                    } else {
                        ""
                    };
                    let num = format!("{}. ", number);
                    // Label emphasis: cursor row → bold orange (Plan).
                    let label_style = if on_cursor {
                        self.style_bold(Role::Plan)
                    } else {
                        self.style_for(Role::Secondary)
                    };
                    let chrome_style = if on_cursor {
                        self.style_for(Role::Plan)
                    } else {
                        self.style_for(Role::Secondary)
                    };
                    let prefix_width = crate::width::display_width(marker)
                        + crate::width::display_width(checkbox)
                        + crate::width::display_width(&num);
                    let budget = rule_width.saturating_sub(prefix_width);
                    let label_lines = wrap_prompt_text(&scrub_controls(label), budget.max(1));
                    for (line_idx, lbl) in label_lines.iter().enumerate() {
                        let mut row = Vec::new();
                        if line_idx == 0 {
                            push_str_cells(&mut row, marker, &chrome_style);
                            if multiple {
                                push_str_cells(&mut row, checkbox, &chrome_style);
                            }
                            push_str_cells(&mut row, &num, &chrome_style);
                        } else {
                            push_str_cells(&mut row, &" ".repeat(prefix_width), &chrome_style);
                        }
                        push_str_cells(&mut row, lbl, &label_style);
                        out.push(row);
                    }
                    // Description: a faint second line, indented under the label.
                    if let Some(d) = desc {
                        let dtrim = d.trim();
                        if !dtrim.is_empty() {
                            let indent = " ".repeat(prefix_width);
                            let dbudget = rule_width.saturating_sub(prefix_width);
                            let draw = crate::glyph::downgrade_glyphs(dtrim, unicode);
                            for dtext in wrap_prompt_text(&scrub_controls(&draw), dbudget.max(1)) {
                                let mut drow = Vec::new();
                                push_str_cells(&mut drow, &indent, &desc_style);
                                push_str_cells(&mut drow, &dtext, &desc_style);
                                out.push(drow);
                            }
                        }
                    }
                    if on_cursor {
                        *active = option_start..out.len().max(option_start + 1);
                    }
                };

                for (i, (label, desc)) in panel.options.iter().enumerate() {
                    let checked = panel.checked.get(i).copied().unwrap_or(false);
                    emit_option(
                        &mut out,
                        &mut active,
                        i,
                        i + 1,
                        label,
                        desc.as_deref(),
                        checked,
                    );
                }

                // The custom-answer ("Other") row (index = options.len()): a ONE-LINE
                // inline text input. Offered only when `panel.custom` is true — no
                // "Other" label, no subtitle; the cursor indicator and typed text (or
                // faint placeholder) are rendered directly on this row.
                if panel.custom {
                    let custom_start = out.len();
                    let idx = other_index;
                    let number = other_index + 1;
                    let on_cursor = idx == panel.cursor;
                    // Checkbox for the Other row is derived from custom_text, NOT from
                    // checked[other_index], so Enter on Other (a no-op) can never desync it.
                    let other_has_text = !panel.custom_text.trim().is_empty();
                    let marker = if on_cursor {
                        if unicode {
                            "\u{276f} "
                        } else {
                            "> "
                        }
                    } else {
                        "  "
                    };
                    let checkbox = if multiple {
                        if other_has_text {
                            "[x] "
                        } else {
                            "[ ] "
                        }
                    } else {
                        ""
                    };
                    let num = format!("{}. ", number);
                    let chrome_style = if on_cursor {
                        self.style_for(Role::Plan)
                    } else {
                        self.style_for(Role::Secondary)
                    };

                    let prefix_width = crate::width::display_width(marker)
                        + crate::width::display_width(checkbox)
                        + crate::width::display_width(&num);
                    let budget = rule_width.saturating_sub(prefix_width);

                    let mut row = Vec::new();
                    push_str_cells(&mut row, marker, &chrome_style);
                    if multiple {
                        push_str_cells(&mut row, checkbox, &chrome_style);
                    }
                    push_str_cells(&mut row, &num, &chrome_style);

                    if panel.custom_text.trim().is_empty() {
                        // Faint placeholder when no text has been typed yet
                        // (consistent with build_response which trims before checking).
                        let cursor_glyph = if unicode { "\u{258f}" } else { "|" }; // ▏
                        let glyph_width: usize = 1;
                        // Reserve 1 column for the cursor glyph when on cursor.
                        let ph_budget = if on_cursor {
                            budget.saturating_sub(glyph_width)
                        } else {
                            budget
                        };
                        let placeholder = "输入自己的答案\u{2026}"; // 输入自己的答案…
                        let ph = crate::width::truncate_with_ellipsis(
                            &scrub_controls(placeholder),
                            ph_budget,
                        );
                        let ph_style = self.style_faint(Role::Muted);
                        // Caret at the FRONT (the insertion point of an empty field),
                        // with the placeholder trailing as a hint — so typing begins
                        // where the caret sits rather than after the hint text.
                        if on_cursor {
                            push_str_cells(&mut row, cursor_glyph, &chrome_style);
                        }
                        push_str_cells(&mut row, &ph, &ph_style);
                    } else {
                        // Show the typed text.  Append a cursor indicator when
                        // this is the active row.
                        let text_style = if on_cursor {
                            self.style_bold(Role::Plan)
                        } else {
                            self.style_for(Role::Secondary)
                        };
                        // Reserve 1 column for the cursor glyph when on cursor.
                        let text_budget = if on_cursor {
                            budget.saturating_sub(1)
                        } else {
                            budget
                        };
                        let text = crate::width::truncate_with_ellipsis(
                            &scrub_controls(&panel.custom_text),
                            text_budget,
                        );
                        push_str_cells(&mut row, &text, &text_style);
                        if on_cursor {
                            let cursor_glyph = if unicode { "\u{258f}" } else { "|" }; // ▏
                            push_str_cells(&mut row, cursor_glyph, &chrome_style);
                        }
                    }
                    out.push(row);
                    if on_cursor {
                        active = custom_start..out.len();
                    }
                }

                // Multiple mode: a blank spacer, then a navigable Submit row. The
                // Submit index is after the concrete options, plus the Other row when
                // it is offered.
                if multiple {
                    blank_row(&mut out);
                    let submit_index = panel.options.len() + panel.custom as usize;
                    let on_cursor = submit_index == panel.cursor;
                    let marker = if on_cursor {
                        if unicode {
                            "\u{276f} "
                        } else {
                            "> "
                        }
                    } else {
                        "  "
                    };
                    let submit_label = if unicode {
                        "\u{2714} \u{63d0}\u{4ea4}"
                    } else {
                        "+ Submit"
                    };
                    let label_style = if on_cursor {
                        self.style_bold(Role::Plan)
                    } else {
                        self.style_for(Role::Secondary)
                    };
                    let chrome_style = if on_cursor {
                        self.style_for(Role::Plan)
                    } else {
                        self.style_for(Role::Secondary)
                    };
                    let budget = rule_width.saturating_sub(crate::width::display_width(marker));
                    let lbl =
                        crate::width::truncate_with_ellipsis(&scrub_controls(submit_label), budget);
                    let mut row = Vec::new();
                    push_str_cells(&mut row, marker, &chrome_style);
                    push_str_cells(&mut row, &lbl, &label_style);
                    out.push(row);
                    if on_cursor {
                        active = out.len().saturating_sub(1)..out.len();
                    }
                }
            }
            UserInputMode::Text => {
                // Header CHIP + question + a `> {buffer}` input row.
                push_line(&mut out, &panel.header, &self.style_bold(Role::Plan));
                blank_row(&mut out);
                push_line(&mut out, &panel.question, &self.style_bold(Role::Secondary));
                blank_row(&mut out);
                let style = CellStyle {
                    reverse: true,
                    ..CellStyle::default()
                };
                let mut row = Vec::new();
                let budget = rule_width.saturating_sub(2);
                let buf =
                    crate::width::truncate_with_ellipsis(&scrub_controls(&panel.text), budget);
                push_str_cells(&mut row, "> ", &style);
                push_str_cells(&mut row, &buf, &style);
                let current_width: usize = row.iter().map(|c| c.width as usize).sum();
                let pad = screen_width.saturating_sub(current_width);
                if pad > 0 {
                    push_str_cells(&mut row, &" ".repeat(pad), &style);
                }
                out.push(row);
                active = out.len().saturating_sub(1)..out.len();
            }
        }

        // A blank spacer before the hint (single/multiple only — text closes
        // straight into the hint).
        if matches!(panel.mode, UserInputMode::Single | UserInputMode::Multiple) {
            blank_row(&mut out);
        }

        // Hint row: mode-appropriate guidance, muted + glyph-downgraded. N is the
        // number of navigable options INCLUDING the always-appended "Other".
        let n = panel.options.len() + panel.custom as usize;
        let single_hint = format!(
            "\u{2191}\u{2193} move \u{00b7} 1-{n} select \u{00b7} Enter confirm \u{00b7} Esc cancel"
        );
        // Multiple: Enter toggles rows, confirms only on the Submit row.
        let multiple_hint = format!(
            "\u{2191}\u{2193} move \u{00b7} Space toggle \u{00b7} Enter \u{63d0}\u{4ea4}\u{884c}\u{786e}\u{8ba4} \u{00b7} Esc cancel"
        );
        let hint_raw: &str = match panel.mode {
            UserInputMode::Single => &single_hint,
            UserInputMode::Multiple => &multiple_hint,
            UserInputMode::Text => "type answer \u{00b7} Enter confirm \u{00b7} Esc cancel",
        };
        let hint = crate::glyph::downgrade_glyphs(hint_raw, unicode);
        let hint_budget = rule_width.saturating_sub(2);
        let hint_truncated = crate::width::truncate_with_ellipsis(&hint, hint_budget);
        let hint_style = if crate::highlight::theme::is_light_for_render() {
            self.style_for(Role::Muted)
        } else {
            self.style_faint(Role::Muted)
        };
        let mut hint_row = Vec::new();
        push_str_cells(&mut hint_row, "  ", &hint_style);
        push_str_cells(&mut hint_row, &hint_truncated, &hint_style);
        out.push(hint_row);

        UserInputRows { rows: out, active }
    }

    /// Batch-aware wrapper over [`Self::build_user_input_rows`]. A standalone question
    /// (`view.batch` is `None` or `total <= 1`) delegates unchanged (byte-identical).
    /// A multi-question batch prepends a `问题 i/N` navigator (with ✓/○ per-question
    /// markers) and appends a Tab hint, or renders a Submit screen on the Submit stop.
    /// `user_input_panel_view_row_count` MUST equal this length.
    pub(super) fn build_user_input_panel_view(
        &self,
        view: &crate::render::UserInputPanelView,
        rule_width: usize,
        screen_width: usize,
        screen_height: usize,
    ) -> Vec<Vec<Cell>> {
        let meta = match &view.batch {
            Some(m) if m.total > 1 => m,
            _ => {
                let rows = self.build_user_input_rows(view, rule_width, screen_width);
                return self.fit_user_input_rows(rows, screen_height, view.scroll_offset);
            }
        };
        let unicode = self.caps.unicode_symbols;
        let mut out: Vec<Vec<Cell>> = Vec::new();
        let mut active = 0..1;
        let push_line = |out: &mut Vec<Vec<Cell>>, text: &str, style: &CellStyle| {
            let raw = crate::glyph::downgrade_glyphs(text, unicode);
            let body = crate::width::truncate_with_ellipsis(
                &scrub_controls(&raw),
                rule_width.saturating_sub(2),
            );
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ", style);
            push_str_cells(&mut row, &body, style);
            out.push(row);
        };
        let hint_style = if crate::highlight::theme::is_light_for_render() {
            self.style_for(Role::Muted)
        } else {
            self.style_faint(Role::Muted)
        };
        // Navigator: "问题 i/N  ✓ ○ ○" (per-question answered markers).
        let markers: String = (0..meta.total)
            .map(|i| {
                let ans = meta.answered.get(i).copied().unwrap_or(false);
                if unicode {
                    if ans {
                        "\u{2713}"
                    } else {
                        "\u{25cb}"
                    }
                } else if ans {
                    "x"
                } else {
                    "o"
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let nav_idx = if meta.on_submit {
            meta.total
        } else {
            meta.index
        };
        let nav = format!("\u{95ee}\u{9898} {}/{}  {}", nav_idx, meta.total, markers); // 问题
        push_line(&mut out, &nav, &self.style_bold(Role::Plan));
        out.push(Vec::new()); // blank

        if meta.on_submit {
            let answered = meta.answered.iter().filter(|a| **a).count();
            let marker = if unicode {
                "\u{276f} \u{2714} "
            } else {
                "> + "
            }; // ❯ ✔
            let label = if unicode {
                "\u{63d0}\u{4ea4}\u{5168}\u{90e8}"
            } else {
                "Submit all"
            }; // 提交全部
            let submit = format!(
                "{marker}{label} ({answered}/{} \u{5df2}\u{7b54})",
                meta.total
            ); // 已答
            push_line(&mut out, &submit, &self.style_bold(Role::Plan));
            active = out.len().saturating_sub(1)..out.len();
            out.push(Vec::new()); // blank
                                  // Enter 提交 · Tab/Shift+Tab 切换问题 · Esc 放弃
            let hint = "Enter \u{63d0}\u{4ea4} \u{00b7} Tab/Shift+Tab \u{5207}\u{6362}\u{95ee}\u{9898} \u{00b7} Esc \u{653e}\u{5f03}";
            push_line(&mut out, hint, &hint_style);
        } else {
            // The current question's own rows. Drop its trailing hint row — the single
            // hint ("Enter confirm · Esc cancel") is misleading inside a batch (Enter
            // advances; submitting is a separate stop) — and replace it with one accurate
            // batch hint.
            let mut q = self.build_user_input_rows(view, rule_width, screen_width);
            q.rows.pop(); // the per-question hint (always the last row)
            active = (out.len() + q.active.start)..(out.len() + q.active.end);
            out.extend(q.rows);
            // 作答 · Tab/Shift+Tab 切换问题 · 到提交行 Enter 交全部 · Esc 放弃
            let hint = "\u{4f5c}\u{7b54} \u{00b7} Tab/Shift+Tab \u{5207}\u{6362}\u{95ee}\u{9898} \u{00b7} \u{5230}\u{63d0}\u{4ea4}\u{884c} Enter \u{4ea4}\u{5168}\u{90e8} \u{00b7} Esc \u{653e}\u{5f03}";
            push_line(&mut out, hint, &hint_style);
        }
        self.fit_user_input_rows(
            UserInputRows { rows: out, active },
            screen_height,
            if meta.on_submit {
                0
            } else {
                view.scroll_offset
            },
        )
    }

    /// Row count matching [`Self::build_user_input_panel_view`].
    pub(super) fn user_input_panel_view_row_count(
        &self,
        view: &crate::render::UserInputPanelView,
    ) -> usize {
        let screen_width = self.screen.width() as usize;
        let screen_height = self.screen.height() as usize;
        let rule_width = screen_width.saturating_sub(PAD_COL * 2);
        self.build_user_input_panel_view(view, rule_width, screen_width, screen_height)
            .len()
    }

    /// Paint the full footer into `self.screen`, bottom-docked to the viewport
    /// (`footer_top = screen.height - total_rows`). Layout (top to bottom):
    ///
    ///   pending messages / todo|process dock (optional top panels)
    ///   top rule
    ///   middle input lines (N = wrap_with_cursor line count)
    ///   bottom rule
    ///   approval panel (A = approval_rows, compact action bar below the input)
    ///   attachments / menu (M = up to half screen height)
    ///   goal|loop row / status line (if any chrome)
    ///
    /// Cursor parks at `(rules_top + 2 + cursor_row_in_middle,
    /// PAD_COL + 2 + cursor_col_in_row)` — 1-indexed at emit.
    pub(super) fn paint_footer(&mut self) {
        let w = self.screen.width() as usize;
        let h = self.screen.height() as usize;
        if h == 0 || w == 0 {
            return;
        }
        // menu/status keep the PAD_COL margin for visual balance; only
        // the input-box rules and middle row go full-width so the box
        // hugs the screen edges (per user request: remove left/right
        // padding for the input box only).
        let rule_width = w.saturating_sub(PAD_COL * 2);
        let input_rule_width = w;
        // Wrap input + locate cursor in wrapped layout.
        let ghost_active = self.input_buf.is_empty()
            && self
                .status
                .next_prompt_suggestion
                .as_deref()
                .is_some_and(|text| !text.is_empty());
        let safe = if ghost_active {
            scrub_controls(
                self.status
                    .next_prompt_suggestion
                    .as_deref()
                    .unwrap_or_default(),
            )
        } else {
            scrub_controls(&self.input_buf)
        };
        let (lines, cursor_row_in_middle, cursor_col_in_row) =
            self.wrap_composer_text(&safe, self.input_cursor_byte, input_rule_width);

        // Paginate menu using the kind-specific cap.
        let max_menu = self.max_menu_rows(h, 4);
        let menu_kind = self.menu.as_ref().map(|m| m.kind).unwrap_or_default();
        // `/resume` and `/cd` share the plugin manager's 4-row payload header,
        // bordered search box and sticky bottom hint. Their entry heights differ.
        let plugin_like = matches!(
            menu_kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        let (menu_items, selected_in_view, actual_offset) = if let Some(m) = self.menu.as_ref() {
            let len = m.items.len();
            if len == 0 {
                (Vec::<(String, String)>::new(), None, 0)
            } else if matches!(
                menu_kind,
                crate::render::MenuKind::Plugin
                    | crate::render::MenuKind::Marketplace
                    | crate::render::MenuKind::PluginInfo
                    | crate::render::MenuKind::ProviderEndpoints
                    | crate::render::MenuKind::ModelPicker
                    | crate::render::MenuKind::SessionList
                    | crate::render::MenuKind::DirectoryList
            ) {
                let header_h = menu_kind.header_item_count();
                if len < header_h {
                    let sel = if m.selected < len {
                        Some(m.selected)
                    } else {
                        None
                    };
                    (m.items.clone(), sel, 0)
                } else {
                    let has_hint = len > header_h
                        && m.items[len - 1].0.starts_with('—')
                        && m.items[len - 1].0.ends_with('—');
                    let hint_h = if has_hint { 1 } else { 0 };
                    let header_row_h = menu_kind.header_row_count();
                    let budget = max_menu.saturating_sub(header_row_h + hint_h);
                    let mut offset = header_h;
                    let mut end = offset;
                    let mut height_sum = 0;
                    while end < len - hint_h {
                        let item_h = if menu_kind == crate::render::MenuKind::SessionList
                            && end >= 4
                            && end < len - hint_h
                        {
                            Self::session_item_height(end)
                        } else if menu_kind == crate::render::MenuKind::Plugin
                            && end >= 4
                            && end < len - hint_h
                        {
                            self.plugin_item_height(&m.items[end].1, rule_width)
                        } else if menu_kind == crate::render::MenuKind::Marketplace
                            && end >= 2
                            && end < len - hint_h
                        {
                            let orig_idx = end;
                            if orig_idx >= 3 && orig_idx < len - hint_h {
                                if orig_idx % 2 == 0 {
                                    3
                                } else {
                                    1
                                }
                            } else {
                                1
                            }
                        } else {
                            1
                        };
                        if height_sum + item_h > budget {
                            break;
                        }
                        height_sum += item_h;
                        end += 1;
                    }

                    if m.selected >= header_h && m.selected < len - hint_h && m.selected >= end {
                        while offset < len - hint_h && m.selected >= end {
                            crate::trace::pulse(
                                "FOOT",
                                "menu_page_loop",
                                format_args!(
                                    "offset={} end={} selected={} len={}",
                                    offset, end, m.selected, len
                                ),
                            );
                            offset += 1;
                            let mut h_sum = 0;
                            end = offset;
                            while end < len - hint_h {
                                let item_h = if menu_kind == crate::render::MenuKind::SessionList
                                    && end >= 4
                                    && end < len - hint_h
                                {
                                    Self::session_item_height(end)
                                } else if menu_kind == crate::render::MenuKind::Plugin
                                    && end >= 4
                                    && end < len - hint_h
                                {
                                    self.plugin_item_height(&m.items[end].1, rule_width)
                                } else if menu_kind == crate::render::MenuKind::Marketplace
                                    && end >= 2
                                    && end < len - hint_h
                                {
                                    let orig_idx = end;
                                    if orig_idx >= 3 && orig_idx < len - hint_h {
                                        if orig_idx % 2 == 0 {
                                            3
                                        } else {
                                            1
                                        }
                                    } else {
                                        1
                                    }
                                } else {
                                    1
                                };
                                if h_sum + item_h > budget {
                                    break;
                                }
                                h_sum += item_h;
                                end += 1;
                            }
                        }
                    }

                    let mut items = Vec::new();
                    items.extend_from_slice(&m.items[0..header_h]);
                    items.extend_from_slice(&m.items[offset..end]);
                    if has_hint {
                        items.push(m.items[len - 1].clone());
                    }

                    let sel = if m.selected < header_h {
                        Some(m.selected)
                    } else if m.selected >= offset && m.selected < end {
                        Some(header_h + (m.selected - offset))
                    } else {
                        None
                    };
                    (items, sel, offset)
                }
            } else {
                let mut offset = 0;
                let mut height_sum = 0;
                let mut end = 0;
                while end < len {
                    let item_h = if menu_kind == crate::render::MenuKind::Plugin
                        && end >= 2
                        && end < len.saturating_sub(1)
                    {
                        2
                    } else {
                        1
                    };
                    if height_sum + item_h > max_menu {
                        break;
                    }
                    height_sum += item_h;
                    end += 1;
                }

                if m.selected < len && m.selected >= end {
                    while offset < len && m.selected >= end {
                        offset += 1;
                        let mut h_sum = 0;
                        end = offset;
                        while end < len {
                            let item_h = if menu_kind == crate::render::MenuKind::Plugin
                                && end >= 2
                                && end < len.saturating_sub(1)
                            {
                                2
                            } else {
                                1
                            };
                            if h_sum + item_h > max_menu {
                                break;
                            }
                            h_sum += item_h;
                            end += 1;
                        }
                    }
                }

                let items: Vec<(String, String)> = m.items[offset..end].to_vec();
                let sel = if m.selected >= offset && m.selected < end {
                    Some(m.selected - offset)
                } else {
                    None
                };
                (items, sel, offset)
            }
        } else {
            (Vec::new(), None, 0)
        };

        // Spinner moved to body as a live paragraph row — footer no
        // longer reserves a spinner slot. Footer layout:
        //   top_rule / middle... / bot_rule / menu... / status
        let has_hint_at_end = menu_items
            .last()
            .map(|(n, _)| n.starts_with('—') && n.ends_with('—'))
            .unwrap_or(false);
        let menu_rows = if let Some(m) = self.menu.as_ref() {
            let is_sticky = matches!(
                menu_kind,
                crate::render::MenuKind::Plugin
                    | crate::render::MenuKind::Marketplace
                    | crate::render::MenuKind::PluginInfo
                    | crate::render::MenuKind::ProviderEndpoints
                    | crate::render::MenuKind::ModelPicker
                    | crate::render::MenuKind::SessionList
                    | crate::render::MenuKind::DirectoryList
            );
            let mut sum = menu_items
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    let orig_idx = if is_sticky {
                        let header_h = menu_kind.header_item_count();
                        if i < header_h {
                            i
                        } else if has_hint_at_end && i == menu_items.len() - 1 {
                            m.items.len() - 1
                        } else {
                            actual_offset + (i - header_h)
                        }
                    } else {
                        actual_offset + i
                    };
                    if menu_kind == crate::render::MenuKind::Marketplace
                        && orig_idx >= 3
                        && orig_idx < m.items.len().saturating_sub(1)
                    {
                        if orig_idx % 2 == 0 {
                            3
                        } else {
                            1
                        }
                    } else if (plugin_like && orig_idx == 2)
                        || (matches!(
                            menu_kind,
                            crate::render::MenuKind::ProviderEndpoints
                                | crate::render::MenuKind::ModelPicker
                        ) && orig_idx == 1)
                    {
                        3
                    } else if menu_kind == crate::render::MenuKind::SessionList
                        && orig_idx >= 4
                        && orig_idx < m.items.len().saturating_sub(1)
                    {
                        // Session cards are 2 rows (first) / 3 rows (rest, incl.
                        // the leading blank spacer). Metadata uses a single-space
                        // `·` separator, so `plugin_item_height` would wrongly
                        // return 2 here and this reservation would undercount the
                        // footer height — overlapping the goal/status rows onto
                        // the last card.
                        Self::session_item_height(orig_idx)
                    } else if menu_kind == crate::render::MenuKind::Plugin
                        && orig_idx >= 4
                        && orig_idx < m.items.len().saturating_sub(1)
                    {
                        self.plugin_item_height(&m.items[orig_idx].1, rule_width)
                    } else {
                        1
                    }
                })
                .sum::<usize>();
            if has_hint_at_end
                && !matches!(
                    menu_kind,
                    crate::render::MenuKind::ProviderEndpoints
                        | crate::render::MenuKind::ModelPicker
                )
            {
                let prev_is_empty =
                    menu_items.len() > 1 && menu_items[menu_items.len() - 2].0.is_empty();
                if !prev_is_empty {
                    sum += 1;
                }
            }
            sum
        } else {
            0
        };
        // Attachment-preview rows: one `└ [Image #N]` per kept marker,
        // sitting between bot_rule and the menu. The list arrives
        // pre-filtered by `compute_input_attachments` (only markers
        // backed by real bytes survive), so we trust it directly here
        // and don't re-validate against `input_buf`.
        let attachment_rows = self.input_attachments.len();
        let command_output_cells = self.build_command_output_rows();
        let command_output_rows = command_output_cells.len();
        let has_status = !self.status.provider.is_empty()
            || !self.status.model.is_empty()
            || !self.status.cwd.is_empty()
            || self.status.hint.is_some();
        let status_rows = if has_status { 1 } else { 0 };
        // Dedicated goal row: one full-width line above the status row, shown
        // while a `/goal` is active.
        let goal_rows = if self.status.goal.is_some() { 1 } else { 0 };
        // Modal input always wins the scarce interactive footer area. While a
        // Task fan-out is active it owns the expanded top-panel slot and the
        // standing TodoWrite panel collapses completely until Task finishes.
        let approval_rows = self.modal_panel_rows();
        let subtask_rows = if approval_rows == 0 {
            self.status
                .subtasks
                .as_ref()
                .map(|progress| self.subtask_panel_row_count(progress))
                .unwrap_or(0)
        } else {
            0
        };
        let todo_rows = if self.status.subtasks.is_none() {
            self.status
                .todo
                .as_ref()
                .map(|t| self.todo_panel_row_count(t))
                .unwrap_or(0)
        } else {
            0
        };
        let task_rows = if approval_rows == 0 {
            self.status
                .tasks
                .as_ref()
                .map(|view| self.task_panel_row_count(view))
                .unwrap_or(0)
        } else {
            0
        };
        let side_by_side_widths = self.todo_task_side_by_side_widths(rule_width);
        let side_by_side = side_by_side_widths.is_some();
        let todo_task_rows = Self::combined_todo_task_rows(todo_rows, task_rows, side_by_side);
        let pending_message_cells = self.build_pending_message_rows();
        let pending_message_rows = pending_message_cells.len();
        let top_panel_rows = pending_message_rows + todo_task_rows + subtask_rows;
        // Cap the input-box height so a long paste / typed text can't grow the
        // footer past the screen (overflow). The full text stays in input_buf;
        // we render a scrolling window that keeps the cursor row visible. The
        // `[Pasted #N]` folding (insert_paste) already shrinks most big pastes;
        // this is the backstop for the rest (unfolded single-line pastes,
        // sub-threshold pastes, typed text). The goal/loop + todo rows are folded
        // into the status-rows reservation so the input box height accounts for them.
        let max_input_rows = Self::max_input_rows(
            h,
            attachment_rows,
            menu_rows,
            status_rows + goal_rows + top_panel_rows + approval_rows + command_output_rows,
        );
        let (input_view_start, middle_rows, cursor_row_in_middle) =
            Self::window_composer_lines(&lines, cursor_row_in_middle, max_input_rows);
        // When an approval panel is active, we replace the input box with the
        // approval panel (saves 2+ rows) and hide the status row.
        let approval_active = self.approval_active();
        let hide_input_box = matches!(
            menu_kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::Marketplace
                | crate::render::MenuKind::PluginInfo
                | crate::render::MenuKind::ProviderEndpoints
                | crate::render::MenuKind::ModelPicker
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        let is_add_url = hide_input_box
            && menu_kind == crate::render::MenuKind::Marketplace
            && self
                .menu
                .as_ref()
                .and_then(|m| m.items.get(2))
                .map(|(name, _)| name == "Add Marketplace")
                .unwrap_or(false);
        let total_rows = self.footer_total_rows(
            middle_rows,
            command_output_rows,
            attachment_rows,
            menu_rows,
            goal_rows,
            top_panel_rows,
            approval_rows,
            status_rows,
            hide_input_box,
        );
        let pad_style = CellStyle::default();
        // Pin the footer/composer to the bottom edge of the viewport (WebUI
        // bottom-docked composer parity). When the transcript is shorter than
        // the available body area the blank rows sit above the composer
        // instead of leaving an empty rectangle below the status row.
        // `paint_body_into_cells` reserves the same `h - footer_rows` body
        // height, so the top-anchored body and bottom-anchored footer never
        // overlap; when the body overflows, `emit_body_line_inner` promotes
        // rows via bottom-row LFs exactly as before.
        let footer_top = h.saturating_sub(total_rows);

        // `!` shell mode: derived live from the buffer, so the purple treatment
        // arms/reverts with the leading `!` (no persistent mode state).
        let shell = crate::render::input_shell_mode(&self.input_buf);
        // Pre-build every row vector (immutable borrows of self).
        let top_rule = self.build_top_rule_with_context(
            input_rule_width,
            self.status.session_name.as_deref(),
            self.status.history,
            self.status.search.as_ref(),
            shell,
        );
        let middle_cells: Vec<Vec<Cell>> = lines[input_view_start..input_view_start + middle_rows]
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let first = input_view_start + i == 0;
                if ghost_active {
                    self.build_ghost_middle_row(line, first)
                } else {
                    self.build_middle_row(line, first, shell)
                }
            })
            .collect();
        // When the input is scrolled (windowed), show "+N more lines" on the
        // bottom rule so it's visible that content is hidden, not lost.
        let hidden_rows = lines.len() - middle_rows;
        let bot_rule = self.build_input_bot_rule(input_rule_width, hidden_rows, shell);
        let status_clone = self.status.clone();
        let status_cells = if has_status && !hide_input_box {
            Some(self.build_status_row(&status_clone, rule_width, shell))
        } else {
            None
        };
        let goal_cells: Option<Vec<Cell>> = status_clone
            .goal
            .as_ref()
            .map(|g| self.build_goal_row(g, rule_width));
        let subtask_cells: Vec<Vec<Cell>> = if approval_rows == 0 {
            status_clone
                .subtasks
                .as_ref()
                .map(|progress| self.build_subtask_rows(progress, rule_width))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let (todo_cells, task_cells, side_by_side_cells): (
            Vec<Vec<Cell>>,
            Vec<Vec<Cell>>,
            Vec<Vec<Cell>>,
        ) = if let Some((left_width, right_width)) = side_by_side_widths {
            let todo = status_clone
                .todo
                .as_ref()
                .expect("side-by-side layout requires a todo panel");
            let tasks = status_clone
                .tasks
                .as_ref()
                .expect("side-by-side layout requires a task panel");
            (
                Vec::new(),
                Vec::new(),
                self.build_todo_task_side_by_side_rows(todo, tasks, left_width, right_width),
            )
        } else {
            let todo = status_clone
                .todo
                .as_ref()
                .filter(|_| status_clone.subtasks.is_none())
                .map(|t| self.build_todo_rows(t, rule_width))
                .unwrap_or_default();
            let tasks = if approval_rows == 0 {
                status_clone
                    .tasks
                    .as_ref()
                    .map(|view| self.build_task_rows(view, rule_width))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            (todo, tasks, Vec::new())
        };
        // Modal panel cells: approval OR user_input OR round_cap_panel (mutually
        // exclusive; approval wins, then user_input, then round_cap_panel).
        // Drawn in the shared `approval_active` slot below.
        let approval_cells: Vec<Vec<Cell>> = if let Some(p) = status_clone.approval.as_ref() {
            self.build_approval_rows(p, rule_width, w)
        } else if let Some(p) = status_clone.user_input.as_ref() {
            self.build_user_input_panel_view(p, rule_width, w, h)
        } else if let Some(p) = status_clone.round_cap_panel.as_ref() {
            self.build_user_input_panel_view(p, rule_width, w, h)
        } else {
            Vec::new()
        };
        let menu_kind = self.menu.as_ref().map(|m| m.kind).unwrap_or_default();
        // `/resume` and `/cd` share the plugin manager's chrome/layout.
        let plugin_like = matches!(
            menu_kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        let mut menu_cells: Vec<Vec<Cell>> = Vec::new();
        let final_len = self.menu.as_ref().map(|m| m.items.len()).unwrap_or(0);
        let is_sticky = matches!(
            menu_kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::Marketplace
                | crate::render::MenuKind::PluginInfo
                | crate::render::MenuKind::ProviderEndpoints
                | crate::render::MenuKind::ModelPicker
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        for (i, (name, desc)) in menu_items.iter().enumerate() {
            let orig_idx = if is_sticky {
                let header_h = menu_kind.header_item_count();
                if i < header_h {
                    i
                } else if has_hint_at_end && i == menu_items.len() - 1 {
                    final_len - 1
                } else {
                    actual_offset + (i - header_h)
                }
            } else {
                actual_offset + i
            };
            let selected = selected_in_view == Some(i);

            if has_hint_at_end && i == menu_items.len() - 1 {
                let prev_is_empty = i > 0 && menu_items[i - 1].0.is_empty();
                if !prev_is_empty
                    && !matches!(
                        menu_kind,
                        crate::render::MenuKind::ProviderEndpoints
                            | crate::render::MenuKind::ModelPicker
                    )
                {
                    // Prepend a blank line BEFORE the bottom hint row!
                    menu_cells.push(Vec::new());
                }
            }

            if menu_kind == crate::render::MenuKind::Marketplace
                && !is_add_url
                && orig_idx >= 3
                && orig_idx < final_len.saturating_sub(1)
            {
                if orig_idx % 2 == 0 {
                    menu_cells
                        .extend(self.build_marketplace_menu_rows(name, desc, selected, rule_width));
                } else {
                    menu_cells.push(Vec::new());
                }
            } else if (plugin_like && orig_idx == 2)
                || (matches!(
                    menu_kind,
                    crate::render::MenuKind::ProviderEndpoints
                        | crate::render::MenuKind::ModelPicker
                ) && orig_idx == 1)
            {
                let is_model_picker = menu_kind == crate::render::MenuKind::ModelPicker;
                let border_style = if selected || is_model_picker {
                    self.style_bold(Role::Brand)
                } else {
                    self.style_for(Role::Muted)
                };
                let pad = CellStyle::default();

                // 1. Top border
                let mut top_border = Vec::with_capacity(rule_width + PAD_COL);
                push_str_cells(&mut top_border, &" ".repeat(PAD_COL), &pad);
                top_border.push(Cell {
                    ch: '╭',
                    style: border_style.clone(),
                    width: 1,
                });
                for _ in 0..(rule_width.saturating_sub(2)) {
                    top_border.push(Cell {
                        ch: '─',
                        style: border_style.clone(),
                        width: 1,
                    });
                }
                if rule_width >= 2 {
                    top_border.push(Cell {
                        ch: '╮',
                        style: border_style.clone(),
                        width: 1,
                    });
                }
                menu_cells.push(top_border);

                // 2. Content row
                let mut content_row = Vec::new();
                push_str_cells(&mut content_row, &" ".repeat(PAD_COL), &pad);
                content_row.push(Cell {
                    ch: '│',
                    style: border_style.clone(),
                    width: 1,
                });
                content_row.push(Cell {
                    ch: ' ',
                    style: CellStyle::default(),
                    width: 1,
                });
                // The `/resume` search box is focusable (Up from the first
                // session lands here): when focused, show the live query plus a
                // cursor caret and drop the placeholder, so the user can see
                // that typing edits THIS field.
                let box_focused = menu_kind == crate::render::MenuKind::DirectoryList
                    || is_model_picker
                    || (selected && menu_kind == crate::render::MenuKind::SessionList)
                    || (selected
                        && menu_kind == crate::render::MenuKind::ProviderEndpoints
                        && orig_idx == 1);
                if name.is_empty() && (!box_focused || is_model_picker) {
                    let muted = self.style_for(Role::Muted);
                    if is_model_picker {
                        content_row.push(Cell {
                            ch: '▏',
                            style: self.session_highlight_style(),
                            width: 1,
                        });
                    }
                    // Locale-aware, menu-neutral: `Plugin` is shared by the plugin
                    // manager AND the provider panel, so the placeholder must not
                    // say "plugins". Both are type-to-filter boxes.
                    let zh = matches!(crate::i18n::current_locale(), crate::i18n::Locale::ZhCn);
                    let placeholder_owned;
                    let placeholder = if is_model_picker {
                        placeholder_owned =
                            crate::i18n::t(crate::i18n::Msg::ModelPickerSearchPlaceholder);
                        placeholder_owned.as_ref()
                    } else if crate::i18n::current_locale() == crate::i18n::Locale::Vi {
                        match menu_kind {
                            crate::render::MenuKind::SessionList => "Tìm phiên…",
                            crate::render::MenuKind::DirectoryList => {
                                "Tìm thư mục đã lưu hoặc nhập đường dẫn…"
                            }
                            _ => "Gõ để lọc…",
                        }
                    } else if menu_kind == crate::render::MenuKind::SessionList {
                        if zh {
                            "搜索会话…"
                        } else {
                            "Search sessions..."
                        }
                    } else if menu_kind == crate::render::MenuKind::DirectoryList {
                        if zh {
                            "搜索历史目录或输入路径…"
                        } else {
                            "Search saved directories or enter a path..."
                        }
                    } else if zh {
                        "输入以筛选…"
                    } else {
                        "Type to filter..."
                    };
                    push_str_cells(&mut content_row, placeholder, &muted);
                } else {
                    push_str_cells(&mut content_row, name, &CellStyle::default());
                    if box_focused {
                        content_row.push(Cell {
                            ch: '▏',
                            style: self.session_highlight_style(),
                            width: 1,
                        });
                    }
                }
                let target_w = rule_width + PAD_COL;
                let mut current_w = 0;
                for cell in &content_row {
                    current_w += cell.width as usize;
                }
                let pad_w = (target_w.saturating_sub(1)).saturating_sub(current_w);
                for _ in 0..pad_w {
                    content_row.push(Cell {
                        ch: ' ',
                        style: CellStyle::default(),
                        width: 1,
                    });
                }
                if content_row.len() < target_w {
                    content_row.push(Cell {
                        ch: '│',
                        style: border_style.clone(),
                        width: 1,
                    });
                } else {
                    content_row[target_w - 1] = Cell {
                        ch: '│',
                        style: border_style.clone(),
                        width: 1,
                    };
                }
                menu_cells.push(content_row);

                // 3. Bottom border
                let mut bot_border = Vec::with_capacity(rule_width + PAD_COL);
                push_str_cells(&mut bot_border, &" ".repeat(PAD_COL), &pad);
                bot_border.push(Cell {
                    ch: '╰',
                    style: border_style.clone(),
                    width: 1,
                });
                for _ in 0..(rule_width.saturating_sub(2)) {
                    bot_border.push(Cell {
                        ch: '─',
                        style: border_style.clone(),
                        width: 1,
                    });
                }
                if rule_width >= 2 {
                    bot_border.push(Cell {
                        ch: '╯',
                        style: border_style.clone(),
                        width: 1,
                    });
                }
                menu_cells.push(bot_border);
            } else if menu_kind == crate::render::MenuKind::SessionList
                && orig_idx >= 4
                && orig_idx < final_len.saturating_sub(1)
            {
                // One blank line of breathing room BEFORE every session except
                // the first, so entries read as separated cards (title+metadata
                // tight together) rather than one dense block. `session_item_height`
                // accounts for this spacer in all three height reservations.
                if orig_idx > crate::modals::session_picker::HEADER_ROWS {
                    menu_cells.push(Vec::new());
                }
                menu_cells.extend(self.build_session_menu_rows(name, desc, selected, rule_width));
            } else if menu_kind == crate::render::MenuKind::Plugin
                && orig_idx >= 4
                && orig_idx < final_len.saturating_sub(1)
            {
                menu_cells.extend(self.build_plugin_menu_rows(name, desc, selected, rule_width));
            } else {
                let row = self.build_menu_row(name, desc, selected, rule_width, menu_kind);
                if is_add_url && i >= 2 && i < final_len.saturating_sub(1) {
                    let border_style = self.style_for(Role::Muted);
                    if i == 2 {
                        let mut top_border = Vec::with_capacity(rule_width);
                        top_border.push(Cell {
                            ch: '╭',
                            style: border_style.clone(),
                            width: 1,
                        });
                        for _ in 0..(rule_width.saturating_sub(2)) {
                            top_border.push(Cell {
                                ch: '─',
                                style: border_style.clone(),
                                width: 1,
                            });
                        }
                        if rule_width >= 2 {
                            top_border.push(Cell {
                                ch: '╮',
                                style: border_style.clone(),
                                width: 1,
                            });
                        }
                        menu_cells.push(top_border);
                    }

                    let mut boxed_row = Vec::with_capacity(rule_width);
                    boxed_row.push(Cell {
                        ch: '│',
                        style: border_style.clone(),
                        width: 1,
                    });
                    let mut content_cells = row.into_iter();
                    if let Some(first) = content_cells.next() {
                        if first.ch != ' ' {
                            boxed_row.push(first);
                        }
                    }
                    for cell in content_cells {
                        boxed_row.push(cell);
                    }
                    let mut current_w = 0;
                    for cell in &boxed_row {
                        current_w += cell.width as usize;
                    }
                    let pad_w = (rule_width.saturating_sub(1)).saturating_sub(current_w);
                    for _ in 0..pad_w {
                        boxed_row.push(Cell {
                            ch: ' ',
                            style: CellStyle::default(),
                            width: 1,
                        });
                    }
                    if boxed_row.len() < rule_width {
                        boxed_row.push(Cell {
                            ch: '│',
                            style: border_style.clone(),
                            width: 1,
                        });
                    } else {
                        boxed_row[rule_width - 1] = Cell {
                            ch: '│',
                            style: border_style.clone(),
                            width: 1,
                        };
                    }
                    menu_cells.push(boxed_row);

                    if i == final_len.saturating_sub(2) {
                        let mut bot_border = Vec::with_capacity(rule_width);
                        bot_border.push(Cell {
                            ch: '╰',
                            style: border_style.clone(),
                            width: 1,
                        });
                        for _ in 0..(rule_width.saturating_sub(2)) {
                            bot_border.push(Cell {
                                ch: '─',
                                style: border_style.clone(),
                                width: 1,
                            });
                        }
                        if rule_width >= 2 {
                            bot_border.push(Cell {
                                ch: '╯',
                                style: border_style,
                                width: 1,
                            });
                        }
                        menu_cells.push(bot_border);
                    }
                } else {
                    menu_cells.push(row);
                }
            }
        }
        // Attachment rows: `  └ [Image #N]` in muted gray, identical
        // visual treatment to the post-submit `UiLine::ImageAttachment`
        // echo. PAD_COL is the leading 2-space indent every body /
        // footer info row uses; the `└` then sits at col 2, aligned
        // with the `[` of `[Image #N]` in the user input above.
        let attachment_cells: Vec<Vec<Cell>> = self
            .input_attachments
            .iter()
            .map(|n| {
                let mut row = Vec::new();
                let pad = CellStyle::default();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
                let muted = self.style_for(Role::Muted);
                push_str_cells(&mut row, &format!("└ [Image #{}]", n), &muted);
                row
            })
            .collect();

        // Mutate screen (now &mut self). Every footer row is padded to
        // screen width before emit so blank cells overwrite any stale
        // body content still showing from earlier frames (see
        // `pad_row_to_width` for full rationale).
        //
        // Pending messages and todo progress sit at the TOP of the footer block,
        // above the input box. Both are transient and never enter scrollback.
        let pending_top = footer_top;
        for (i, row) in pending_message_cells.into_iter().enumerate() {
            let mut padded = row;
            Self::pad_row_to_width(&mut padded, w, CellStyle::default());
            self.screen.draw_row(pending_top + i, 0, &padded);
        }
        let panels_top = pending_top + pending_message_rows;
        if side_by_side {
            for (i, row) in side_by_side_cells.into_iter().enumerate() {
                let mut padded = row;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(panels_top + i, 0, &padded);
            }
        } else {
            for (i, row) in task_cells.into_iter().enumerate() {
                let mut padded = row;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(panels_top + i, 0, &padded);
            }
        }
        let subtask_top = panels_top
            + if side_by_side {
                todo_task_rows
            } else {
                task_rows
            };
        for (i, row) in subtask_cells.into_iter().enumerate() {
            let mut padded = row;
            Self::pad_row_to_width(&mut padded, w, CellStyle::default());
            self.screen.draw_row(subtask_top + i, 0, &padded);
        }
        let todo_top = subtask_top + subtask_rows;
        for (i, tr) in todo_cells.into_iter().enumerate() {
            let mut padded = tr;
            Self::pad_row_to_width(&mut padded, w, CellStyle::default());
            self.screen.draw_row(todo_top + i, 0, &padded);
        }
        let rules_top = footer_top + top_panel_rows;

        if hide_input_box {
            let mut border_rule = Vec::with_capacity(rule_width);
            let border_style = self.style_for(Role::Border);
            for _ in 0..rule_width {
                border_rule.push(Cell {
                    ch: '─',
                    style: border_style.clone(),
                    width: 1,
                });
            }
            Self::pad_row_to_width(&mut border_rule, w, CellStyle::default());
            self.screen.draw_row(rules_top, 0, &border_rule);
        } else {
            let mut top_rule = top_rule;
            Self::pad_row_to_width(&mut top_rule, w, CellStyle::default());
            self.screen.draw_row(rules_top, 0, &top_rule);
        }

        // `post_approval` is the row index immediately after whatever occupies the
        // slot between the top rule and the attachment rows — either the approval
        // panel (when active) or the input box + bot_rule (normal case).
        let post_approval = if approval_active {
            // Approval replaces input box: draw approval rows directly after the
            // top rule (skip middle rows, skip bot_rule, skip status).
            let approval_top = rules_top + 1;
            for (i, ar) in approval_cells.into_iter().enumerate() {
                let mut padded = ar;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(approval_top + i, 0, &padded);
            }
            // Cursor visibility handled by the common suppress_cursor block below.
            rules_top + 1 + approval_rows
        } else if hide_input_box {
            rules_top + 1
        } else {
            // Normal (no approval): draw middle rows then bot_rule.
            for (i, r) in middle_cells.into_iter().enumerate() {
                let mut padded = r;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(rules_top + 1 + i, 0, &padded);
            }

            let bot_rule_row = rules_top + 1 + middle_rows;
            let mut bot_rule = bot_rule;
            Self::pad_row_to_width(&mut bot_rule, w, CellStyle::default());
            self.screen.draw_row(bot_rule_row, 0, &bot_rule);

            // Cursor park — 1-indexed, inside middle row at the input cell.
            // Input row is flush-left (no PAD_COL); "> " prefix is 2 cols.
            // Symbol-bearing body rows share this col-0 baseline.
            // Middle row lives at `footer_top + 1 + cursor_row_in_middle`
            // (0-indexed); +1 more to convert to the 1-indexed form the
            // cursor-set helper expects.
            let cursor_abs_row = (rules_top + 1 + cursor_row_in_middle + 1) as u16;
            let cursor_abs_col = (2 + cursor_col_in_row + 1) as u16;
            self.screen.set_cursor(cursor_abs_row, cursor_abs_col);

            bot_rule_row + 1
        };

        // Shared drawing: command report → attachments → menu → goal|loop → status.
        // (Status row is suppressed when approval is active since eff_status == 0.)
        let command_output_top = post_approval;
        if !approval_active && !hide_input_box {
            for (i, row) in command_output_cells.into_iter().enumerate() {
                let mut padded = row;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(command_output_top + i, 0, &padded);
            }
        }
        let attach_top = post_approval
            + if approval_active || hide_input_box {
                0
            } else {
                command_output_rows
            };
        for (i, r) in attachment_cells.into_iter().enumerate() {
            let mut padded = r;
            Self::pad_row_to_width(&mut padded, w, CellStyle::default());
            self.screen.draw_row(attach_top + i, 0, &padded);
        }

        let menu_top = attach_top + attachment_rows;
        let is_search_box_focused = self.menu.as_ref().is_some_and(|m| {
            m.selected < m.items.len()
                && (menu_kind.search_item_index() == Some(m.selected)
                    || (menu_kind == crate::render::MenuKind::DirectoryList && m.items.len() >= 3)
                    || (menu_kind == crate::render::MenuKind::ModelPicker && m.items.len() >= 2))
        });
        if is_add_url {
            let input_row_idx = menu_cells
                .iter()
                .position(|row| {
                    let text: String = row.iter().map(|c| c.ch).collect();
                    text.contains("❯ ")
                })
                .unwrap_or(11);
            let cursor_abs_row = (menu_top + input_row_idx + 1) as u16;
            let prefix = if self.input_buf.is_char_boundary(self.input_cursor_byte) {
                &self.input_buf[..self.input_cursor_byte]
            } else {
                &self.input_buf
            };
            let prefix_w = crate::width::display_width(prefix);
            let cursor_abs_col = (4 + prefix_w + 1) as u16;
            self.screen.set_cursor(cursor_abs_row, cursor_abs_col);
        } else if is_search_box_focused {
            let compact_search = matches!(
                menu_kind,
                crate::render::MenuKind::ProviderEndpoints | crate::render::MenuKind::ModelPicker
            );
            let cursor_abs_row = (menu_top + if compact_search { 2 } else { 3 } + 1) as u16;
            let query = self
                .menu
                .as_ref()
                .and_then(|m| m.items.get(if compact_search { 1 } else { 2 }))
                .map(|(name, _)| name.clone())
                .unwrap_or_default();
            let query_w = crate::width::display_width(&query);
            let cursor_abs_col = (4 + query_w + 1) as u16;
            self.screen.set_cursor(cursor_abs_row, cursor_abs_col);
        }
        // Invalidate prev_cells for the menu rows so the next render_diff
        // emits explicit patches for EVERY cell (including blank padding at
        // the right edge). Without this, a CJK character from a prior frame's
        // skill description whose display cells transition to ASCII spaces can
        // leave the right-half of its glyph visible on some terminals (iTerm2
        // per-cell patch coalescing). `pad_row_to_width` on the individual row
        // already fills the buffer with blanks from content-end to screen edge,
        // but the diff/serialize mechanism may not fully overwrite the right
        // half of a 2-cell-wide glyph because the continuation cell at (c+1)
        // is compared against the new (non-continuation) blank cell — the patch
        // IS generated, yet the physical glyph remnant survives on iTerm2.
        // Sentinel prev forces every column through the diff, blanks included.
        self.screen.invalidate_rows_from(menu_top);
        for (i, r) in menu_cells.into_iter().enumerate() {
            let mut padded = r;
            Self::pad_row_to_width(&mut padded, w, pad_style.clone());
            self.screen.draw_row(menu_top + i, 0, &padded);
        }
        // Stack below the input box: `· menu / goal|loop / status ·`
        // (the todo panel is drawn at the TOP of the footer, above the rules).
        let goal_top = menu_top + menu_rows;
        if let Some(gr) = goal_cells {
            let mut padded = gr;
            Self::pad_row_to_width(&mut padded, w, CellStyle::default());
            self.screen.draw_row(goal_top, 0, &padded);
        }
        // Status row hidden when approval is active (eff_status == 0, no draw).
        if !approval_active {
            if let Some(st) = status_cells {
                let mut padded = st;
                Self::pad_row_to_width(&mut padded, w, CellStyle::default());
                self.screen.draw_row(goal_top + goal_rows, 0, &padded);
            }
        }
        // Hide the terminal cursor ONLY while an inflight-tool row is
        // animating. `render_inflight_tool`'s in-place path writes raw
        // cursor-position bytes via `self.out.write_all` to overwrite each
        // row, leaving the terminal cursor at end-of-row. `paint_footer`
        // repositions the cell-model cursor to the input box but
        // `set_cursor_visible(true)` keeps the terminal blinking — so for
        // every 5ms paint window before the next CUP lands, the user saw
        // two carets. `inflight_tool.is_none()` flips back as soon as
        // the call commits, so the cursor reappears at the input box on
        // the very next 5ms paint tick.
        //
        // The live spinner is NOT a reason to hide the input cursor: the
        // spinner lives in the BODY now (not the footer), and the input
        // box stays editable during streaming (type-ahead message queue),
        // so hiding the caret would leave the user typing blind — the
        // "no cursor while replying" bug.
        //
        // When approval is active or a plugin modal without text input is open,
        // hide the caret (user navigates with ↑↓/Enter/Tab).
        // TUI-local long-running commands (e.g. `/init`) keep the UI in Idle
        // with an editable composer, so their inflight strip must not hide the
        // input caret the way an agent turn's tool strip does.
        let inflight_hides_cursor = self
            .inflight_tool
            .as_ref()
            .is_some_and(|(id, _, _)| id != crate::render::LOCAL_RUN_CALL_ID);
        let suppress_cursor = inflight_hides_cursor
            || approval_active
            || self.diff_overlay_active
            || (hide_input_box && !is_add_url && !is_search_box_focused);
        self.screen.set_cursor_visible(!suppress_cursor);
    }

    /// Returns `true` when a modal footer panel that REPLACES the input box is
    /// active — the tool-approval panel, the `request_user_input` panel, or the
    /// round-cap checkpoint panel (all mutually exclusive). All hide the input
    /// box + status row and are drawn in the same slot.
    #[inline]
    pub(super) fn approval_active(&self) -> bool {
        self.status.approval.is_some()
            || self.status.user_input.is_some()
            || self.status.round_cap_panel.is_some()
    }

    /// Rows the modal panel (approval OR user_input OR round_cap_panel) occupies
    /// — 0 when none is active. Single source so both `paint_footer` and
    /// `current_footer_rows` agree. Priority: approval > user_input >
    /// round_cap_panel (all mutually exclusive in practice).
    pub(super) fn modal_panel_rows(&self) -> usize {
        if let Some(p) = self.status.approval.as_ref() {
            self.approval_panel_row_count(p)
        } else if let Some(p) = self.status.user_input.as_ref() {
            self.user_input_panel_view_row_count(p)
        } else if let Some(p) = self.status.round_cap_panel.as_ref() {
            self.user_input_panel_view_row_count(p)
        } else {
            0
        }
    }

    /// Single source of truth for the footer height formula so
    /// `paint_footer`'s `total_rows` and `current_footer_rows` can never
    /// drift.  Applies the approval-active suppression (input middle line +
    /// bottom rule + status row are hidden while an approval panel is up)
    /// then sums all the components.
    pub(super) fn footer_total_rows(
        &self,
        middle: usize,
        command_output: usize,
        attachment: usize,
        menu: usize,
        goal: usize,
        todo: usize,
        approval: usize,
        status: usize,
        hide_input_box: bool,
    ) -> usize {
        let approval_active = approval > 0;
        let eff_middle = if approval_active || hide_input_box {
            0
        } else {
            middle
        };
        let eff_bot_rule = if approval_active || hide_input_box {
            0
        } else {
            1
        };
        let eff_status = if approval_active || hide_input_box {
            0
        } else {
            status
        };
        let eff_top_rule = 1;
        eff_top_rule
            + eff_middle
            + eff_bot_rule
            + if approval_active || hide_input_box {
                0
            } else {
                command_output
            }
            + attachment
            + menu
            + goal
            + todo
            + approval
            + eff_status
    }

    /// Footer total height — mirrors the computation inside
    /// `paint_footer` so `paint_body` knows where body_bottom lands.
    pub(super) fn current_footer_rows(&self) -> usize {
        // Mirror paint_footer: input box is full-width (only "> " prefix), with
        // the same JediTerm last-column reserve so the wrapped ROW COUNT here
        // matches the actual render (else body_bottom is off by a row).
        let prefix_and_reserve = if self.caps.jediterm { 3 } else { 2 };
        let text_budget = (self.screen.width() as usize).saturating_sub(prefix_and_reserve);
        let safe = if self.input_buf.is_empty() {
            self.status
                .next_prompt_suggestion
                .as_deref()
                .map(scrub_controls)
                .unwrap_or_default()
        } else {
            scrub_controls(&self.input_buf)
        };
        let middle_rows = if text_budget == 0 {
            1
        } else {
            crate::width::wrap_with_cursor(&safe, text_budget, self.input_cursor_byte)
                .0
                .len()
                .max(1)
        };
        let h = self.screen.height() as usize;
        let menu_rows = self.max_menu_rows(h, 0);
        let has_status = !self.status.provider.is_empty()
            || !self.status.model.is_empty()
            || !self.status.cwd.is_empty()
            || self.status.hint.is_some();
        let status_rows = if has_status { 1 } else { 0 };
        let goal_rows = if self.status.goal.is_some() { 1 } else { 0 };
        let approval_rows = self.modal_panel_rows();
        let subtask_rows = if approval_rows == 0 {
            self.status
                .subtasks
                .as_ref()
                .map(|progress| self.subtask_panel_row_count(progress))
                .unwrap_or(0)
        } else {
            0
        };
        let todo_task_rows = self.todo_task_panel_row_count();
        let pending_message_rows = self.build_pending_message_rows().len();
        let top_panel_rows = pending_message_rows + todo_task_rows + subtask_rows;
        let attachment_rows = self.input_attachments.len();
        let command_output_rows = self.build_command_output_rows().len();
        // Cap the input height (mirrors paint_footer) so a long paste / typed
        // input can't make the footer exceed the screen.
        let capped_middle = middle_rows.min(Self::max_input_rows(
            h,
            attachment_rows,
            menu_rows,
            status_rows + goal_rows + top_panel_rows + approval_rows + command_output_rows,
        ));
        // 1 top rule + middle + 1 bot rule + attachments + menu + goal/loop + todo + approval + status.
        // (Spinner used to reserve a row here but now lives in body as
        // a live paragraph — see `push_or_update_live_spinner`.)
        // Delegates to footer_total_rows so both functions share one formula.
        let menu_kind = self.menu.as_ref().map(|m| m.kind).unwrap_or_default();
        let hide_input_box = matches!(
            menu_kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::Marketplace
                | crate::render::MenuKind::PluginInfo
                | crate::render::MenuKind::ProviderEndpoints
                | crate::render::MenuKind::ModelPicker
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        self.footer_total_rows(
            capped_middle,
            command_output_rows,
            attachment_rows,
            menu_rows,
            goal_rows,
            top_panel_rows,
            approval_rows,
            status_rows,
            hide_input_box,
        )
    }

    /// Max rows the input box may DISPLAY before scrolling internally. Bounds
    /// the footer to leave the rule rows, any attachment/menu/status chrome,
    /// and at least one body row — so the footer never exceeds the screen no
    /// matter how long the input is. Also capped to `MAX_INPUT_ROWS` so a huge
    /// paste can't take the whole screen on tall terminals.
    pub(super) fn max_input_rows(
        h: usize,
        attachment_rows: usize,
        menu_rows: usize,
        status_rows: usize,
    ) -> usize {
        // top rule + bot rule + chrome, plus one reserved body row.
        let reserved = 2 + attachment_rows + menu_rows + status_rows + 1;
        h.saturating_sub(reserved).min(MAX_INPUT_ROWS).max(1)
    }

    /// Build the transient Codex-style pending-message panel shown above the
    /// composer. Messages are single-line previews; full payloads remain in
    /// `UiState::pending_steers`. Bound the panel on short terminals without
    /// falling back to an opaque numeric counter.
    pub(super) fn build_pending_message_rows(&self) -> Vec<Vec<Cell>> {
        if self.status.pending_messages.is_empty() {
            return Vec::new();
        }
        let width = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if width == 0 {
            return Vec::new();
        }
        // Reserve the non-pending footer chrome plus one body row. Cosmetic
        // pending spacers are admitted only from the rows left over here, so
        // they can never push the composer beyond the viewport on a short
        // terminal.
        let h = self.screen.height() as usize;
        let status_rows = usize::from(
            !self.status.provider.is_empty()
                || !self.status.model.is_empty()
                || !self.status.cwd.is_empty()
                || self.status.hint.is_some(),
        );
        let goal_rows = usize::from(self.status.goal.is_some());
        let modal_rows = self.modal_panel_rows();
        let subtask_rows = if modal_rows == 0 {
            self.status
                .subtasks
                .as_ref()
                .map(|progress| self.subtask_panel_row_count(progress))
                .unwrap_or(0)
        } else {
            0
        };
        let todo_task_rows = self.todo_task_panel_row_count();
        let reserved_rows = 1 // input top rule
            + 1 // at least one input row
            + 1 // input bottom rule
            + 1 // at least one body row
            + self.input_attachments.len()
            + self.max_menu_rows(h, 0)
            + status_rows
            + goal_rows
            + todo_task_rows
            + subtask_rows
            + modal_rows
            + self.build_command_output_rows().len();
        let available_rows = h.saturating_sub(reserved_rows);
        // A title and at least one preview are the minimum useful panel. On an
        // extremely short terminal, prefer keeping the composer usable over
        // painting a partial pending panel.
        if available_rows < 2 {
            return Vec::new();
        }

        let max_message_rows = (self.screen.height() as usize / 3).clamp(1, 6);
        let mut content_rows = Vec::with_capacity(max_message_rows + 2);
        let muted = self.style_for(Role::Muted);
        let normal = CellStyle::default();

        let title = crate::width::truncate_with_ellipsis(
            &crate::i18n::t(crate::i18n::Msg::PendingMessagesTitle),
            width.saturating_sub(2),
        );
        let mut header = Vec::new();
        push_str_cells(&mut header, "• ", &muted);
        push_str_cells(&mut header, &title, &muted);
        content_rows.push(header);

        for message in self.status.pending_messages.iter().take(max_message_rows) {
            let preview = scrub_controls(message)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let preview = crate::width::truncate_with_ellipsis(&preview, width.saturating_sub(2));
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ↳ ", &muted);
            push_str_cells(&mut row, &preview, &normal);
            content_rows.push(row);
        }
        if self.status.pending_messages.len() > max_message_rows {
            let mut row = Vec::new();
            push_str_cells(&mut row, "  ↳ …", &muted);
            content_rows.push(row);
        }

        // Todo already owns a leading spacer. When it follows pending messages,
        // that row is the single separator between the panels; adding a pending
        // trailing spacer as well would create the audited double-gap.
        let desired_spacers = if self.status.todo.is_some() { 1 } else { 2 };
        let spacer_rows = if available_rows >= 2 + desired_spacers {
            desired_spacers
        } else {
            0
        };
        let content_budget = available_rows.saturating_sub(spacer_rows).max(2);
        content_rows.truncate(content_budget);

        let mut rows = Vec::with_capacity(content_rows.len() + spacer_rows);
        if spacer_rows > 0 {
            rows.push(Vec::new());
        }
        rows.extend(content_rows);
        if spacer_rows == 2 {
            rows.push(Vec::new());
        }
        rows
    }

    /// Build a transient read-only command report directly below the input
    /// box. These rows are derived from footer state and never enter
    /// `body_lines`, `body_log`, or terminal scrollback.
    pub(super) fn build_command_output_rows(&self) -> Vec<Vec<Cell>> {
        let Some(text) = self.status.command_output.as_deref() else {
            return Vec::new();
        };
        let content_width = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if content_width == 0 {
            return Vec::new();
        }
        // `/usage` reuses the trusted modal rows, including their theme-aware
        // SGR spans. Plain reports such as `/cost` keep the existing faint
        // treatment; styled reports start from the default foreground and
        // drive their own emphasis exactly like the idle modal.
        let has_sgr = text.contains("\x1b[");
        let base_style = if has_sgr {
            CellStyle::default()
        } else {
            self.style_for(Role::Hint)
        };
        let safe = crate::sanitize::scrub_controls_keep_sgr(text);
        let mut rows = Vec::new();
        for physical in safe.lines() {
            for chunk in crate::width::wrap_line_to_width(physical, content_width.max(1)) {
                let mut row = Vec::new();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &CellStyle::default());
                push_str_cells_sgr(&mut row, &chunk, base_style.clone());
                rows.push(row);
            }
        }
        rows
    }

    /// Bottom rule of the input box parameterized by border role. When
    /// `hidden_rows > 0` (the input is scrolled), embed a muted
    /// `+N more lines` hint at the right so the user sees content is hidden.
    pub(super) fn build_input_bot_rule_with_role(
        &self,
        rule_width: usize,
        hidden_rows: usize,
        role: Role,
    ) -> Vec<Cell> {
        let mut row = self.build_rule_row_with_role(rule_width, role);
        if hidden_rows == 0 {
            return row;
        }
        let hint = format!(" +{hidden_rows} more lines ");
        let hint_chars: Vec<char> = hint.chars().collect();
        if hint_chars.len() >= rule_width {
            return row;
        }
        let muted = self.style_for(Role::Muted);
        let start = rule_width - hint_chars.len();
        for (i, ch) in hint_chars.into_iter().enumerate() {
            row[start + i] = Cell {
                ch,
                style: muted.clone(),
                width: 1,
            };
        }
        row
    }

    /// Bottom rule of the input box. When `hidden_rows > 0` (the input is
    /// scrolled), embed a muted `+N more lines` hint at the right so the user
    /// sees the content is hidden (still in `input_buf`), not lost.
    pub(super) fn build_input_bot_rule(
        &self,
        rule_width: usize,
        hidden_rows: usize,
        shell: bool,
    ) -> Vec<Cell> {
        self.build_input_bot_rule_with_role(
            rule_width,
            hidden_rows,
            if shell {
                Role::Shell
            } else {
                Role::InputBorder
            },
        )
    }
}
