impl<W: Write + Send> RetainedRenderer<W> {
    /// Emit an OSC 0 title update. While the TUI owns the terminal we append a
    /// zero-width marker so WebUI's xterm shell can distinguish a live TUI
    /// (wheel should target its panels after a click) from a plain shell
    /// (wheel must keep scrolling xterm scrollback natively).
    fn emit_title(&mut self, title: &str, active: bool) {
        let safe: String = title.chars().filter(|c| !c.is_control()).collect();
        let marker = if active {
            crate::title::TUI_TITLE_MARKER
        } else {
            ""
        };
        let _ = write!(self.out, "\x1b]0;{safe}{marker}\x07");
        let _ = self.out.flush();
    }

    fn push_tool_result_line(
        &mut self,
        success: bool,
        summary: &str,
        diff_stats: Option<(usize, usize)>,
        expanded: bool,
    ) {
        self.mark_message(crate::render::MarkKind::ToolResult);
        self.last_mark_was_assistant = false;
        self.last_block_was_reasoning = false;
        self.flush_assistant_remainder();
        // Defense in depth: if the event loop didn't send
        // ToolCallCommit before this Result (error path /
        // merge collapse), freeze the in-flight row now so
        // the upcoming `⎿ ...` body push doesn't itself become
        // the next animation target on the next spinner tick.
        // Use commit_inflight_tool for proper line wrapping
        // (see method doc).
        self.commit_inflight_tool();
        let muted_hint = self.style_for(Role::Muted);
        let summary_style = muted_hint.clone();
        let continuation_style = self.style_for(Role::Secondary);
        let error_header = self.style_bold(Role::Error);
        let warn_header = self.style_bold(Role::Warning);
        let safe = scrub_controls(summary);
        let is_exit_code_failure = !success && safe.starts_with("[elapsed:");
        let is_timeout = !success
            && (safe.to_ascii_lowercase().contains("timed out")
                || safe.to_ascii_lowercase().contains("timeout"));
        let body_str = if success {
            safe
        } else {
            format!("✗ {}", safe)
        };
        let tool_name_prefix = if success {
            leading_tool_name_prefix(&body_str)
        } else {
            None
        };
        let body_str =
            crate::glyph::downgrade_glyphs(&body_str, self.caps.unicode_symbols).into_owned();
        let row_w = (self.screen.width() as usize).saturating_sub(PAD_COL + 4);
        let prefix_style = muted_hint;
        let mut first_visual = true;
        let leaf = if self.caps.unicode_symbols {
            "  \u{2514} "
        } else {
            "  ` "
        };
        let collapsed = if expanded {
            None
        } else {
            Some(crate::render::diff::collapse_tool_output(
                &body_str,
                3,
                row_w * 3,
            ))
        };
        let preview = collapsed
            .as_ref()
            .map(|c| c.preview.as_str())
            .unwrap_or(body_str.as_str());
        for (line_idx, phys) in preview.split('\n').enumerate() {
            let line_style = if line_idx == 0 {
                if !success {
                    if is_timeout {
                        &error_header
                    } else if is_exit_code_failure {
                        &warn_header
                    } else {
                        &error_header
                    }
                } else {
                    &summary_style
                }
            } else {
                &continuation_style
            };
            for (chunk_idx, chunk) in crate::width::wrap_line_to_width(phys, row_w.max(1))
                .into_iter()
                .enumerate()
            {
                let mut row = Vec::new();
                let prefix = if first_visual { leaf } else { "    " };
                push_str_cells(&mut row, prefix, &prefix_style);
                if line_idx == 0 && chunk_idx == 0 {
                    if let Some((name, rest)) =
                        tool_name_prefix.and_then(|_| leading_tool_name_prefix(&chunk))
                    {
                        let name_style = self.style_bold(Role::ToolName);
                        push_str_cells(&mut row, name, &name_style);
                        push_str_cells(&mut row, rest, line_style);
                    } else {
                        push_str_cells(&mut row, &chunk, line_style);
                    }
                } else {
                    push_str_cells(&mut row, &chunk, line_style);
                }
                if line_idx == 0 && chunk_idx == 0 {
                    if let Some((added, removed)) = diff_stats {
                        push_str_cells(&mut row, " (", &summary_style);
                        push_str_cells(
                            &mut row,
                            &format!("+{added}"),
                            &self.style_for(Role::DiffAdd),
                        );
                        push_str_cells(&mut row, " ", &summary_style);
                        push_str_cells(
                            &mut row,
                            &format!("-{removed}"),
                            &self.style_for(Role::DiffRemove),
                        );
                        push_str_cells(&mut row, ")", &summary_style);
                    }
                }
                self.push_body_row(row);
                first_visual = false;
            }
        }
        if let Some(collapsed) = collapsed.as_ref().filter(|c| c.overflow) {
            let mut row = Vec::new();
            let expand_icon = if self.caps.unicode_symbols {
                "  ▼ "
            } else {
                "  v "
            };
            let remaining = collapsed.total_lines.saturating_sub(3);
            let expand_hint = format!("Click / Enter to expand (+{remaining} lines)");
            push_str_cells(&mut row, expand_icon, &self.style_bold(Role::Accent));
            push_str_cells(&mut row, &expand_hint, &self.style_for(Role::Muted));
            self.push_body_row(row);
        }
    }

    fn push_edit_diff_block(&mut self, entries: &[crate::render::DiffEntry]) {
        use crate::render::DiffKind;
        self.last_block_was_reasoning = false;
        let gutter = crate::render::diff::diff_gutter_width(entries);
        let muted = self.style_for(Role::Muted);
        let add_style = self.style_for(Role::DiffAdd);
        let del_style = self.style_for(Role::DiffRemove);
        let secondary = self.style_for(Role::Secondary);
        let border = self.style_for(Role::Border);
        let unicode = self.caps.unicode_symbols;
        let bar = if unicode { "│ " } else { "| " };
        const MAX_DIFF_DISPLAY: usize = 25;
        let content_total = entries
            .iter()
            .filter(|entry| entry.kind != DiffKind::Separator)
            .count();
        let ellipsis = if unicode { "\u{2026}" } else { "..." };
        // 调用方（单工具结果或 ToolGroupSettle）会在本块正上方输出对应的工具名与 `(+N -N)` 摘要。
        let mut shown = 0usize;
        let screen_w = self.screen.width() as usize;
        for entry in entries {
            if entry.kind == DiffKind::Separator {
                let separator = if unicode {
                    crate::render::diff::diff_row_text(entry, gutter)
                } else {
                    format!("  {:>gutter$} ...", "")
                };
                let mut row = Vec::new();
                push_str_cells(&mut row, bar, &border);
                push_str_cells(&mut row, &separator, &muted);
                self.push_body_row(clip_cells_to_width(&row, screen_w.max(1)));
                continue;
            }
            if shown >= MAX_DIFF_DISPLAY {
                let more = format!("  {ellipsis} +{} more lines", content_total - shown);
                let mut row = Vec::new();
                push_str_cells(&mut row, bar, &border);
                push_str_cells(&mut row, &more, &muted);
                self.push_body_row(clip_cells_to_width(&row, screen_w.max(1)));
                break;
            }
            let style = match entry.kind {
                DiffKind::Add => &add_style,
                DiffKind::Del => &del_style,
                _ => &secondary,
            };
            let body = crate::render::diff::diff_row_text(entry, gutter);
            let mut row = Vec::new();
            push_str_cells(&mut row, bar, &border);
            push_str_cells(&mut row, &scrub_controls(&body), style);
            self.push_body_row(clip_cells_to_width(&row, screen_w.max(1)));
            shown += 1;
        }
    }
}

impl<W: Write + Send> Renderer for RetainedRenderer<W> {
    fn render(&mut self, line: UiLine) {
        // Record permanent body content so a width change can reflow the
        // whole transcript (see `body_log`). No-op for transient variants
        // and while replaying.
        self.log_body_event(&line);
        // Most lines need the 5ms coalesce paint. Live-tail / spinner
        // in-place rewrites park the caret themselves and must NOT
        // dirty — see `render_inflight_tool`.
        let mut coalesce_paint = true;
        match line {
            // ── footer-only variants ──
            UiLine::InputPrompt {
                buf,
                cursor_byte,
                menu,
                status,
                attachments,
            } => {
                if let Some(approval) = status.approval.as_ref() {
                    crate::tuix_trace!(
                        "APV",
                        "stage=render_payload_applied tool={} selected={} options={} cursor_policy=hidden",
                        approval.tool,
                        approval.selected,
                        approval.options.len()
                    );
                }
                // Universal safety net for the hidden-caret bug: reaching the
                // idle input prompt means the turn is over, so no tool can still
                // be in flight. Any termination path that failed to commit it
                // (silent non-Stopped stops, goal timeouts, protocol gaps) would
                // otherwise leave `inflight_tool` Some and `paint_footer`'s
                // `suppress_cursor` keep the caret hidden. No-op when already
                // committed; `InputPrompt` is idle-only (streaming type-ahead
                // renders via `StreamingBox`), so this can never freeze a
                // genuinely-running tool early.
                //
                // Ordered before `clear_live_spinner` defensively: today the two
                // are mutually exclusive (an inflight tool's spinner ticks route
                // through `render_inflight_tool`, which never sets
                // `live_spinner_active`; `ToolCallInFlight` also clears any live
                // spinner first), so `clear_live_spinner` is a no-op while a tool
                // is in flight. Committing first keeps that safe even if a future
                // change lets both be active at once (`clear_live_spinner` pops a
                // single row; a stale strip would then mis-truncate).
                // A TUI-local long-running command (e.g. `/init`) rides the
                // inflight strip while the UI stays in Idle so the composer
                // remains editable. Preserve that strip across idle input
                // repaints instead of freezing it on the first keystroke.
                let preserve_local_run = self
                    .inflight_tool
                    .as_ref()
                    .is_some_and(|(id, _, _)| id == crate::render::LOCAL_RUN_CALL_ID);
                if !preserve_local_run {
                    self.commit_inflight_tool();
                }
                // Returning to idle input: any remaining (non-tool) spinner row
                // served its purpose — clear it so the user sees a clean input
                // prompt, not a stale `⠋ Pondering…` row above the input box.
                self.clear_live_spinner();
                self.input_buf = buf;
                self.input_cursor_byte = cursor_byte;
                self.menu = menu;
                self.status = status;
                self.input_attachments = attachments;
            }
            UiLine::StreamingBox {
                buf,
                cursor_byte,
                frame,
                label,
                status,
                menu,
                attachments,
            } => {
                // Input box / status / menu still belong in the footer.
                self.input_buf = buf;
                self.input_cursor_byte = cursor_byte;
                self.menu = menu;
                self.status = status;
                self.input_attachments = attachments;
                // A Task fan-out has its own fixed footer liveness panel. Do
                // not also paint the generic thinking/tool spinner into the
                // transcript body: competing child updates made that row flash,
                // and the duplicate activity added no information.
                if self.status.subtasks.is_some() && self.inflight_tool.is_none() {
                    self.clear_live_spinner();
                    self.dirty = true;
                    return;
                }
                // Spinner (frame + label) goes into body as a live
                // paragraph header. Each tick replaces the previous
                // wrapped rows via render_inflight_tool so long
                // commands wrap properly (same as committed rows).
                //
                // When a tool call is in flight, the live rows
                // carry the tool-call shape (`<frame> Bash(cmd)`)
                // with the animation driving the icon frame. The
                // spinner label here was built by `format_spinner_label`
                // and carries the ` · 12s · N queued` metadata; pluck
                // that suffix off and forward it to render_inflight_tool
                // so the user gets a time anchor on long bashes.
                if let Some((_id, name, detail)) = self.inflight_tool.clone() {
                    let meta = spinner_meta_suffix(&label);
                    // Footer (input / status) still changed on StreamingBox,
                    // so keep the coalesce paint even when the strip rewrite
                    // itself was in-place.
                    let _ = self.render_inflight_tool(frame, &name, &detail, meta);
                } else {
                    let cells = self.build_spinner_body_row(frame, &label);
                    self.push_or_update_live_spinner(cells);
                }
            }
            UiLine::Spinner { frame, label } => {
                if let Some((_id, name, detail)) = self.inflight_tool.clone() {
                    let meta = spinner_meta_suffix(&label);
                    coalesce_paint = self.render_inflight_tool(frame, &name, &detail, meta);
                } else {
                    let cells = self.build_spinner_body_row(frame, &label);
                    self.push_or_update_live_spinner(cells);
                }
            }
            UiLine::ClearTransient | UiLine::InputCommit => {
                // Submission clears the composer before the permanent user
                // echo is appended. Keeping the old (possibly wrapped)
                // input cached here makes `current_footer_rows()` reserve too
                // many rows during `push_user_message`; the overflow path then
                // promotes the echo's first row into native scrollback, so the
                // viewport appears to contain only its continuation until the
                // user scrolls up. The event loop clears its Buffer immediately
                // after this event, so mirror that state synchronously.
                self.input_buf.clear();
                self.input_cursor_byte = 0;
                self.menu = None;
                self.input_attachments.clear();
                self.dirty = true;
            }

            // ── body: welcome / turn events ──
            UiLine::Welcome { model, working_dir } => {
                let model_scrubbed = scrub_controls(&model);
                let wd_scrubbed = scrub_controls(&working_dir);
                self.push_welcome(&model_scrubbed, &wd_scrubbed);
            }
            UiLine::User(text) => {
                self.push_user_message(&text, &[]);
            }
            UiLine::UserWithAttachments { text, attachments } => {
                self.push_user_message(&text, &attachments);
            }
            UiLine::TurnSeparator { label, duration } => {
                self.last_mark_was_assistant = false;
                self.last_block_was_reasoning = false;
                let w = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
                // The summary label bakes `✓`/`✗`/`↻` from i18n — downgrade on non-unicode
                // terminals (the reported `✗ Stopped` → `□` tofu).
                let label = crate::glyph::downgrade_glyphs(&label, self.caps.unicode_symbols);
                let safe = scrub_controls(&label);
                let duration = duration.map(|d| {
                    let downgraded = crate::glyph::downgrade_glyphs(&d, self.caps.unicode_symbols);
                    scrub_controls(&downgraded)
                });
                let lw = crate::width::display_width(&safe);
                let dw = duration
                    .as_deref()
                    .map(crate::width::display_width)
                    .unwrap_or(0);
                let gap = usize::from(duration.is_some() && !safe.is_empty()) * 3;
                let padded = 1 + dw + gap + lw + 1;
                let remaining = w.saturating_sub(padded);
                let left = remaining / 2;
                let right = remaining - left;
                let mut row = Vec::new();
                let pad = CellStyle::default();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
                // SGR 2 (faint) on the terminal-default fg. This is the
                // quiet "historical" look: the rule and `resumed:` label
                // sit at ~50% intensity so they read as scaffolding, not
                // body text. Previously we used `Role::Muted`, but when
                // MUTED_DARK was widened from SGR 90 → 37 (so tool-batch
                // child rows stay readable on Warp dark), this rule lost
                // its contrast against assistant text. Fix: keep fg at
                // terminal default and only layer SGR 2 on top.
                let rule = self.style_faint(Role::Secondary);
                for _ in 0..left {
                    row.push(Cell {
                        ch: '─',
                        style: rule.clone(),
                        width: 1,
                    });
                }
                push_str_cells(&mut row, " ", &pad);
                if let Some(duration) = duration.as_deref() {
                    let duration_style = self.style_bold(Role::Brand);
                    push_str_cells(&mut row, duration, &duration_style);
                    if !safe.is_empty() {
                        push_str_cells(&mut row, " · ", &rule);
                    }
                }
                if !safe.is_empty() {
                    push_str_cells(&mut row, &safe, &rule);
                }
                push_str_cells(&mut row, " ", &pad);
                for _ in 0..right {
                    row.push(Cell {
                        ch: '─',
                        style: rule.clone(),
                        width: 1,
                    });
                }
                self.push_body_row(Vec::new());
                self.push_body_row(row);
                self.push_body_row(Vec::new());
            }

            // ── body: streaming assistant ──
            UiLine::AssistantText(text) => {
                if !self.last_mark_was_assistant {
                    let prev_mark_kind = self.message_marks.last().map(|m| m.kind);
                    self.mark_message(crate::render::MarkKind::Assistant);
                    self.last_mark_was_assistant = true;
                    if let Some(
                        crate::render::MarkKind::ToolCall | crate::render::MarkKind::ToolResult,
                    ) = prev_mark_kind
                    {
                        self.ensure_blank_separator_before_block();
                    }
                }
                if std::mem::take(&mut self.last_block_was_reasoning) {
                    self.ensure_blank_separator_before_block();
                }
                let safe = scrub_controls(&text);
                self.flush_assistant_lines(&safe);
                // Safety cap: `flush_assistant_lines` only drains up to a `\n`, so a
                // stream that dribbles bytes without ever emitting a newline (a hung
                // keep-alive connection, or a model streaming one enormous single
                // line) would grow `assistant_line_buf` without bound → OOM →
                // `panic = "abort"` (surfaces on Windows as a "stack-based buffer
                // overrun"). Force-flush the partial as a body row once it gets
                // absurdly large. 1 MiB is orders of magnitude beyond any real line,
                // so normal replies never hit this.
                if self.assistant_line_buf.len() > ASSISTANT_LINE_BUF_MAX {
                    self.flush_assistant_remainder();
                }
            }
            UiLine::ReasoningHeader(title) => {
                // Do NOT flush the partial assistant line here: a model can
                // interleave reasoning and body text within one round, and
                // flushing split the in-flight line around the header
                // ("进度检查" | + Thought | "：三条…"). Hard boundaries (tool
                // calls, system-event cards, turn terminals) already flush the
                // remainder before pushing their own row; same-round assistant
                // fragments stay buffered and land as one paragraph after the
                // header.
                //
                // Always exactly one row so live preview refreshes below can
                // rewrite it without wrapping/scrolling the transcript.
                // Clear any transient spinner before measuring the tail, then
                // seat one blank row above the thinking block unless the
                // transcript already ends in a paragraph gap (e.g. user echo).
                self.clear_live_spinner_before_permanent_body();
                if !self.last_block_was_reasoning {
                    self.ensure_blank_separator_before_block();
                }
                let row = self.build_reasoning_header_row(&title);
                self.push_body_row(row);
                self.last_block_was_reasoning = true;
                self.live_reasoning_row = Some(self.body_lines.len().saturating_sub(1));
                // `log_body_event` just appended this ReasoningHeader as the
                // newest log entry (none is logged while replaying).
                self.live_reasoning_log_idx = if self.replaying {
                    None
                } else {
                    self.body_log.len().checked_sub(1)
                };
                self.reasoning_header_emitted = true;
            }
            UiLine::ReasoningPreview(title) => {
                // Live refresh of the collapsed `+ Thought:` row: rewrite the
                // row created by the latest `ReasoningHeader` in place. Never
                // push a body row / never touch `assistant_line_buf`; the next
                // 5ms coalesced flush repaints the changed cells via cell diff.
                let Some(row_idx) = self.live_reasoning_row else {
                    return;
                };
                if row_idx >= self.body_lines.len() {
                    self.live_reasoning_row = None;
                    return;
                }
                let row = self.build_reasoning_header_row(&title);
                if self.body_lines[row_idx] == row {
                    return;
                }
                self.body_lines[row_idx] = row;
                if !self.replaying {
                    if let Some(log_idx) = self.live_reasoning_log_idx {
                        if let Some(UiLine::ReasoningHeader(prev)) = self.body_log.get_mut(log_idx)
                        {
                            *prev = title;
                        }
                    }
                }
            }
            UiLine::ReasoningText(text) => {
                let safe = scrub_controls(&text);
                self.flush_reasoning_lines(&safe);
            }
            UiLine::AssistantLineBreak => {
                self.flush_assistant_remainder();
                self.flush_reasoning_remainder();
            }
            UiLine::TurnComplete => {
                self.flush_assistant_remainder();
                self.flush_reasoning_remainder();
                self.reasoning_header_emitted = false;
                self.last_block_was_reasoning = false;
                // Defense in depth: a turn that ended without a
                // matching ToolCallCommit (interrupted, forced stop,
                // protocol bug) would otherwise leave inflight_tool
                // set and the next user turn's spinner would mistake
                // the stale tool detail for the in-flight payload.
                // Use push_body_prefixed for proper line wrapping.
                self.commit_inflight_tool();
            }
            UiLine::TurnCancelled => {
                self.flush_assistant_remainder();
                self.flush_reasoning_remainder();
                self.reasoning_header_emitted = false;
                self.last_block_was_reasoning = false;
                self.commit_inflight_tool();
                // (cancelled) is a state-change marker — must remain
                // visible. Default fg, not Muted.
                let style = self.style_for(Role::Secondary);
                let label = t(Msg::Cancelled);
                self.push_body_text(&label, &style);
            }

            // ── body: tools & diffs ──
            UiLine::ToolCallInFlight {
                id,
                name,
                detail,
                hint,
            } => {
                // Capture BEFORE the mark mutates the flag (mirrors the static
                // ToolCall arm) so we can add one blank row of breathing room
                // between assistant text/thinking and this tool.
                let prev_was_assistant = self.last_mark_was_assistant;
                let prev_was_reasoning = std::mem::take(&mut self.last_block_was_reasoning);
                self.clear_live_spinner_before_permanent_body();
                self.mark_message(crate::render::MarkKind::ToolCall);
                self.last_mark_was_assistant = false;
                self.flush_assistant_remainder();
                // `prev_was_assistant` implies no in-flight tool to preempt (a
                // preempt means the previous mark was a tool, not assistant), so
                // this blank never lands between the strip and a preempted commit.
                if prev_was_assistant || prev_was_reasoning {
                    self.ensure_blank_separator_before_block();
                }
                // Parallel tool calls are rare but not impossible. If
                // one is already animating, freeze it before starting
                // a new one — single-at-a-time animation is a deliberate
                // simplification (see field doc).
                if self.inflight_tool.is_some() {
                    // Commit the previous tool (freezes it as ▸ in
                    // the body transcript) before starting a new one.
                    self.commit_inflight_tool();
                }
                // The hint (e.g. bash "Press Ctrl+o …") rides INSIDE the
                // inflight strip so the spinner tick / commit erase cover it
                // atomically. Set AFTER the preempt-commit above (which clears
                // `inflight_hint`) so a tool that preempts a still-running one
                // keeps ITS OWN hint, and BEFORE render_inflight_tool so the
                // first paint already includes it.
                self.inflight_hint = hint;
                self.inflight_output.clear();
                self.inflight_icon.clear();
                self.inflight_meta.clear();
                // Use a plausible "still" frame for the initial paint;
                // the next Spinner / StreamingBox tick (within ~80ms)
                // overwrites with the real frame, picking up the
                // animation seamlessly.
                let initial = if self.caps.unicode_symbols {
                    "\u{2819}"
                } else {
                    "*"
                };
                self.inflight_tool = Some((id, name.clone(), detail.clone()));
                // Initial paint — no spinner tick has fired yet so no
                // elapsed-time suffix to forward. The next Spinner /
                // StreamingBox tick (~80ms later) supplies the meta.
                let _ = self.render_inflight_tool(initial, &name, &detail, "");
            }
            UiLine::ToolCallLiveTail { call_id, chunk } => {
                let matches = self
                    .inflight_tool
                    .as_ref()
                    .is_some_and(|(id, _, _)| id == &call_id);
                if !matches {
                    return;
                }
                Self::append_inflight_output(&mut self.inflight_output, &chunk);
                let (id, name, detail) = self.inflight_tool.clone().expect("matched above");
                let _ = id;
                let icon = if self.inflight_icon.is_empty() {
                    if self.caps.unicode_symbols {
                        "\u{2819}".to_string()
                    } else {
                        "*".to_string()
                    }
                } else {
                    self.inflight_icon.clone()
                };
                let meta = self.inflight_meta.clone();
                coalesce_paint = self.render_inflight_tool(&icon, &name, &detail, &meta);
            }
            UiLine::ToolCallCommit { call_id } => {
                // Only commit if the inflight_tool matches the expected call_id,
                // or if no call_id was provided (legacy behavior).
                let should_commit = match (call_id, &self.inflight_tool) {
                    (Some(expected_id), Some((actual_id, _, _))) => &expected_id == actual_id,
                    (None, Some(_)) => true,
                    _ => false,
                };
                if should_commit {
                    self.commit_inflight_tool();
                }
            }
            UiLine::ToolGroupRender {
                batch_id,
                header,
                children,
            } => {
                // Capture BEFORE the mark mutates the flag (mirrors the static
                // ToolCall arm) so we can add one blank row of breathing room
                // between assistant text and this tool batch.
                let prev_was_assistant = self.last_mark_was_assistant;
                let prev_was_reasoning = std::mem::take(&mut self.last_block_was_reasoning);
                self.clear_live_spinner_before_permanent_body();
                // Mark the batch header as a ToolCall anchor — Alt+↑/↓
                // (message-jump) walks `message_marks`; without this
                // the whole "● Running N calls in parallel" header +
                // child rows would be invisible to jump navigation,
                // skipping the entire batch.
                self.mark_message(crate::render::MarkKind::ToolCall);
                self.last_mark_was_assistant = false;
                self.flush_assistant_remainder();
                if prev_was_assistant || prev_was_reasoning {
                    self.ensure_blank_separator_before_block();
                }
                // Push header + N child rows as single-line rows so
                // body_lines indices map 1:1 with terminal positions.
                // push_body_row clears any prior live_group, including
                // ours mid-loop, so we set live_group AFTER the loop.
                //
                // Style:
                // Style:
                // - header: bold, terminal default fg. SGR Color::White
                //   was tried for "亮白" emphasis but on iTerm2's light
                //   preset the terminal maps it to the same shade as
                //   the background — the entire `● Running 3 read
                //   calls in parallel` line went invisible (user
                //   screenshot: child rows visible, header line blank).
                //   Same root cause as the inline-code bright-white→
                //   invisible bug fixed in commit 25e9e41 for markdown
                //   code, but unfixed for batch headers until now.
                //   Switching to Role::Secondary (fg=None = `\x1b[39m`
                //   terminal default) means the row picks up whatever
                //   foreground the user's theme set for regular text
                //   — black on light themes, white-ish on dark themes
                //   — and bold supplies the emphasis on both.
                // - children: muted (high-frequency rows, not anchors)
                // - summary: same fix as header (see Summary arm below)
                let header_style = self.style_bold(Role::ToolBatch);
                let muted = self.style_for(Role::ToolChild);
                let screen_w = self.screen.width();
                let header_row =
                    build_one_row(&header, &header_style, screen_w, self.caps.unicode_symbols);
                self.push_body_row(header_row);
                let header_idx = self.body_lines.len() - 1;

                let mut live_children: Vec<LiveGroupChild> = Vec::with_capacity(children.len());
                for c in &children {
                    let row = self.build_group_child_row(&c.text, &muted);
                    self.push_body_row(row);
                    live_children.push(LiveGroupChild {
                        call_id: c.call_id.clone(),
                        start_idx: self.body_lines.len() - 1,
                        row_count: 1,
                    });
                }
                self.live_group = Some(LiveGroup {
                    batch_id,
                    header_idx,
                    children: live_children,
                });
            }
            UiLine::ToolGroupChildUpdate {
                batch_id,
                call_id,
                new_text,
            } => {
                // CRITICAL: do NOT call flush_assistant_remainder here.
                // It would push pending assistant text via push_body_row,
                // which clears live_group (per the freeze invariant), and
                // the lookup below would silent-return → child never gets
                // its `→ N lines` data. ToolGroupChildUpdate only does a
                // CUP rewrite on an EXISTING body row; it does not create
                // new rows, so there is nothing to flush against. Pending
                // streaming text stays in assistant_line_buf for whoever
                // legitimately pushes a new row next.
                let row_idx = match self.live_group.as_ref() {
                    Some(g) if g.batch_id == batch_id => match g
                        .children
                        .iter()
                        .find(|c| c.call_id == call_id && c.row_count == 1)
                    {
                        Some(c) => c.start_idx,
                        None => return,
                    },
                    _ => return,
                };
                if row_idx < self.scrolled_off {
                    return;
                }

                let muted = self.style_for(Role::ToolChild);
                let new_row = self.build_group_child_row(&new_text, &muted);

                // Update in-memory.
                if let Some(slot) = self.body_lines.get_mut(row_idx) {
                    *slot = new_row.clone();
                }

                // Map the logical row through the active top/bottom anchor. If
                // it has scrolled past the visible body strip into native
                // scrollback, it can't be rewritten in place.
                let Some(target_row) = self.body_row_for_index(row_idx) else {
                    return;
                };
                if self.modal_overlay.is_some() {
                    self.body_screen_synced = false;
                    self.dirty = true;
                    return;
                }
                let seq = format!("\x1b[{};1H\x1b[K", target_row);
                let _ = self.out.write_all(seq.as_bytes());
                let bytes = serialize_row(&new_row);
                let _ = self.out.write_all(&bytes);
                self.park_physical_cursor();
            }
            UiLine::ToolGroupChildSettle {
                batch_id,
                call_id,
                item,
            } => {
                let target_pos = self.live_group.as_ref().and_then(|group| {
                    if group.batch_id != batch_id {
                        return None;
                    }
                    let pos = group.children.iter().position(|c| c.call_id == call_id)?;
                    let last = group.children.last()?;
                    let tail_end = last.start_idx.checked_add(last.row_count)?;
                    let all_visible_from_pos = group.children[pos..].iter().all(|c| {
                        c.start_idx >= self.scrolled_off
                            && c.start_idx.saturating_add(c.row_count) <= self.body_lines.len()
                    });
                    (all_visible_from_pos && tail_end == self.body_lines.len()).then_some(pos)
                });
                if let Some(pos) = target_pos {
                    let mut group = self.live_group.take().expect("checked above");
                    let target_start = group.children[pos].start_idx;
                    let later_siblings: Vec<(String, Vec<Vec<Cell>>)> = group.children[pos + 1..]
                        .iter()
                        .map(|c| {
                            let end = c.start_idx.saturating_add(c.row_count);
                            (c.call_id.clone(), self.body_lines[c.start_idx..end].to_vec())
                        })
                        .collect();
                    if self.modal_overlay.is_none() {
                        if let Some(start_row) = self.body_row_for_index(target_start) {
                            let bottom = self.body_bottom_row();
                            if bottom >= start_row {
                                let mut seq =
                                    String::with_capacity((bottom - start_row + 1) as usize * 8);
                                use std::fmt::Write as _;
                                for row in start_row..=bottom {
                                    let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
                                }
                                let _ = self.out.write_all(seq.as_bytes());
                                self.screen
                                    .invalidate_rows_from(start_row.saturating_sub(1) as usize);
                            }
                        }
                    }
                    self.body_lines.truncate(target_start);
                    self.body_screen_synced = false;
                    self.dirty = true;
                    let muted = self.style_for(Role::ToolChild);
                    let mut expected_len = target_start;
                    if !item.diff_entries.is_empty() {
                        self.push_tool_result_line(
                            item.success,
                            &item.summary,
                            item.diff_stats,
                            false,
                        );
                        self.push_edit_diff_block(&item.diff_entries);
                    } else {
                        let row = self.build_group_child_row(&item.child_text, &muted);
                        self.push_body_row(row);
                    }
                    let new_count = self.body_lines.len().saturating_sub(target_start);
                    expected_len = expected_len.saturating_add(new_count);
                    group.children[pos] = LiveGroupChild {
                        call_id,
                        start_idx: target_start,
                        row_count: new_count,
                    };
                    let mut cursor = self.body_lines.len();
                    for (idx, (sib_id, rows)) in later_siblings.into_iter().enumerate() {
                        let count = rows.len();
                        for row in rows {
                            self.push_body_row(row);
                        }
                        expected_len = expected_len.saturating_add(count);
                        group.children[pos + 1 + idx] = LiveGroupChild {
                            call_id: sib_id,
                            start_idx: cursor,
                            row_count: count,
                        };
                        cursor = self.body_lines.len();
                    }
                    // 若本次重排未触发 MAX_SCROLLBACK_ROWS 头部淘汰，恢复 live_group 供同批其他工具继续独立刷新。
                    if self.body_lines.len() == expected_len {
                        self.live_group = Some(group);
                    }
                } else if !item.diff_entries.is_empty() {
                    // 旧子行已被冻结或滚入原生 scrollback，不抹除历史，补齐标题 + diff 防止无头 diff。
                    self.push_tool_result_line(item.success, &item.summary, item.diff_stats, false);
                    self.push_edit_diff_block(&item.diff_entries);
                }
            }
            UiLine::ToolGroupSettle { batch_id, items } => {
                let can_replace = self.live_group.as_ref().is_some_and(|group| {
                    group.batch_id == batch_id
                        && !group.children.is_empty()
                        && group.children.iter().all(|c| {
                            c.start_idx >= self.scrolled_off
                                && c.start_idx.saturating_add(c.row_count) <= self.body_lines.len()
                        })
                        && group.children.last().is_some_and(|last| {
                            last.start_idx.saturating_add(last.row_count) == self.body_lines.len()
                        })
                });
                if can_replace {
                    let group = self.live_group.take().expect("checked above");
                    let min_child_idx = group.children[0].start_idx;
                    if self.modal_overlay.is_none() {
                        if let Some(start_row) = self.body_row_for_index(min_child_idx) {
                            let bottom = self.body_bottom_row();
                            if bottom >= start_row {
                                let mut seq =
                                    String::with_capacity((bottom - start_row + 1) as usize * 8);
                                use std::fmt::Write as _;
                                for row in start_row..=bottom {
                                    let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
                                }
                                let _ = self.out.write_all(seq.as_bytes());
                                self.screen
                                    .invalidate_rows_from(start_row.saturating_sub(1) as usize);
                            }
                        }
                    }
                    self.body_lines.truncate(min_child_idx);
                    self.body_screen_synced = false;
                    self.dirty = true;
                    let muted = self.style_for(Role::ToolChild);
                    for item in items {
                        if !item.diff_entries.is_empty() {
                            self.push_tool_result_line(
                                item.success,
                                &item.summary,
                                item.diff_stats,
                                false,
                            );
                            self.push_edit_diff_block(&item.diff_entries);
                        } else {
                            let row = self.build_group_child_row(&item.child_text, &muted);
                            self.push_body_row(row);
                        }
                    }
                } else {
                    // 旧子行已被冻结或滚入原生 scrollback 时不抹除历史，
                    // 但仍为每个 diff 块补齐工具名与 (+x -y) 摘要，避免出现无头 diff。
                    for item in items {
                        if !item.diff_entries.is_empty() {
                            self.push_tool_result_line(
                                item.success,
                                &item.summary,
                                item.diff_stats,
                                false,
                            );
                            self.push_edit_diff_block(&item.diff_entries);
                        }
                    }
                }
            }
            UiLine::ToolGroupSummary { text } => {
                // Mark the batch summary as a ToolResult anchor —
                // counterpart to the ToolGroupRender header above, so
                // Alt+↑/↓ can land on the closing line of a parallel
                // batch instead of skipping past the whole group.
                self.mark_message(crate::render::MarkKind::ToolResult);
                self.last_mark_was_assistant = false;
                self.last_block_was_reasoning = false;
                self.flush_assistant_remainder();
                // Terminal default fg, NOT bold — distinguishable from
                // the muted children (which apply faint), but quieter
                // than the bold header. Three-tier emphasis: bold
                // header → plain summary → faint children. Was
                // bold-bright-white before; same iTerm2-light invisible
                // bug as the header (see header_style comment above for
                // the full rationale and screenshot).
                let style = self.style_for(Role::Secondary);
                let row = build_one_row(
                    &text,
                    &style,
                    self.screen.width(),
                    self.caps.unicode_symbols,
                );
                self.push_body_row(row);
            }
            UiLine::ToolCall { name, detail } => {
                // Capture BEFORE the arm mutates `last_mark_was_assistant`.
                // We need the entry-time value to decide whether to insert a
                // leading blank row for breathing room.
                let prev_was_assistant = self.last_mark_was_assistant;
                let prev_was_reasoning = std::mem::take(&mut self.last_block_was_reasoning);
                self.clear_live_spinner_before_permanent_body();
                self.mark_message(crate::render::MarkKind::ToolCall);
                self.last_mark_was_assistant = false;
                self.flush_assistant_remainder();
                // Insert one blank body row between assistant text/thinking and
                // the tool-call header so the block has visual breathing room.
                // Only fires when the previous rendered block was assistant
                // text or reasoning — consecutive tool calls in a chain stay
                // compact (no blank between them).
                if prev_was_assistant || prev_was_reasoning {
                    self.ensure_blank_separator_before_block();
                }
                let bullet_style = self.tool_bullet_style();
                let tool_name_style = self.style_bold(Role::ToolName);
                let detail_style = self.style_for(Role::Secondary);
                let safe_name = scrub_controls(&name);
                let safe_detail = scrub_controls(&detail);

                // Bash command: render `● bash` header then command lines
                // via `format_shell_command` (shell-boundary wrapping, no
                // truncation). The `● Bash` header + `└` gutter already mark it
                // as a shell command, so the command text renders plainly.
                let is_bash = is_shell_display_name(&safe_name);
                if is_bash && !safe_detail.is_empty() {
                    self.push_bash_command_block(&safe_name, &safe_detail);
                } else {
                    let body_str = if safe_detail.is_empty() {
                        safe_name.clone()
                    } else {
                        format!("{}({})", safe_name, safe_detail)
                    };
                    // Safety cap: prevent degenerate bodies (e.g. multi-KB bash
                    // commands) from producing hundreds of terminal lines.
                    let body_str = truncate_body_str(&body_str, 500);
                    // ● (U+25CF, Geometric Shapes block) replaces the
                    // earlier ▸ (U+25B8). ▸ ships in Cascadia Code / SF
                    // Mono but is missing from Consolas / NSimSun /
                    // legacy conhost defaults — Windows users saw the
                    // tool-call row prefixed by `□` tofu (screenshot
                    // bug report). ● has near-universal monospace
                    // coverage, same reason state.tick_spinner picked
                    // half-moons over Braille (state.rs:528-544). Bonus:
                    // unifies the visual anchor with the parallel-batch
                    // header (also ●), matching Claude Code's single-glyph
                    // model for tool-call entries.
                    if safe_detail.is_empty() {
                        self.push_body_prefixed("● ", &bullet_style, &body_str, &tool_name_style);
                    } else {
                        let detail_str = format!("({})", safe_detail);
                        let rows = self.build_mixed_style_rows(
                            "● ",
                            &bullet_style,
                            &safe_name,
                            &tool_name_style,
                            &detail_str,
                            &detail_style,
                            "",
                            &tool_name_style,
                            &body_str,
                        );
                        for row in rows {
                            self.push_body_row(row);
                        }
                    }
                }
            }
            UiLine::ToolResult {
                success,
                summary,
                diff_stats,
                expanded,
            } => {
                self.push_tool_result_line(success, &summary, diff_stats, expanded);
            }
            UiLine::DiffLine { added, text } => {
                self.last_block_was_reasoning = false;
                let style = self.style_for(if added {
                    Role::DiffAdd
                } else {
                    Role::DiffRemove
                });
                let sign = if added { '+' } else { '-' };
                let body = format!("       {} {}", sign, scrub_controls(&text));
                self.push_body_text(&body, &style);
            }
            UiLine::DiffBlock(entries) => {
                use crate::render::DiffKind;
                self.last_block_was_reasoning = false;
                let gutter = crate::render::diff::diff_gutter_width(&entries);
                let unicode = self.caps.unicode_symbols;
                let muted = self.style_for(Role::Muted);
                let add_style = self.style_for(Role::DiffAdd);
                let del_style = self.style_for(Role::DiffRemove);
                let secondary = self.style_for(Role::Secondary);

                // Summary header `+N −M` (codex/opencode style): a glance shows
                // the size of the change without reading every row.
                let adds = entries.iter().filter(|e| e.kind == DiffKind::Add).count();
                let dels = entries.iter().filter(|e| e.kind == DiffKind::Del).count();
                if adds > 0 || dels > 0 {
                    let minus = if unicode { '\u{2212}' } else { '-' };
                    self.push_body_text(&format!("  +{adds} {minus}{dels}"), &muted);
                }

                // Display cap: at most MAX_DIFF_DISPLAY changed/context rows, then
                // a muted `… +N more lines`. The MODEL still gets the full diff —
                // this caps only the scrollback render. Separator/summary rows
                // don't count toward the cap.
                const MAX_DIFF_DISPLAY: usize = 25;
                let content_total = entries
                    .iter()
                    .filter(|e| e.kind != DiffKind::Separator)
                    .count();
                let ellipsis = if unicode { "\u{2026}" } else { "..." };
                let mut shown = 0usize;
                for entry in &entries {
                    if entry.kind == DiffKind::Separator {
                        let sep = if unicode {
                            crate::render::diff::diff_row_text(entry, gutter)
                        } else {
                            format!("  {:>gutter$} ...", "")
                        };
                        self.push_body_text(&sep, &muted);
                        continue;
                    }
                    if shown >= MAX_DIFF_DISPLAY {
                        let more = content_total - shown;
                        self.push_body_text(&format!("  {ellipsis} +{more} more lines"), &muted);
                        break;
                    }
                    let style = match entry.kind {
                        DiffKind::Add => &add_style,
                        DiffKind::Del => &del_style,
                        _ => &secondary,
                    };
                    let body = crate::render::diff::diff_row_text(entry, gutter);
                    self.push_body_text(&scrub_controls(&body), style);
                    shown += 1;
                }
            }
            UiLine::EditDiffBlock(entries) => {
                self.push_edit_diff_block(&entries);
            }

            // ── body: errors / command output ──
            UiLine::Error(msg) => {
                self.last_block_was_reasoning = false;
                // Defense in depth (mirror TurnComplete / TurnCancelled): a turn
                // that errors while a tool is still in flight — gateway 5xx,
                // timeout, rate-limit, empty-response error, a failure mid-tool —
                // must commit it. Otherwise `inflight_tool` stays `Some` and
                // `paint_footer`'s `suppress_cursor` keeps the input caret hidden
                // on EVERY repaint (including while the user types), until `/clear`
                // resets it — the reported "cursor disappears after a while" bug.
                // Commit BEFORE the error line so the frozen `▸` tool row lands
                // above it, matching the transcript order of a normal commit.
                self.flush_assistant_remainder();
                self.commit_inflight_tool();
                let err_style = self.style_for(Role::Error);
                let safe = scrub_controls(&msg);
                let body = t(Msg::ErrorPrefix { msg: &safe });
                self.push_body_text(&body, &err_style);
            }
            UiLine::Warning(msg) => {
                self.last_block_was_reasoning = false;
                // Amber advisory — distinct from Error (red) so users can tell
                // "noticed something" from "turn died". A `⚠` glyph + amber
                // (non-bold) body: visible without the loud bold-yellow full
                // line (matches codex's warning style). Colour is theme-aware
                // (bright yellow is near-invisible on light backgrounds — see
                // `warning_for_current_theme`); the `⚠` downgrades to `!` on
                // non-unicode terminals via the cell-level glyph backstop.
                let warn_style = CellStyle {
                    fg: Some(crate::render::theme::warning_for_current_theme()),
                    ..CellStyle::default()
                };
                let body = format!("⚠ {}", scrub_controls(&msg));
                self.push_body_text(&body, &warn_style);
            }
            UiLine::Muted(msg) => {
                self.last_block_was_reasoning = false;
                // Dim, non-bold informational line — no forced prefix. Use the
                // THEME-AWARE muted role, NOT a hardcoded DarkGrey: DarkGrey is
                // `MUTED_LIGHT` (SGR 90), which on a dark terminal collapses into
                // the background and is illegible — e.g. the rate-limit
                // "限流，Ns 后自动继续…" countdown. `Role::Muted` resolves to
                // SGR 37 (readable light-gray) on dark themes and keeps DarkGrey
                // on light, and it also honours NO_COLOR (no fg SGR).
                let style = self.style_for(Role::Muted);
                self.push_body_text(&scrub_controls(&msg), &style);
            }
            UiLine::CompactionMark(label) => {
                self.last_block_was_reasoning = false;
                // Dim, left-aligned rule marking where compaction folded
                // history. Faint DarkGrey (not bold) so it reads as structure,
                // not an alert — deliberately distinct from Warning's bold
                // yellow. Unified for auto + manual /compact.
                let style = CellStyle {
                    fg: Some(crossterm::style::Color::DarkGrey),
                    ..CellStyle::default()
                };
                let body = crate::render::compaction_rule(
                    &scrub_controls(&label),
                    self.caps.unicode_symbols,
                );
                self.push_body_text(&body, &style);
            }
            UiLine::CommandOutput(text) => {
                self.last_block_was_reasoning = false;
                // If it's a subordinate command output (starts with "  ⎿" or "  └" or "  `" or "  \\"),
                // pop the empty blank separator so it sits flush under the command!
                let is_subordinate = text.starts_with("  ⎿")
                    || text.starts_with("  └")
                    || text.starts_with("  `")
                    || text.starts_with("  \\");
                if is_subordinate && self.body_lines.last().map_or(false, |r| r.is_empty()) {
                    // Capture the erased row BEFORE popping: top-anchored
                    // short bodies shrink from the bottom, so the popped blank
                    // sat one row below the new `body_bottom_row()`.
                    let bottom = self.body_bottom_row();
                    crate::tuix_trace!(
                        "BPOP",
                        "site=command_blank len_before={} n=1 scrolled_off={}",
                        self.body_lines.len(),
                        self.scrolled_off
                    );
                    self.body_lines.pop();
                    if bottom > 0 && self.modal_overlay.is_none() {
                        let seq = format!("\x1b[{};1H\x1b[K", bottom);
                        let _ = self.out.write_all(seq.as_bytes());
                    } else if self.modal_overlay.is_some() {
                        self.body_screen_synced = false;
                        self.dirty = true;
                    }
                    self.skip_body_scroll_count = self.skip_body_scroll_count.saturating_add(1);
                }

                // CommandOutput is trusted internal text — let SGR
                // through the sanitizer so colour / bold / faint
                // attributes survive (e.g. the `/codingplan` red
                // locked-model row). `push_body_text_sgr` parses
                // those escapes into `CellStyle` mutations so the
                // cell pipeline renders the same colours that the
                // plain renderer streams to stdout.
                let safe = crate::sanitize::scrub_controls_keep_sgr(&text);
                self.push_body_text_sgr(&safe);
            }
            UiLine::SystemEventCard { text, tone } => {
                self.last_block_was_reasoning = false;
                self.flush_assistant_remainder();
                let role = match tone {
                    SystemEventTone::Completed => Role::EventCompleted,
                    SystemEventTone::Failed => Role::EventFailed,
                    SystemEventTone::Warning => Role::EventWarning,
                    SystemEventTone::Stopped => Role::EventStopped,
                    SystemEventTone::Pulse => Role::EventPulse,
                    SystemEventTone::Neutral => Role::ProcessMeta,
                };
                let safe = scrub_controls(&text);
                let style = match tone {
                    SystemEventTone::Pulse | SystemEventTone::Neutral => self.style_for(role),
                    _ => self.style_bold(role),
                };
                self.push_body_text(&safe, &style);
            }
            UiLine::ImageAttachment(n) => {
                self.last_block_was_reasoning = false;
                // `└` at col 2, under the `[` of `[Image #N]` in the
                // user-message echo above. push_body_text auto-prefixes
                // PAD_COL (2 spaces), so emitting "└ [Image #N]" lands
                // the glyph at col 2. Muted style — visually
                // subordinate to the user message it's anchoring.
                //
                // Tight grouping: `UiLine::User` already wrote a trailing
                // blank spacer to the terminal (LF + EL at body_bottom)
                // and pushed an empty row to body_lines. To make the
                // attachment sit flush under the user message we have to
                // physically REPLACE that visible blank row, not just
                // pop it from memory — popping body_lines leaves the LF
                // already in scrollback and the gap on screen.
                //
                // Mirror the `clear_live_spinner` pattern (see line
                // ~1167): pop body_lines, EL-erase the row at
                // body_bottom, then arm `skip_body_scroll_count` so the
                // next push_body_row overwrites in-place (no LF) instead
                // of scrolling. After the attachment row, push a fresh
                // trailing blank so the next turn's content still has
                // paragraph separation.
                if self.body_lines.last().map_or(false, |r| r.is_empty()) {
                    // See the subordinate CommandOutput pop: capture the
                    // popped row before top-anchored bodies shrink.
                    let bottom = self.body_bottom_row();
                    crate::tuix_trace!(
                        "BPOP",
                        "site=image_blank len_before={} n=1 scrolled_off={}",
                        self.body_lines.len(),
                        self.scrolled_off
                    );
                    self.body_lines.pop();
                    if bottom > 0 && self.modal_overlay.is_none() {
                        let seq = format!("\x1b[{};1H\x1b[K", bottom);
                        let _ = self.out.write_all(seq.as_bytes());
                    } else if self.modal_overlay.is_some() {
                        self.body_screen_synced = false;
                        self.dirty = true;
                    }
                    self.skip_body_scroll_count = self.skip_body_scroll_count.saturating_add(1);
                }
                let body = format!("└ [Image #{}]", n);
                self.push_body_text(&body, &self.style_for(Role::Muted));
                self.push_body_row(Vec::new());
            }
            UiLine::VisionPreprocessSuccess { msg, model } => {
                self.last_block_was_reasoning = false;
                // `{msg}  ` in default text style; `{model}` in bold only (no
                // colour) so the VL model identity stands out from the notice
                // text without the loud accent hue — the user requested just
                // emphasis, not a themed colour. push_body_prefixed handles the
                // two styles in a single visual line and continues onto wrapped
                // rows with the prefix's display width as continuation pad.
                //
                // Trailing blank: without it the next event's row (e.g.
                // `● Pondering…` spinner or assistant text) butts right
                // up against the success notice — user reported it felt
                // too cramped. The blank lets the success line breathe
                // as its own paragraph.
                let default_style = CellStyle::default();
                let model_style = CellStyle {
                    fg: None,
                    bold: true,
                    reverse: false,
                    faint: false,
                    bg: None,
                };
                let prefix = format!("{msg}  ");
                self.push_body_prefixed(&prefix, &default_style, &model, &model_style);
                self.push_body_row(Vec::new());
            }
            UiLine::DiffPanel {
                title,
                rows,
                footer,
                win_width,
                win_height,
            } => {
                self.modal_overlay = Some(
                    self.build_diff_panel_overlay(&title, &rows, &footer, win_width, win_height),
                );
                self.diff_overlay_active = true;
            }
            UiLine::PtyPanel {
                title,
                rows,
                composer,
                status,
                win_width,
                win_height,
            } => {
                self.modal_overlay = Some(self.build_pty_panel_overlay(
                    &title, &rows, &composer, &status, win_width, win_height,
                ));
                self.diff_overlay_active = true;
            }
            UiLine::ModalOverlayClear => {
                self.modal_overlay = None;
                self.diff_overlay_active = false;
            }
        }
        // Phase 5: widget state updated → mark frame dirty. No
        // paint, no emit. The event loop's 5ms tick (via
        // flush_deferred) will coalesce any further state
        // changes that arrive in the same window into a single
        // paint+emit pass. In-place live-tail / spinner rewrites
        // skip this: they already parked the caret and a follow-up
        // DECSET-2026 paint would wedge the keyboard.
        if coalesce_paint {
            self.dirty = true;
        }
    }

    fn flush(&mut self) {
        let _ = self.out.flush();
    }

    fn discard_local_run_output(&mut self) {
        if self
            .inflight_tool
            .as_ref()
            .is_some_and(|(id, _, _)| id == crate::render::LOCAL_RUN_CALL_ID)
        {
            self.inflight_output.clear();
        }
    }

    fn refresh_welcome_banner(&mut self, model: &str, working_dir: &str) {
        // Body rows are written directly to the terminal during
        // push_body_row — paint_frame only repaints the footer, so a
        // body_lines edit alone doesn't change the bytes already
        // on-screen. To make the new model/working_dir visible we:
        //   1. update the cached banner + splice body_lines, and
        //   2. compute the terminal-row position of each welcome line
        //      that's still in the viewport (anything above viewport
        //      top has already entered native scrollback and is no
        //      longer reachable), then CUP+EL+write each row.
        // Cursor is saved/restored via DECSC/DECRC so the surgical
        // update doesn't disturb whatever the active footer/spinner
        // path expects on its next paint.
        // Preserve the existing chosen_pool_indices so a model/cwd update
        // doesn't re-roll the random tip selection. No banner yet → nothing to
        // refresh.
        let Some((_, _, chosen)) = self.welcome_banner.clone() else {
            return;
        };
        let model_scrubbed = scrub_controls(model);
        let wd_scrubbed = scrub_controls(working_dir);
        self.welcome_banner = Some((model_scrubbed, wd_scrubbed, chosen));
        self.reflow_welcome_prefix();

        if self.welcome_line_count == 0 || self.body_lines.is_empty() {
            return;
        }
        // Map each welcome row through the same top/bottom anchoring as
        // `paint_body_into_cells` — rows before `scrolled_off` already live in
        // native scrollback and cannot be refreshed in place.
        let mut seq: Vec<u8> = Vec::with_capacity(self.welcome_line_count * 64);
        seq.extend_from_slice(b"\x1b7");
        let mut wrote = false;
        for i in 0..self.welcome_line_count.min(self.body_lines.len()) {
            let Some(abs) = self.body_row_for_index(i) else {
                continue;
            };
            use std::io::Write as _;
            let _ = write!(&mut seq, "\x1b[{};1H\x1b[K", abs);
            let bytes = serialize_row(&self.body_lines[i]);
            seq.extend_from_slice(&bytes);
            wrote = true;
        }
        seq.extend_from_slice(b"\x1b8");
        if wrote {
            let _ = self.out.write_all(&seq);
            let _ = self.out.flush();
            // Cells on those rows now hold the new content —
            // invalidate the diff cache so the next frame doesn't
            // decide the row is unchanged based on the stale
            // snapshot.
            self.screen.invalidate();
        }
        self.dirty = true;
    }

    fn shutdown(&mut self) {
        // Disable mouse capture (button-event + SGR coordinates) so the
        // terminal returns to default mouse behavior when jeikcode exits.
        let _ = self.out.write_all(b"\x1b[?1006l\x1b[?1002l");
        if let Some(title) = self.last_title.clone() {
            self.emit_title(&title, false);
        }
        let _ = self.out.flush();
        // Drain any pending frame before exit so the user sees the
        // latest widget state (typically a final prompt or an error
        // line) rather than a frame that dirty-flagged too late.
        if self.dirty {
            self.paint_frame();
            let bytes = self.screen.render_diff();
            let _ = self.out.write_all(&bytes);
            self.dirty = false;
        }
        self.promote_visible_body_to_scrollback();
        // Pop Kitty keyboard enhancement flags pushed at startup.
        // Without this the terminal keeps sending CSI u sequences
        // (e.g. `9;5:3u`) for every keypress after we exit, and
        // the parent shell echoes them as literal gibberish.
        if self.caps.tty {
            let _ = execute!(self.out, PopKeyboardEnhancementFlags);
        }
        // Be defensive: re-enable autowrap, release any DECSTBM, then
        // wipe the visible viewport and home the cursor. Without the
        // wipe, the welcome banner + input box survive as garbage that
        // the shell's new prompt overwrites from the top, leaving the
        // bottom half visible.
        //
        // Per-row CUP+EL instead of `\x1b[2J` for the same reason as
        // `reset()` / `on_resize()` — iTerm2 3.5+ ignores ED under
        // certain states (see `reset()` rationale). EL is row-local
        // and unambiguous. Scrollback is preserved either way.
        //
        // Also force-restore cursor visibility — if we exit while a
        // spinner is hidden (e.g. SIGINT mid-turn), DECTCEM off would
        // persist into the parent shell and break their prompt cursor.
        let _ = self.out.write_all(b"\x1b[?25h\x1b[?7h\x1b[r");
        let h = self.screen.height() as usize;
        let mut seq = String::with_capacity(h * 8 + 8);
        for row in 1..=h {
            use std::fmt::Write;
            let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
        }
        seq.push_str("\x1b[H");
        let _ = self.out.write_all(seq.as_bytes());
        let _ = self.out.flush();
    }

    fn reset(&mut self) {
        if let Some(title) = self.last_title.clone() {
            self.emit_title(&title, true);
        }
        // Terminal-side wipe + full state reset. `body_lines` is
        // also dropped so post-reset the screen truly starts clean
        // (old transcript stays in the terminal's own scrollback).
        //
        // Why per-row CUP+EL instead of `\x1b[2J`: ED behaviour is
        // inconsistent across terminals — iTerm2 3.5+ was reported
        // to leave pre-reset rows visible after `\x1b[2J` (trace
        // shows `Ack Reset` fires and body_lines is cleared, but
        // the old assistant response + Done separator + user echo
        // stayed on screen while the freshly re-rendered welcome
        // sat below them, leaving `/session` to produce a torn
        // layout). ED also interacts badly with DECSTBM on some
        // builds and can promote visible rows to scrollback rather
        // than clearing. EL (`\x1b[K`) is row-local with no scroll
        // or scrollback semantics, so a CUP+EL per row is
        // unambiguous everywhere (same technique used by
        // `on_resize` and `clear_screen`).
        //
        // Release DECSTBM first so EL isn't constrained by any
        // scroll region a child process may have left set.
        let _ = self.out.write_all(b"\x1b[r");
        let h = self.screen.height() as usize;
        let mut seq = String::with_capacity(h * 8 + 8);
        for row in 1..=h {
            use std::fmt::Write;
            let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
        }
        seq.push_str("\x1b[H");
        let _ = self.out.write_all(seq.as_bytes());
        self.screen = Screen::new(self.screen.width(), self.screen.height())
            .with_jediterm(self.caps.jediterm);
        // Rebuilding `screen` dropped any suppression flag — re-apply it so a
        // `reset()` issued INSIDE a `begin_sync()` batch (the `/resume` replay)
        // keeps the next render_diff from emitting a nested DECSET 2026 envelope.
        self.screen.set_sync_suppressed(self.in_sync_batch);
        self.body_lines.clear();
        self.scrolled_off = 0;
        // A replay/reset can run while a modal footer (notably the `/sessions`
        // picker with its `MenuKind::SessionList` menu) owns the old footer.
        // Leaving that transient chrome in place makes
        // `replay_bounded_scrollback()` compute its visible body capacity
        // against a screen-height picker menu (~1 body row), pinning
        // `scrolled_off` near the tail; when the picker closes and the normal
        // input footer returns, the tail is bottom-anchored and the rest of
        // the viewport becomes a giant blank gap until resize/reflow.
        self.menu = None;
        self.input_buf.clear();
        self.input_cursor_byte = 0;
        self.input_attachments.clear();
        self.modal_overlay = None;
        self.diff_overlay_active = false;
        self.inflight_tool = None;
        self.inflight_tool_rows = 0;
        self.inflight_hint = None;
        self.inflight_output.clear();
        self.inflight_icon.clear();
        self.inflight_meta.clear();
        self.live_group = None;
        // Clear stale transient footer panels from the previous session so the
        // replay footer-height calculation matches the normal idle footer.
        self.status.pending_messages.clear();
        self.status.command_output = None;
        self.status.todo = None;
        self.status.todo_scroll = 0;
        self.status.subtasks = None;
        self.status.goal = None;
        self.status.tasks = None;
        self.status.approval = None;
        self.status.user_input = None;
        self.status.round_cap_panel = None;
        self.welcome_line_count = 0;
        // Fresh session (`/clear`, `/session`): forget the cached welcome banner
        // AND the rolled tip selection so the next welcome rolls new tips. (A
        // resize does NOT come through here — it uses reflow_body_to_current_width,
        // which preserves `welcome_tip_indices`.)
        self.welcome_banner = None;
        self.welcome_tip_indices = None;
        self.message_marks.clear();
        self.assistant_line_buf.clear();
        self.reasoning_line_buf.clear();
        self.live_reasoning_row = None;
        self.live_reasoning_log_idx = None;
        self.last_block_was_reasoning = false;
        self.md_state.reset();
        self.user_input_tail_compacted = false;
        self.force_continuous_body_projection = false;
        self.force_physical_body_emit = false;
        self.body_screen_synced = true;
        self.last_painted_footer_rows = 0;
        // Drop the reflow log too: the body it described is gone, so a
        // later resize must not replay it. The `/resume` / `/clear`
        // re-render that typically follows repopulates it via `render()`.
        self.body_log.clear();
        self.body_log_truncated = false;
        let _ = self.out.flush();
        // Force cold-start CUP+EL on next paint to wipe pre-reset stdout writes.
        self.screen.invalidate();
    }

    fn begin_sync(&mut self) {
        // Open ONE outer DECSET 2026 envelope around a whole upcoming burst
        // — specifically the `/resume` replay, which blanks the screen
        // (`reset()`) and then re-emits the entire transcript line-by-line
        // via direct stdout writes that LF-scroll history into native
        // scrollback. Without this, the blank flushes unwrapped and every
        // re-emitted row paints unsynchronized, so the user sees the screen
        // blank and the history visibly re-scroll (the reported flicker).
        // Inside the envelope, suppress per-frame `render_diff` envelopes
        // (`sync_suppressed`) so a nested ESU can't end the batch early.
        // Idempotent: a second begin keeps the single open envelope.
        if self.in_sync_batch {
            return;
        }
        self.in_sync_batch = true;
        self.screen.set_sync_suppressed(true);
        let _ = self.out.write_all(b"\x1b[?2026h");
        let _ = self.out.flush();
    }

    fn end_sync(&mut self) {
        if !self.in_sync_batch {
            return;
        }
        // Land the final frame (settled footer) INSIDE the still-open
        // envelope so nothing paints after it closes — suppression is still
        // on here, so this render_diff emits no nested envelope of its own.
        self.flush_deferred();
        self.in_sync_batch = false;
        self.screen.set_sync_suppressed(false);
        // Close the envelope: capable hosts now paint the whole burst as one
        // atomic update. Hosts that ignore DECSET 2026 (Terminal.app, older
        // SSH) saw the writes immediately — no worse than before.
        let _ = self.out.write_all(b"\x1b[?2026l");
        let _ = self.out.flush();
    }

    fn begin_initial_history_replay(&mut self) {
        self.initial_history_replay_active = self.history_replay_max_rows.is_some();
    }

    fn end_initial_history_replay(&mut self) {
        if !std::mem::take(&mut self.initial_history_replay_active) {
            return;
        }
        let Some(max_rows) = self.history_replay_max_rows else {
            return;
        };
        self.replay_bounded_scrollback(max_rows);
    }

    fn set_history_replay_max_rows(&mut self, max_rows: Option<usize>) {
        self.history_replay_max_rows = max_rows.filter(|rows| *rows > 0);
    }

    fn set_suppress_auto_copy(&mut self, suppress: bool) {
        self.suppress_auto_copy = suppress;
    }

    fn set_auto_copy_enabled(&mut self, enabled: bool) {
        self.auto_copy_enabled = enabled;
    }

    fn set_title(&mut self, title: String) {
        let safe: String = title.chars().filter(|c| !c.is_control()).collect();
        self.last_title = Some(safe.clone());
        self.emit_title(&safe, true);
    }

    fn clear_screen(&mut self) {
        // Same as reset for retained mode — Screen IS our model, so
        // wiping the terminal requires wiping the model too. The
        // old AnsiRenderer had a distinction because its cache was
        // a leaky abstraction; retained mode closes that hole.
        self.reset();
    }

    fn suspend_for_external(&mut self) {
        crate::tuix_trace!("FOC", "stage=external_suspend_begin owner=renderer");
        #[cfg(unix)]
        crate::signal_restore::trace_tty("external_suspend_before");
        // Disable mouse capture so the external child process (OAuth browser,
        // shell prompt, etc.) runs with a clean terminal state. Disable order:
        // SGR first, then button-event. Mouse mode must be off before
        // raw_mode is disabled, so the child process sees the terminal with
        // mouse disabled.
        let _ = self.out.write_all(b"\x1b[?1006l\x1b[?1002l");
        if let Some(title) = self.last_title.clone() {
            self.emit_title(&title, false);
        }
        // Position cursor at the top of where the footer (input box +
        // status + menu) used to be, then clear from there to end of
        // screen. Without this, cursor stays wherever the last paint
        // left it — usually inside the footer area — and the child's
        // first stdout write lands ON TOP of footer rows, with later
        // writes scrolling existing body content up through the
        // overlap. Symptom: `/login`'s OAuth URL printed at row 1
        // overlapping prior scrollback ("Press ESC to cancelh lines?"
        // — our line glued onto an old conversation row).
        //
        // Sequence: release DECSTBM, CUP to (body_bottom+1, col 1),
        // ED 0 (cursor → end of screen), enable autowrap. After this
        // the child writes into a clean rectangle below the body,
        // and as it produces more lines the terminal scrolls naturally
        // (no scroll region active, autowrap on) — which is exactly
        // the cooked-mode shell experience users expect.
        let body_bottom = self.body_bottom_row();
        let position_row = body_bottom.saturating_add(1);
        let seq = format!("\x1b[r\x1b[{};1H\x1b[J\x1b[?7h", position_row);
        let _ = self.out.write_all(seq.as_bytes());
        // Footer is wiped — record that so the next paint after
        // resume doesn't try to diff against stale footer state.
        self.last_painted_footer_rows = 0;
        let _ = self.out.flush();
        // Pop Kitty keyboard enhancement flags if they were pushed at
        // startup. Without this, the child (OAuth browser output, a
        // shell prompt) runs in a terminal whose key-reporting mode
        // was modified by us — and on some terminals the non-standard
        // CSI u sequences bleed through as unexpected bytes on stdin
        // that the cooked-mode child process then echoes back as
        // gibberish. `execute!` is best-effort — terminals that never
        // accepted the push silently ignore the pop.
        if self.caps.tty {
            let _ = execute!(self.out, PopKeyboardEnhancementFlags);
        }
        if self.caps.bracketed_paste {
            let _ = execute!(self.out, DisableBracketedPaste);
        }
        if self.caps.raw_mode {
            let _ = crossterm::terminal::disable_raw_mode();
        }
        #[cfg(unix)]
        crate::signal_restore::trace_tty("external_suspend_after");
        crate::tuix_trace!("FOC", "stage=external_suspend_end owner=external");
    }

    fn resume_from_external(&mut self) {
        crate::tuix_trace!("FOC", "stage=external_resume_begin owner=renderer");
        #[cfg(unix)]
        crate::signal_restore::trace_tty("external_resume_before");
        // A child (OAuth browser, `/shell`, git credential helper) may have
        // stolen the foreground pgrp. Reclaim it before flipping raw mode or
        // the next stdin read delivers SIGTTIN and bash prints `[Stopped]`.
        #[cfg(unix)]
        {
            crate::signal_restore::ignore_job_control_signals();
            crate::signal_restore::claim_foreground_tty();
        }
        if self.caps.raw_mode {
            let _ = crossterm::terminal::enable_raw_mode();
        }
        #[cfg(unix)]
        crate::signal_restore::trace_tty("external_resume_raw_enabled");
        if self.caps.bracketed_paste {
            let _ = execute!(self.out, EnableBracketedPaste);
        }
        // Re-push Kitty keyboard enhancement flags (mirror of the pop in
        // suspend_for_external, and the initial push in TerminalGuard).
        // Without this, post-OAuth the terminal is in a different
        // key-reporting mode than we initialised with and Shift+Enter stops
        // carrying SHIFT. Same flag set as `TerminalGuard::activate`; in
        // particular, it excludes REPORT_EVENT_TYPES so release CSI-u reports
        // cannot leak into the input box when their leading ESC is split.
        //
        // Windows and JediTerm are excluded for the same reason as the
        // initial push: Windows' Win32 console backend can't decode `CSI u`
        // (numpad-leak `ESC[57400u`), and JediTerm re-frames mouse reports as
        // kitty key events while the protocol is armed (mouse-move gibberish
        // in the input box). Re-arming either after a resume would reintroduce
        // the leak on every OAuth/shell round-trip. Shared predicate with the
        // initial push; see `TerminalGuard::activate` in lib.rs for the full
        // rationale.
        if crate::should_enable_kitty_keyboard(&self.caps) {
            let _ = execute!(
                self.out,
                PushKeyboardEnhancementFlags(crate::kitty_keyboard_flags())
            );
        }
        // Wipe terminal + invalidate Screen + reset region state so
        // the next widget draw is a cold-start full repaint and the
        // next body emit resets DECSTBM. Scrollback is preserved.
        //
        // Per-row CUP+EL instead of `\x1b[2J` for the same reason as
        // `reset()` / `on_resize()` — iTerm2 3.5+ ignores ED under
        // certain states, which after resume would leave the external
        // process's output (shell, OAuth browser messages) overlaid
        // with jeikcode's re-painted UI.
        let h = self.screen.height() as usize;
        let mut seq = String::with_capacity(h * 8 + 8);
        for row in 1..=h {
            use std::fmt::Write;
            let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
        }
        seq.push_str("\x1b[H");
        let _ = self.out.write_all(seq.as_bytes());
        self.screen.invalidate();
        let _ = self.out.flush();
        // Re-emit body tail so the view matches `body_lines` again.
        // Append-only top-anchored: tail lives at rows [first_row, bottom];
        // per-row absolute CUP + EL + content avoids any LF (no
        // scrollback pollution) and mirrors the same machinery on_resize
        // uses.
        let bottom = self.body_bottom_row();
        if bottom > 0 {
            let tail: Vec<Vec<Cell>> = {
                let visible_len = self.body_lines.len().saturating_sub(self.scrolled_off);
                let n = visible_len.min(bottom as usize);
                self.body_lines[self.body_lines.len() - n..]
                    .iter()
                    .cloned()
                    .collect()
            };
            let n = tail.len() as u16;
            let first_row = bottom.saturating_sub(n) + 1;
            for (i, row) in tail.iter().enumerate() {
                let seq = format!("\x1b[{};1H\x1b[K", first_row + i as u16);
                let _ = self.out.write_all(seq.as_bytes());
                let bytes = serialize_row(row);
                let _ = self.out.write_all(&bytes);
            }
        }
        let _ = self.out.flush();
        // Mouse capture stays disabled after resume (outer terminal scrollback
        // owns wheel input). Only restore the active TUI title marker.
        if let Some(title) = self.last_title.clone() {
            self.emit_title(&title, true);
        }
        let _ = self.out.flush();
        crate::tuix_trace!("FOC", "stage=external_resume_end owner=tui");
    }

    fn take_pending_scroll_flush(&mut self) -> bool {
        std::mem::take(&mut self.pending_scroll_flush)
    }

    fn unstick_input_parser(&mut self) {
        // Unix only: Windows crossterm reads Win32 key records, not the
        // ANSI parser this DA1 query is designed to unstick. Emitting
        // `CSI c` there can leak the DA1 reply into the console buffer.
        #[cfg(unix)]
        {
            // DA1 query. Completes a crossterm parser wedged on `CSI ? …`
            // (echoed `?2026h` / `?25h` / `?25l`) because that wait only
            // ends on `u` or `c`. The reply is not a key event.
            let _ = self.out.write_all(b"\x1b[c");
            let _ = self.out.flush();
            crate::tuix_trace!("TTY", "stage=da1_unstick_emitted");
        }
    }

    fn flush_deferred(&mut self) {
        // The coalesce point. Called every 5ms by the event loop
        // tick. If widget state has changed since the last tick,
        // paint one full frame, diff it against the previous
        // frame, and emit the patch stream. Multiple `render()`
        // calls in the same 5ms window are absorbed into a single
        // paint here.
        if self.dirty {
            let t0 = std::time::Instant::now();
            let footer_rows = self.current_footer_rows();
            // Track footer_rows for diagnostic / resize code paths.
            // We DON'T call `screen.invalidate()` here — invalidate
            // blanks prev_cells, so the diff sees "blank → blank"
            // for every row whose new cells happen to be blank and
            // skips the emit. That's wrong whenever the previous
            // frame had non-blank content at those rows (e.g. menu
            // close: welcome moves down a few rows, leaving the
            // top rows of the old welcome position with no erase
            // patch against them → ghost text on screen). Letting
            // the real prev→current diff run produces the correct
            // erase patches naturally.
            if footer_rows != self.last_painted_footer_rows {
                self.last_painted_footer_rows = footer_rows;
            }
            let has_status = !self.status.provider.is_empty()
                || !self.status.model.is_empty()
                || !self.status.cwd.is_empty()
                || self.status.hint.is_some();
            let h = self.screen.height() as usize;
            let menu_rows = self.max_menu_rows(h, 0);
            let middle_rows = footer_rows.saturating_sub(
                1 /* spinner */
                + 1 /* top rule */
                + 1 /* bot rule */
                + menu_rows
                + if has_status { 1 } else { 0 },
            );
            let buf_display_w = crate::width::display_width(&self.input_buf);
            self.paint_frame();
            let mut bytes = self.screen.render_diff();
            self.body_screen_synced = true;
            // Re-anchor cursor: `render_diff`'s trailing DECTCEM
            // (\x1b[?25h) may obscure the preceding CUP on terminals
            // like iTerm2 that treat the visibility toggle as a
            // cursor-position side-effect. Append one extra CUP so it
            // rides the same chunked write as the rest of the frame.
            if let Some((r, c)) = self.screen.peek_cursor() {
                let cup = format!("\x1b[{};{}H", r, c);
                bytes.extend_from_slice(cup.as_bytes());
            }
            let emit_len = bytes.len();
            // Chunked emit: Mac Terminal.app has been observed to drop
            // bytes mid-sequence when a single write carries ~1KB+ of
            // mixed CSI+SGR+UTF-8 — the bot_rule "shortens" bug. Split
            // into 512-byte chunks with a flush in between so each
            // chunk reaches the terminal as its own parse cycle.
            // Trade-off: +N syscalls per frame. Typical frame 50-200B
            // fits in one chunk; only wrap / menu / cold-start frames
            // (~1-2KB) incur 2-4 chunks. Still single-digit ms.
            const CHUNK: usize = 512;
            let mut offset = 0;
            while offset < bytes.len() {
                let end = (offset + CHUNK).min(bytes.len());
                let _ = self.out.write_all(&bytes[offset..end]);
                if end < bytes.len() {
                    // Inter-chunk flush; the final-chunk flush is at
                    // the end of this method.
                    let _ = self.out.flush();
                }
                offset = end;
            }
            self.dirty = false;
            // Diagnostic: count how many cells on the bot_rule row
            // (screen_h - 2, 0-indexed) actually hold '─'. bot_rule
            // sits at a constant absolute row regardless of middle
            // row count — if this goes to zero while middle_rows > 1,
            // some path (body overwrite, diff skip, draw_row truncate)
            // is blanking out the rule.
            let screen_h = self.screen.height() as usize;
            let bot_rule_row = screen_h.saturating_sub(2);
            let bot_rule_dashes = self
                .screen
                .prev_cells_for_test()
                .get(bot_rule_row)
                .map(|r| r.iter().filter(|c| c.ch == '─').count())
                .unwrap_or(0);
            crate::tuix_trace!(
                "FOOT",
                "paint screen={}x{} rows=footer{}(mid={} menu={}) body={} buf_w={} emit={}B botrule_row={} botrule_dashes={} dur={}µs",
                self.screen.width(),
                self.screen.height(),
                footer_rows,
                middle_rows,
                menu_rows,
                self.body_lines.len(),
                buf_display_w,
                emit_len,
                bot_rule_row,
                bot_rule_dashes,
                t0.elapsed().as_micros()
            );
            // `render_diff` wraps dirty frames in DECSET 2026. Echoed
            // `CSI ? 2026 h` wedges crossterm's Unix parser, so keys
            // (including Ctrl+C) never reach the event loop mid-bash.
            // Unstick after the paint, not only at bash start/end.
            self.unstick_input_parser();
        }
        let _ = self.out.flush();
    }

    fn scroll_body(&mut self, _delta: i32) {
        // No-op by design. After the append-only refactor body rows
        // live in the host terminal's native scrollback once they
        // scroll off the visible region, so vertical navigation is the
        // terminal's job.
        //
        // Mouse capture is now intentionally disabled at startup
        // (see `with_writer`), so crossterm never emits Event::Mouse
        // events on stdin and this method effectively never gets
        // called from interactive use. The terminal handles wheel
        // ticks directly — scrollback via plain wheel, native
        // selection via drag, copy via cmd+C — which is the whole
        // point of the trade-off.
        //
        // See regression test `retained_scroll_body_is_noop_to_preserve_native_scrollback`.
    }

    fn scroll_body_to_top(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn scroll_body_to_bottom(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn scroll_to_prev_message(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn scroll_to_next_message(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn scroll_to_prev_user_message(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn scroll_to_next_user_message(&mut self) {
        // No-op: terminal-native scrollback handles vertical navigation
        // after the append-only refactor.
    }

    fn on_resize(&mut self, cols: u16, rows: u16) {
        // No-op if size unchanged. Some terminals fire `Resize` for
        // shape changes that don't actually alter the cell grid (tab
        // toggles, font-size cycles, focus events on multiplexers);
        // the per-row CUP+EL wipe below is visible flicker even when
        // the result would be byte-identical, so skip the work
        // entirely. Pairs with the burst coalescing in
        // `event_loop::handle_input` — together they collapse a
        // window-drag's 30+ same-size tail events into a single paint.
        if cols == self.screen.width() && rows == self.screen.height() {
            return;
        }
        // Drop any cached `/diff` / `/view` modal overlay: it was laid out for the
        // OLD geometry, so letting `paint_frame` below re-stamp it would ghost the
        // panel at a stale position (issue #1158 — "modal duplicated on resize").
        // The event-loop resize handler rebuilds it fresh via `m.draw()` right
        // after this returns. Crucially we clear ONLY the overlay here, not the
        // whole screen: the handler used to call `clear_screen()` (= `reset()`,
        // which also drops `body_log`) for this, so the `reflow_body_to_current_width`
        // below replayed an EMPTY log and the entire transcript was lost on any
        // resize while a panel was open ("从大屏到小屏后上面的内容丢失").
        self.modal_overlay = None;
        self.diff_overlay_active = false;
        // Diagnostic (opt-in via JEIKCODE_TUIX_LOG): trace each resize phase
        // BEFORE the corresponding console write, so a conhost fastfail during
        // a window drag still leaves the killing phase as the last RSZ line.
        // `legacy_conhost` here confirms whether the ED2-safe path is active.
        crate::tuix_trace!(
            "RSZ",
            "enter old={}x{} new={}x{} legacy_conhost={}",
            self.screen.width(),
            self.screen.height(),
            cols,
            rows,
            self.caps.legacy_conhost
        );
        // Terminal-side wipe: resize leaves pre-resize chars at old
        // absolute positions. Use per-row CUP+EL instead of `\x1b[2J`
        // for the same reason as `reset()` — iTerm2 3.5+ has been
        // observed to ignore ED under certain states, leaving the
        // pre-resize welcome + footer on screen while the body
        // repaint below stamps a second copy. EL is row-local and
        // unambiguous across terminals.
        //
        // Open ONE outer DECSET 2026 envelope around the whole resize: the
        // wipe below and the body tail re-emit further down are direct stdout
        // writes that, unwrapped, made the terminal visibly blank and re-stamp
        // the body on every resize (same flicker class as the `/resume`
        // replay). Capable hosts now paint the resize as one atomic update;
        // the inner `paint_frame`/`render_diff` is suppressed below so it
        // can't nest its own envelope. `?2026l` closes it at the very end.
        let _ = self.out.write_all(b"\x1b[?2026h");
        // Release DECSTBM first so EL isn't constrained by the
        // stale (pre-resize) scroll region.
        let _ = self.out.write_all(b"\x1b[r");
        if self.caps.legacy_conhost {
            // Classic Windows conhost (10.0.19041) fastfails (0xc0000409 —
            // "整个终端窗口直接消失") when it receives the per-row CUP+EL wipe
            // burst below while its console buffer is mid-resize (window drag).
            // A single ED2 (erase whole display) + home is ONE sequence conhost
            // handles cleanly, so it sidesteps the crash. We avoid ED2 on other
            // terminals (see note below) only because iTerm2 3.5+ ignores it
            // under some states — conhost honors it, so it's the safe choice
            // on this host specifically.
            let _ = self.out.write_all(b"\x1b[2J\x1b[H");
            crate::tuix_trace!("RSZ", "wipe=ED2 done");
        } else {
            let mut seq = String::with_capacity((rows as usize) * 8 + 8);
            for row in 1..=(rows as usize) {
                use std::fmt::Write;
                let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
            }
            // No `\x1b[H` (cursor home): the following paint parks the
            // caret at the input box. Homing here is what VS Code shows
            // as a phantom caret on the 终端 tab during a resize/bash
            // invalidate.
            crate::tuix_trace!("RSZ", "wipe=perrow rows={} bytes={}", rows, seq.len());
            let _ = self.out.write_all(seq.as_bytes());
        }
        crate::tuix_trace!("RSZ", "wipe written");
        // Clear the host's native scrollback. Resizing the cell grid (a
        // PowerShell / Windows Terminal font-zoom is the reported case)
        // makes the terminal REFLOW its main-screen buffer and push the
        // top of the viewport — the welcome banner — into scrollback. We
        // run on the main screen (no alt-screen, so the transcript
        // survives exit), and the viewport wipe above (EL / ED2) is
        // row-local: it cannot reach those promoted rows. So every zoom
        // step leaves another welcome copy stranded in scrollback (issue
        // #709: "向上滚动多出 2 条"). `\x1b[3J` is the only sequence that
        // clears scrollback; the reflow replay below then re-promotes the
        // CORRECT overflow at the new width via its append-only LFs, so
        // the transcript is rebuilt rather than lost.
        //
        // We clear EVEN when `body_log` was truncated. The alternative —
        // skipping 3J to preserve the evicted prefix — is worse: the reflow
        // re-appends the whole RETAINED transcript on top of the un-cleared
        // old copy, so every resize stacks a duplicate (the reported
        // "一直重复输出" on long sessions). The pre-truncation prefix is
        // already gone from `body_log` and can't be reflowed anyway, so
        // clearing it loses only un-repaintable history — an acceptable
        // trade for not duplicating the visible transcript.
        let _ = self.out.write_all(b"\x1b[3J");
        crate::tuix_trace!(
            "RSZ",
            "scrollback cleared (3J){}",
            if self.body_log_truncated {
                " [log truncated: pre-eviction prefix dropped]"
            } else {
                ""
            }
        );
        self.screen.resize(cols, rows);
        // `screen.resize` rebuilds the Screen (resetting `sync_suppressed`) —
        // re-assert suppression so the `flush_frame` render_diff below paints
        // inside the outer envelope without emitting a nested one.
        self.screen.set_sync_suppressed(true);
        // Re-sync the diff cache after the terminal-side wipe. Other hosts use
        // the existing defensive cold-start because their row-local wipe is
        // known to tolerate CUP+EL. Legacy conhost has already received ED2,
        // so its physical state is known blank and only the cell repaint is
        // needed; requesting another per-row clear here would recreate the
        // resize-time burst that can trigger 0xc0000409.
        if self.caps.legacy_conhost {
            // ED2 above already left a known-blank display. Avoid following
            // it with invalidate()'s per-row CUP+EL cold-start burst.
            self.screen.invalidate_after_full_clear();
        } else {
            self.screen.invalidate();
        }
        // ── Preserve streaming parser state across the reflow. Issue
        // #950: resize during a streaming turn must not reset mid-stream
        // markdown parsing (code blocks lose their fence context). The
        // partial assistant text is already present in `body_log` because
        // `render()` logs every AssistantText chunk before buffering it, so
        // do not append `assistant_line_buf` here.

        // Snapshot markdown parser state. The reflow replays each body_log
        // entry through render() with a freshly-reset md_state, which may
        // produce different output (e.g. if a code fence was still open).
        // Restoring the snapshot after reflow means subsequent AssistantText
        // chunks continue the parse correctly — the replayed body rows are
        // for display only.
        let saved_md_state = self.md_state.clone();

        // live_group child_indices reference body_lines positions that are
        // invalidated by the reflow. The reflow already clears it; do NOT
        // restore. The next ToolGroupUpdate event from the agent will rebuild
        // it at correct positions.

        // Reflow the ENTIRE transcript at the new width by replaying the
        // semantic `body_log` through `render()`. The old code only
        // rebuilt the welcome banner and CLIPPED every other row to the
        // new width (`clip_cells_to_width`) — which dropped the overflow
        // on a shrink and never re-filled on a grow, so multi-line
        // history came out garbled (issue #709: "resize 历史布局乱了").
        // `body_lines` keeps cells already wrapped to their original
        // width and can't be re-wrapped, so a correct reflow has to
        // re-render from source. The replay also re-promotes the proper
        // overflow into scrollback at the new width via its append-only
        // LFs, completing the `\x1b[3J` rebuild above.
        // 缩放时临时摘下弹窗/菜单，按空闲底部高度重排正文与 scrollback；
        // 否则弹窗打开期间缩放会把欢迎页/正文提前顶出视口，关闭弹窗后顶部多出一大块空白。
        let saved_menu = self.menu.take();
        self.reflow_body_to_current_width();
        if let Some(max_rows) = self.history_replay_max_rows {
            self.replay_bounded_scrollback(max_rows);
        } else if self.caps.legacy_conhost {
            self.replay_legacy_conhost_scrollback();
        }
        self.menu = saved_menu;

        // ── Restore saved state so subsequent streaming events continue
        // correctly after the reflow ──
        self.md_state = saved_md_state;
        // live_spinner_active is NOT restored: the spinner row position
        // may have changed (different body row count after width change).
        // The next spinner tick from the agent naturally places it at the
        // correct position via `push_or_update_live_spinner`.
        crate::tuix_trace!("RSZ", "body reflowed; paint begin");
        self.paint_frame();
        self.flush_frame();
        // Close the envelope after the final frame has landed inside it.
        self.screen.set_sync_suppressed(false);
        let _ = self.out.write_all(b"\x1b[?2026l");
        let _ = self.out.flush();
        crate::tuix_trace!("RSZ", "done");
        self.last_painted_footer_rows = self.current_footer_rows();
        self.dirty = false;
    }
}
