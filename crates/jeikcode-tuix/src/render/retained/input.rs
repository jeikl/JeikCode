use super::*;

impl<W: Write + Send> RetainedRenderer<W> {
    pub(super) fn with_writer(mut out: W, caps: TerminalCaps, w: u16, h: u16) -> Self {
        // Clear scrollback buffer so previous terminal content (e.g. git log)
        // doesn't remain visible above the jeikcode viewport and mix with
        // the jeikcode session transcript. `\x1b[3J` only affects scrollback;
        // it does not touch the visible screen rows.
        //
        // Keep mouse capture OFF so the host terminal / WebUI xterm owns
        // wheel scrollback globally (outer transcript always scrolls). Inner
        // footer panels no longer consume wheel events.
        let _ = out.write_all(b"\x1b[3J");
        let _ = out.flush();
        Self {
            out,
            caps,
            screen: Screen::new(w, h).with_jediterm(caps.jediterm),
            input_buf: String::new(),
            input_cursor_byte: 0,
            menu: None,
            status: StatusLine::default(),
            input_attachments: Vec::new(),
            body_lines: Vec::new(),
            message_marks: Vec::new(),
            last_mark_was_assistant: false,
            last_block_was_reasoning: false,
            suppress_auto_copy: false,
            auto_copy_enabled: false,
            assistant_line_buf: String::new(),
            last_title: None,
            reasoning_line_buf: String::new(),
            reasoning_header_emitted: false,
            live_reasoning_row: None,
            live_reasoning_log_idx: None,
            md_state: crate::markdown::MdState::new(),
            dirty: false,
            last_painted_footer_rows: 0,
            skip_body_scroll_count: 0,
            scrolled_off: 0,
            force_physical_body_emit: false,
            body_screen_synced: true,
            welcome_banner: None,
            welcome_tip_indices: None,
            welcome_line_count: 0,
            live_spinner_active: false,
            live_spinner_spacer_active: false,
            live_spinner_tail_compacted: false,
            user_input_tail_compacted: false,
            force_continuous_body_projection: false,
            pending_scroll_flush: false,
            in_sync_batch: false,
            history_replay_max_rows: None,
            initial_history_replay_active: false,
            inflight_tool: None,
            inflight_tool_rows: 0,
            inflight_hint: None,
            inflight_output: String::new(),
            inflight_icon: String::new(),
            inflight_meta: String::new(),
            live_group: None,
            modal_overlay: None,
            diff_overlay_active: false,
            body_log: Vec::new(),
            replaying: false,
            body_log_truncated: false,
        }
    }

    // ── Widget row builders (Cell-valued, no direct I/O) ──
    //
    // These are structurally identical to the ones in
    // `render/ansi.rs` — when Phase 6 deletes AnsiRenderer, the
    // duplication collapses (retained becomes the only owner).
    // Keeping them verbatim here for Phase 3 means we don't have
    // to refactor two renderers at once: the visual output is
    // byte-exact against what AnsiRenderer produced in the same
    // situation, giving the dual-track byte-cost tests a fair
    // comparison.

    /// Rendered row count for a `/resume` session item at menu index
    /// `orig_idx` (>= HEADER_ROWS): 2 rows (title + metadata) for the first
    /// session, 3 for the rest — the extra row is the leading blank spacer that
    /// separates cards. This MUST stay in lockstep with the render loop's
    /// `if orig_idx > HEADER_ROWS { push blank }`; both the paginator's
    /// fit-loops and the footer `menu_rows` reservation call it so the three
    /// height accountings never drift.
    pub(super) fn session_item_height(orig_idx: usize) -> usize {
        if orig_idx == crate::modals::session_picker::HEADER_ROWS {
            2
        } else {
            3
        }
    }

    pub(super) fn max_menu_rows(&self, h: usize, default: usize) -> usize {
        self.menu
            .as_ref()
            .map(|m| {
                if m.kind == crate::render::MenuKind::DirectoryList {
                    // Header renders as 6 physical rows (title + blank + 3-row
                    // search box + blank); the bottom legend adds a blank + hint.
                    // Directory entries are one row each. Keep the complete modal
                    // within half-screen, including on short terminals.
                    let entry_count = m.items.len().saturating_sub(5);
                    let natural = 8 + entry_count;
                    // Reserve one row for the surrounding footer chrome; the
                    // menu plus that row remains within the half-screen budget.
                    let cap = (h / 2).saturating_sub(1).max(1);
                    return natural.min(cap);
                }
                let base = m.kind.max_visible_rows(h, m.items.len());
                if matches!(
                    m.kind,
                    crate::render::MenuKind::ProviderEndpoints
                        | crate::render::MenuKind::ModelPicker
                ) {
                    return base;
                }
                let has_hint = m
                    .items
                    .last()
                    .map(|(n, _)| n.starts_with('—') && n.ends_with('—'))
                    .unwrap_or(false);
                let extra = if m.kind == crate::render::MenuKind::Marketplace
                    && m.items.iter().any(|(n, _)| n.starts_with("❯ "))
                {
                    2
                } else {
                    0
                };
                if has_hint {
                    base + 1 + extra
                } else {
                    base + extra
                }
            })
            .unwrap_or(default)
    }

    /// Build `<prefix><Name>(<cmd>)<meta>` rows for a bash tool call. The
    /// command sits in parens on the header line to match other tools
    /// (`● Read(arg)`), while `format_shell_command` keeps the shell-boundary
    /// wrapping (`&&`, `||`, `|`, `\`) so multi-part commands break onto their
    /// own lines. Shared by the static/committed path (`prefix = "● "`, empty
    /// `meta`) and the live spinner (`prefix` = animated glyph, `meta` = elapsed
    /// timer) so both render identically apart from the glyph and timer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_bash_command_rows(
        &self,
        prefix: &str,
        prefix_style: &CellStyle,
        safe_name: &str,
        name_style: &CellStyle,
        detail_style: &CellStyle,
        safe_detail: &str,
        meta: &str,
        meta_style: &CellStyle,
    ) -> Vec<Vec<Cell>> {
        // Row 0 carries the `<prefix><Name>(` header. Budget the wrap width for
        // it; continuation lines only carry format_shell_command's 4-space
        // indent, so `cont_pad` re-aligns them under the command text on row 0.
        let header_cols =
            crate::width::display_width(prefix) + crate::width::display_width(safe_name) + 1;
        let cont_pad = " ".repeat(header_cols.saturating_sub(4));
        let width = (self.screen.width() as usize)
            .saturating_sub(header_cols)
            .max(8);
        // Display-only: shorten `$HOME/…` → `~/…` so long paths are less likely to
        // overflow the window (like the footer shows `~/…` for the cwd; best-effort —
        // no-op on Windows backslash/casing paths). The executed command and the
        // transcript copy keep the real absolute path.
        let shortened = crate::platform::collapse_home_in_command(safe_detail);
        let safe_cmd = crate::glyph::downgrade_glyphs(&shortened, self.caps.unicode_symbols);
        let lines = crate::event_loop::format_shell_command(&safe_cmd, width);
        let last = lines.len().saturating_sub(1);
        let mut rows = Vec::with_capacity(lines.len());
        for (idx, line) in lines.iter().enumerate() {
            let mut row = Vec::new();
            if idx == 0 {
                push_str_cells(&mut row, prefix, prefix_style);
                push_str_cells(&mut row, safe_name, name_style);
                push_str_cells(&mut row, "(", detail_style);
            } else if !cont_pad.is_empty() {
                push_str_cells(&mut row, &cont_pad, detail_style);
            }
            push_str_cells(&mut row, line, detail_style);
            if idx == last {
                push_str_cells(&mut row, ")", detail_style);
                if !meta.is_empty() {
                    push_str_cells(&mut row, meta, meta_style);
                }
            }
            rows.push(row);
        }
        rows
    }

    /// Render `● Bash(<cmd>)` header block (static / committed path). Thin
    /// wrapper over `build_bash_command_rows`. Used by both the static
    /// `UiLine::ToolCall` arm and `commit_inflight_tool` so the live and static
    /// paths produce identical output.
    pub(super) fn push_bash_command_block(&mut self, safe_name: &str, safe_detail: &str) {
        let bullet_style = self.tool_bullet_style();
        let tool_name_style = self.style_bold(Role::ToolName);
        // Parens + command render in Secondary, same as the `(detail)` other
        // tools show.
        let detail_style = self.style_for(Role::Secondary);
        let rows = self.build_bash_command_rows(
            "● ",
            &bullet_style,
            safe_name,
            &tool_name_style,
            &detail_style,
            safe_detail,
            "",
            &detail_style,
        );
        for row in rows {
            self.push_body_row(row);
        }
    }

    /// Re-anchor the physical caret after an out-of-band CUP write.
    ///
    /// Direct stdout CUPs (inflight strip rewrite, body append, batch
    /// child update) leave the hardware cursor on the last patched row.
    /// VS Code / xterm.js then show a phantom caret there — and after a
    /// cold-start `\x1b[H` that phantom sits at row 1, i.e. the top of
    /// the terminal tab. Keys look dead because they echo at the home
    /// cell instead of the input box. Jump back to the last parked
    /// input-box cell without waiting for the 5ms coalesce paint.
    pub(super) fn park_physical_cursor(&mut self) {
        use std::fmt::Write as _;
        let mut seq = String::from("\x1b[?25l");
        if let Some((r, c)) = self.screen.peek_cursor() {
            let _ = write!(&mut seq, "\x1b[{};{}H", r, c);
        }
        // Inflight paints hide the caret so it can't blink on the strip
        // (`paint_footer`'s `suppress_cursor`). Everywhere else the input
        // box is editable — restore DECTCEM so type-ahead stays visible.
        // A TUI-local command (e.g. `/init`) keeps the composer editable.
        if self.modal_overlay.is_some() {
            return;
        }
        if self
            .inflight_tool
            .as_ref()
            .map_or(true, |(id, _, _)| id == crate::render::LOCAL_RUN_CALL_ID)
        {
            seq.push_str("\x1b[?25h");
        }
        let _ = self.out.write_all(seq.as_bytes());
    }

    /// Paint the live tool strip. Returns `true` when the caller should
    /// mark the frame dirty so the 5ms coalesce `render_diff` runs.
    ///
    /// Same-height in-place rewrites already parked the physical cursor
    /// and must NOT dirty: a follow-up `render_diff` wraps DECSET 2026 /
    /// DECTCEM (`CSI ? 2026 h`, `CSI ? 25 l`) which, echoed into stdin,
    /// wedges crossterm's Unix parser for the rest of the bash — the
    /// "参数出来了键盘就死 / 光标跳到顶上" report.
    pub(super) fn render_inflight_tool(
        &mut self,
        icon: &str,
        name: &str,
        detail: &str,
        meta: &str,
    ) -> bool {
        // Spinner ticks fire at ~80ms cadence and re-call this fn with a
        // new icon glyph each time. The OLD implementation truncated
        // `body_lines` and called `push_body_prefixed` → `push_body_row`
        // → `emit_body_line_inner` which uses `\n` to scroll new content
        // into the DECSTBM body region. The model-state truncation hid
        // the leak from the existing in-process test (`body_lines.len()`
        // stayed flat) but the *terminal output* path scrolled a fresh
        // copy of the inflight row IN every tick. After ~30s of cargo
        // build, the user's scrollback held 30+ identical
        // `▸ Bash(... cargo build ...)` rows even though the model only
        // emitted ONE call (verified via datalog).
        //
        // Fix: when re-rendering on top of a prior inflight render with
        // matching row count (the 99% case — only the icon glyph
        // changes, all 1-cell-wide), bypass `push_body_row` entirely.
        // Position the cursor at each previously-rendered row, erase
        // the line, write the new cells. No `\n`, no scroll, no
        // scrollback growth — same approach `push_or_update_live_spinner`
        // already uses for the ordinary spinner row.
        //
        // Fallback (`prev_rows == 0`, or row count differs because
        // the terminal was resized between ticks) keeps the original
        // scroll-push semantics so layout still settles correctly; the
        // one-frame scrollback ghost on a resize is acceptable since
        // it doesn't accumulate across ticks.
        let safe_name = scrub_controls(name);
        let safe_detail = scrub_controls(detail);
        self.inflight_icon = icon.to_string();
        self.inflight_meta = meta.to_string();

        // Task/CodeReview are long-running sub-agent fan-outs. Their live row
        // carries spinner activity (`· thinking…`, elapsed, token count), so
        // treat the whole transient strip as an activity indicator rather than
        // a static tool call. Once committed, the normal tool renderer rebuilds
        // the row in the ordinary ToolName/Secondary palette.
        let is_subagent_fanout = matches!(
            safe_name.to_ascii_lowercase().as_str(),
            "task" | "codereview" | "code_review"
        );
        let prefix = format!("{} ", icon);
        let prefix_style = if is_subagent_fanout {
            self.style_for(Role::Brand)
        } else {
            self.tool_bullet_style()
        };
        let name_style = if is_subagent_fanout {
            self.style_bold(Role::Brand)
        } else {
            self.style_bold(Role::ToolName)
        };
        let detail_style = if is_subagent_fanout {
            self.style_for(Role::Brand)
        } else {
            self.style_for(Role::Secondary)
        };
        let meta_style = if is_subagent_fanout {
            self.style_bold(Role::Brand)
        } else {
            self.style_bold(Role::ToolName)
        };

        let is_bash = super::is_shell_display_name(&safe_name);
        if is_bash {
            crate::trace::pulse(
                "BASH",
                "inflight_paint",
                format_args!("detail_len={} meta_len={}", safe_detail.len(), meta.len()),
            );
        }
        let mut new_rows = if safe_detail.is_empty() {
            // No detail: simple path — name + meta, all bold
            self.build_mixed_style_rows(
                &prefix,
                &prefix_style,
                &safe_name,
                &name_style,
                "",
                &detail_style,
                meta,
                &meta_style,
                &safe_name,
            )
        } else if is_bash {
            // Bash: render the command as a STATIC block (`● Bash(cmd)`, no
            // inline meta) — identical to the committed form, shell-boundary
            // wrapped. The live `Running · <t>` animation rides its own
            // spinner-styled row appended below (after the Ctrl+o hint), so the
            // command stays visually stable while the timer updates.
            self.build_bash_command_rows(
                "● ",
                &prefix_style,
                &safe_name,
                &name_style,
                &detail_style,
                &safe_detail,
                "",
                &meta_style,
            )
        } else {
            // Note: full_body intentionally excludes `meta` —
            // build_mixed_style_rows appends meta separately in
            // meta_style. Including meta in full_body would cause
            // it to appear twice (once in the wrapped chunk, once
            // as a separate append).
            let full_body = format!("{}({})", safe_name, safe_detail);
            let full_body = truncate_body_str(&full_body, 500);
            let detail_display = format!("({})", safe_detail);
            self.build_mixed_style_rows(
                &prefix,
                &prefix_style,
                &safe_name,
                &name_style,
                &detail_display,
                &detail_style,
                meta,
                &meta_style,
                &full_body,
            )
        };

        // Append the ephemeral hint (bash "Press Ctrl+o …") inside the strip.
        // Kept INSIDE `new_rows` — hence counted in `inflight_tool_rows` — so
        // the in-place spinner rewrite and `commit_inflight_tool`'s erase cover
        // it atomically. Rendering it as a standalone body row instead orphaned
        // the spinner glyph on commit (the reported bug).
        if let Some(hint) = self.inflight_hint.clone() {
            let muted = self.style_for(Role::Muted);
            let marker = if self.caps.unicode_symbols {
                "\u{25cb}"
            } else {
                "o"
            };
            let hint_text = format!("  {marker} {hint}");
            let screen_w = self.screen.width();
            new_rows.push(build_one_row(
                &hint_text,
                &muted,
                screen_w,
                self.caps.unicode_symbols,
            ));
        }

        // Bash carries its command as a static block above; the live liveness
        // (animated frame + `Running · <t>` timer) rides its own row here,
        // rendered in the SAME style as the ordinary thinking spinner
        // (`build_spinner_body_row`: brand frame + bold label) so the two read
        // consistently. `meta` already carries the ` · 10.9s` suffix.
        if is_bash {
            // Match the ordinary live-spinner spacing invariant: the liveness
            // row gets exactly one blank row above it. This spacer belongs to
            // the inflight strip so ticks replace it in place and commit/cancel
            // erase it atomically together with the hint and Running row.
            new_rows.push(Vec::new());
            let label = format!("Running{meta}");
            new_rows.push(self.build_spinner_body_row(icon, &label));
        }
        // Live stdout/stderr tail — after the header (and bash Running) so
        // existing tests that pin `command → blank → Running` stay valid.
        new_rows.extend(self.build_live_tail_rows(&self.inflight_output));

        let prev_rows = self.inflight_tool_rows;
        let n = new_rows.len();
        if n == 0 {
            // Nothing to render (zero-width terminal etc.) — drop any
            // prior inflight rows so state stays consistent.
            let remove = prev_rows.min(self.body_lines.len());
            crate::tuix_trace!(
                "BPOP",
                "site=inflight_zero len_before={} n={} scrolled_off={}",
                self.body_lines.len(),
                remove,
                self.scrolled_off
            );
            self.body_lines.truncate(self.body_lines.len() - remove);
            self.inflight_tool_rows = 0;
            return true;
        }

        let bottom = self.body_bottom_row();
        let inplace_ok = prev_rows > 0 && n == prev_rows && bottom >= n as u16;
        if inplace_ok {
            // In-place rewrite: the prior render's terminal rows are at
            // (bottom - n + 1 ..= bottom). Update model state by
            // swapping the trailing slice; then walk each terminal row
            // with a position + erase + write triple.
            let keep = self.body_lines.len().saturating_sub(prev_rows);
            crate::tuix_trace!(
                "BPOP",
                "site=inflight_inplace len_before={} n={} scrolled_off={}",
                self.body_lines.len(),
                prev_rows,
                self.scrolled_off
            );
            self.body_lines.truncate(keep);
            let first = bottom - n as u16 + 1;
            for row in &new_rows {
                self.body_lines.push(row.clone());
            }
            if self.modal_overlay.is_none() {
                for (i, row) in new_rows.iter().enumerate() {
                    let r = first + i as u16;
                    let seq = format!("\x1b[{};1H\x1b[2K", r);
                    let _ = self.out.write_all(seq.as_bytes());
                    let bytes = serialize_row(row);
                    let _ = self.out.write_all(&bytes);
                }
                // Direct CUPs above left the hardware cursor on the strip
                // (often row 1 when the viewport is short). Re-anchor NOW —
                // do not wait for the 5ms coalesce paint, and do NOT dirty:
                // a follow-up `render_diff` would emit `CSI ? 2026 h` /
                // `CSI ? 25 l` on every live-tail chunk and wedge stdin.
                self.park_physical_cursor();
            } else {
                self.body_screen_synced = false;
                self.dirty = true;
            }
            // DO NOT erase the footer here. This used to emit
            // `\x1b[{bottom+1};1H\x1b[0J` (ED 0) to wipe everything below
            // the inflight strip — i.e. the whole input box — on EVERY
            // 100ms spinner tick while a tool runs (WebSearch, cargo,
            // long bash). The repaint is deferred to the next ≤5ms
            // `flush_deferred`, so the box was blanked-then-repainted at
            // ~10Hz: the "执行 websearch 时输入框跳动" report. Same
            // non-atomic erase→repaint defect as `emit_body_line_inner`,
            // here on the inflight path.
            //
            // The erase was redundant. Its stated purpose (clear stale
            // inflight chars that leak when the footer later grows around
            // the strip) is now handled entirely by the cell-diff:
            // `invalidate_rows_from` sentinels prev_cells from the strip
            // top to the screen bottom, and `Cell::sentinel` forces a
            // patch on EVERY cell including blanks (it is deliberately
            // NOT `Cell::blank` — see `screen.rs`). So when a later
            // footer-growth frame lays a blank over an old marker column,
            // sentinel-vs-blank still emits a clearing patch — no leak,
            // no physical ED 0 needed, and the box never blanks. The
            // `retained_inflight_ghost_clears_when_footer_grows_around_it`
            // test asserts the final visual, not the ED 0, and still
            // passes. (The comment that previously lived here described
            // pre-sentinel behaviour where invalidate blanked prev_cells
            // and blank-vs-blank was a no-patch — stale since the
            // sentinel switch.)
            let first_0idx = (first as usize).saturating_sub(1);
            self.screen.invalidate_rows_from(first_0idx);
            self.inflight_tool_rows = n;
            return false;
        } else {
            // First render or row-count mismatch — fall back to scroll-push.
            // Drop any prior inflight rows from model state; push new rows
            // via the standard path so DECSTBM scrolling lands them at the
            // bottom of the body region.
            let remove = prev_rows.min(self.body_lines.len());
            crate::tuix_trace!(
                "BPOP",
                "site=inflight_fallback len_before={} n={} scrolled_off={}",
                self.body_lines.len(),
                remove,
                self.scrolled_off
            );
            self.body_lines.truncate(self.body_lines.len() - remove);
            // The old strip rows are already gone (truncated above), so clear the count
            // BEFORE re-pushing: otherwise `push_body_row`'s `lift_inflight_strip` would see
            // the stale `prev_rows` and pop that many rows of REAL content off the tail.
            self.inflight_tool_rows = 0;
            for row in new_rows {
                self.push_body_row(row);
            }
        }
        self.inflight_tool_rows = n;
        true
    }

    pub(super) fn build_rule_row_with_role(&self, rule_width: usize, role: Role) -> Vec<Cell> {
        let mut row = Vec::with_capacity(rule_width);
        let border = self.style_for(role);
        for _ in 0..rule_width {
            row.push(Cell {
                ch: '─',
                style: border.clone(),
                width: 1,
            });
        }
        row
    }

    pub(super) fn build_rule_row(&self, rule_width: usize, shell: bool) -> Vec<Cell> {
        // `!` shell mode tints the box rules jeikcode brand-purple so the whole
        // input frame reads as "this runs in the shell, not the agent".
        self.build_rule_row_with_role(
            rule_width,
            if shell {
                Role::Shell
            } else {
                Role::InputBorder
            },
        )
    }

    /// Wrap composer text with the shared prompt-chevron column reserve
    /// (including JediTerm's extra trailing safety column) and locate the cursor.
    pub(super) fn wrap_composer_text(
        &self,
        safe: &str,
        cursor_byte: usize,
        width: usize,
    ) -> (Vec<String>, usize, usize) {
        // "> " / "❯ " prompt prefix is 2 display cols; text fills the rest. On
        // JediTerm reserve ONE extra trailing column so wide glyphs never trigger
        // host soft-wrap duplication.
        let prefix_and_reserve = if self.caps.jediterm { 3 } else { 2 };
        let text_budget = width.saturating_sub(prefix_and_reserve);
        let (mut lines, cursor_row, cursor_col) = if text_budget == 0 {
            (vec![String::new()], 0usize, 0usize)
        } else {
            crate::width::wrap_with_cursor(safe, text_budget, cursor_byte)
        };
        if lines.is_empty() {
            lines.push(String::new());
        }
        (lines, cursor_row, cursor_col)
    }

    /// Compute the visible slice `(view_start, middle_rows, cursor_row_in_view)`
    /// for a wrapped multi-line composer box capped to `max_rows`.
    pub(super) fn window_composer_lines(
        lines: &[String],
        cursor_row: usize,
        max_rows: usize,
    ) -> (usize, usize, usize) {
        let view_start = if lines.len() > max_rows {
            cursor_row
                .saturating_sub(max_rows.saturating_sub(1))
                .min(lines.len() - max_rows)
        } else {
            0
        };
        let middle_rows = (lines.len() - view_start).min(max_rows);
        let cursor_row_in_view = cursor_row.saturating_sub(view_start);
        (view_start, middle_rows, cursor_row_in_view)
    }

    /// Top-rule variant that may overlay a session-name pill on the
    /// right side. Produces the CC-style per-conversation badge. The
    /// bot_rule keeps using `build_rule_row` (no badge there).
    ///
    /// Budget:
    ///   right_margin  = 2 cells
    ///   pill_padding  = 2 cells (one space each side of the name)
    ///   min_rule_left = 8 cells (keep some ─ on the left so the box
    ///                  still reads as bordered)
    /// Name truncated with `…` when display_width exceeds budget; if
    /// the rule is too narrow for chrome + 1 cell, the badge is
    /// skipped entirely and a plain rule is returned.
    pub(super) fn build_top_rule_with_context(
        &self,
        rule_width: usize,
        session_name: Option<&str>,
        history: Option<crate::render::HistoryPosition>,
        search: Option<&crate::render::SearchState>,
        shell: bool,
    ) -> Vec<Cell> {
        let mut row = self.build_rule_row(rule_width, shell);
        const LEFT_MARGIN: usize = 2;
        const BADGE_GAP: usize = 2;
        // Ctrl+R reverse-i-search wins the badge slot while active; the
        // History N/N position is hidden during a search.
        let history_end = search
            .map(|s| {
                // Budget: query gets whatever width is left after the
                // fixed chrome (" Search '" prefix + closing quote) and
                // the count, so a long query truncates instead of being
                // dropped wholesale.
                let prefix_w = crate::width::display_width(" Search '");
                let count_text = format!(" {}/{} ", s.current, s.total);
                let count_w = crate::width::display_width(&count_text);
                // +1 chrome for the closing quote after the query.
                let chrome = LEFT_MARGIN + BADGE_GAP + prefix_w + 1 + count_w;
                // +1 more for the ellipsis when truncating.
                let max_query = rule_width.saturating_sub(chrome + 1);
                let (query, ellipsis) = if max_query >= 1 {
                    let qw = crate::width::display_width(&s.query);
                    if qw > max_query {
                        (crate::width::truncate_to_width(&s.query, max_query), "…")
                    } else {
                        (s.query.clone(), "")
                    }
                } else {
                    (String::new(), "")
                };
                let text = format!(" Search '{}'{}{}", query, ellipsis, count_text);
                let cells = {
                    let mut cells = Vec::new();
                    push_str_cells(&mut cells, &text, &self.style_faint(Role::Muted));
                    cells
                };
                if LEFT_MARGIN + cells.len() + BADGE_GAP <= rule_width {
                    for (offset, cell) in cells.into_iter().enumerate() {
                        row[LEFT_MARGIN + offset] = cell;
                    }
                    LEFT_MARGIN + crate::width::display_width(&text)
                } else {
                    0
                }
            })
            .or_else(|| {
                history
                    .filter(|position| position.total > 0 && position.current <= position.total)
                    .map(|position| {
                        let text = format!(" History {}/{} ", position.current, position.total);
                        let cells = {
                            let mut cells = Vec::new();
                            push_str_cells(&mut cells, &text, &self.style_faint(Role::Muted));
                            cells
                        };
                        if LEFT_MARGIN + cells.len() + BADGE_GAP <= rule_width {
                            for (offset, cell) in cells.into_iter().enumerate() {
                                row[LEFT_MARGIN + offset] = cell;
                            }
                            LEFT_MARGIN + crate::width::display_width(&text)
                        } else {
                            0
                        }
                    })
            })
            .unwrap_or(0);

        let Some(name) = session_name else {
            return row;
        };
        if name.is_empty() {
            return row;
        }
        const RIGHT_MARGIN: usize = 2;
        const PILL_PADDING: usize = 2;
        const MIN_RULE_LEFT: usize = 8;
        let min_rule_left = MIN_RULE_LEFT.max(history_end.saturating_add(BADGE_GAP));
        let chrome = RIGHT_MARGIN + PILL_PADDING + min_rule_left;
        if rule_width <= chrome {
            return row;
        }
        let max_name_w = rule_width - chrome;
        let name_w = crate::width::display_width(name);
        let name_for_pill = if name_w <= max_name_w {
            name.to_string()
        } else if max_name_w <= 1 {
            "…".to_string()
        } else {
            let truncated = crate::width::truncate_to_width(name, max_name_w - 1);
            format!("{}…", truncated)
        };
        let pill_text = format!(" {} ", name_for_pill);
        let pill_w = crate::width::display_width(&pill_text);
        // Pill ends RIGHT_MARGIN cells from the right edge. Pill
        // start cell index (0-indexed) = rule_width - RIGHT_MARGIN -
        // pill_w. Saturating sub guards against arithmetic underflow
        // if a future budget tweak shrinks the chrome below right_margin.
        let pill_start = rule_width.saturating_sub(RIGHT_MARGIN + pill_w);
        let pill_style = CellStyle {
            fg: role(self.caps, Role::Border),
            bold: false,
            reverse: true,
            faint: false,
            bg: None,
        };
        let mut overlay_cells = Vec::new();
        push_str_cells(&mut overlay_cells, &pill_text, &pill_style);
        // Splice into `row` starting at pill_start. push_str_cells
        // emits continuation cells (width 0) for wide glyphs so the
        // overlay length already matches `pill_w` terminal columns;
        // a straight overwrite preserves cell_index == column.
        for (i, cell) in overlay_cells.into_iter().enumerate() {
            let idx = pill_start + i;
            if idx >= row.len() {
                break;
            }
            row[idx] = cell;
        }
        row
    }

    pub(super) fn build_middle_row(&self, line: &str, is_first: bool, shell: bool) -> Vec<Cell> {
        let mut row = Vec::new();
        let pad = CellStyle::default();
        if is_first {
            // Shell mode tints the chevron (and the leading `!` below) brand-purple.
            let chevron = self.style_for(if shell { Role::Shell } else { Role::Accent });
            push_str_cells(&mut row, self.caps.prompt_chevron(), &chevron);
        } else {
            push_str_cells(&mut row, "  ", &pad);
        }
        // In shell mode, paint ONLY the leading `!` purple; the command itself
        // keeps the default fg so it stays readable. `input_shell_mode` trims
        // leading whitespace, so honour the same trim here — otherwise `  !ls`
        // leaves the `!` untinted while the box around it is purple.
        if is_first && shell {
            let ws = line.len() - line.trim_start().len();
            if line[ws..].starts_with('!') {
                push_str_cells(&mut row, &line[..ws], &pad); // leading spaces, untinted
                push_str_cells(&mut row, "!", &self.style_for(Role::Shell));
                push_str_cells(&mut row, &line[ws + 1..], &pad);
                return row;
            }
        }
        push_str_cells(&mut row, line, &pad);
        row
    }

    pub(super) fn build_ghost_middle_row(&self, line: &str, is_first: bool) -> Vec<Cell> {
        let mut row = Vec::new();
        if is_first {
            push_str_cells(
                &mut row,
                self.caps.prompt_chevron(),
                &self.style_for(Role::Accent),
            );
        } else {
            push_str_cells(&mut row, "  ", &CellStyle::default());
        }
        push_str_cells(&mut row, line, &self.style_faint(Role::Muted));
        row
    }

    pub(super) fn build_menu_row(
        &self,
        name: &str,
        desc: &str,
        selected: bool,
        rule_width: usize,
        kind: crate::render::MenuKind,
    ) -> Vec<Cell> {
        // Directory picker rows render their own two-colour layout (path + a muted
        // "current" label right after it), so they don't share the right-aligned desc
        // path with TwoColumn.
        if let crate::render::MenuKind::DirectoryList = kind {
            return self.build_directory_menu_row(name, desc, selected, rule_width);
        }
        let mut row = Vec::new();
        // Both menu kinds hug the left edge — content prefixes (`▸ /`
        // or `+ `) carry the visual structure. The previous PAD_COL
        // outer indent compounded with inner format-string padding to
        // push the `▸` arrow 4 columns right of the rule edge, which
        // read as a wonky margin against the flush-left rule.
        let content = match kind {
            crate::render::MenuKind::SlashCommand => {
                // Pad by DISPLAY width, not char count: `/设为默认`
                // (5 chars, 9 cells) needs the same description
                // start column as `/添加` (3 chars, 5 cells), so
                // `{:<12}`'s char-count padding leaves CJK rows
                // pushed two cells to the right of their ASCII
                // neighbours. UnicodeWidthStr knows CJK glyphs are
                // 2 cells; compute and append spaces explicitly.
                // Annotate aliased commands as one row: `/session (new)`.
                // The stored item name stays canonical (`session`) for
                // insert/dispatch; only the visible label carries the alias.
                let display = crate::commands::command_display_name(name);
                let name_width = unicode_width::UnicodeWidthStr::width(display.as_str());
                let pad = 12usize.saturating_sub(name_width);
                let padded = format!("{}{}", display, " ".repeat(pad));
                if selected {
                    format!("▸ /{}  {}", padded, desc)
                } else {
                    format!("  /{}  {}", padded, desc)
                }
            }
            crate::render::MenuKind::AtMention => {
                // `+ <path>` for every row; selection is signalled by
                // reverse-video on the row, no extra arrow needed.
                if desc.is_empty() {
                    format!("+ {}", name)
                } else {
                    format!("+ {}  {}", name, desc)
                }
            }
            crate::render::MenuKind::Skill | crate::render::MenuKind::Action => {
                // Bare `<name>  <desc>` — no command prefix. Selection arrow
                // only. Pad by display width so CJK names align (same logic
                // as SlashCommand).
                let name_width = unicode_width::UnicodeWidthStr::width(name);
                let pad = 12usize.saturating_sub(name_width);
                let padded = format!("{}{}", name, " ".repeat(pad));
                if selected {
                    format!("▸ {}  {}", padded, desc)
                } else {
                    format!("  {}  {}", padded, desc)
                }
            }
            kind @ (crate::render::MenuKind::TwoColumn { .. }
            | crate::render::MenuKind::ModelPicker
            | crate::render::MenuKind::DirectoryList) => {
                let (row_prefix, selected_marker) = match kind {
                    crate::render::MenuKind::TwoColumn {
                        row_prefix,
                        selected_marker,
                    } => (row_prefix, selected_marker),
                    crate::render::MenuKind::ModelPicker
                    | crate::render::MenuKind::DirectoryList => ("", "▸"),
                    _ => unreachable!(),
                };
                // Name left-aligned, desc right-aligned. Rows fill the
                // full screen width so pad_row_to_width adds no trailing
                // spaces.  Optional selected_marker (show marker + space
                // on selected row, same-width space pad on others) and
                // row_prefix (prepended before name).
                let full_w = rule_width + PAD_COL * 2;
                let marker_w = unicode_width::UnicodeWidthStr::width(selected_marker);
                let indicator = if selected {
                    format!("{} ", selected_marker)
                } else {
                    " ".repeat(marker_w + 1) // marker + trailing space
                };
                let name = format!("{}{}", row_prefix, name);
                let indicator_w = marker_w + 1;
                let name_w = unicode_width::UnicodeWidthStr::width(name.as_str());
                if desc.is_empty() {
                    let rest = full_w.saturating_sub(indicator_w + name_w);
                    format!("{}{}{}", indicator, name, " ".repeat(rest))
                } else {
                    let sep: usize = 2;
                    // indicator_w + name + sep + desc must fit in full_w
                    let desc_w = unicode_width::UnicodeWidthStr::width(desc);
                    let avail = full_w.saturating_sub(indicator_w + sep);
                    if name_w + desc_w <= avail {
                        let pad = avail.saturating_sub(name_w + desc_w);
                        format!("{}{}{}{}", indicator, name, " ".repeat(pad + sep), desc)
                    } else {
                        let max_name = avail.saturating_sub(desc_w);
                        let truncated = crate::width::truncate_to_width(&name, max_name);
                        let truncated_w = unicode_width::UnicodeWidthStr::width(truncated.as_str());
                        let rest = full_w.saturating_sub(indicator_w + truncated_w + sep + desc_w);
                        format!(
                            "{}{}{}{}{}",
                            indicator,
                            truncated,
                            " ".repeat(sep),
                            desc,
                            " ".repeat(rest)
                        )
                    }
                }
            }
            crate::render::MenuKind::Plugin => {
                let name_width = unicode_width::UnicodeWidthStr::width(name);
                let pad = 12usize.saturating_sub(name_width);
                let padded = format!("{}{}", name, " ".repeat(pad));
                if selected {
                    format!("▸ {}  {}", padded, desc)
                } else {
                    format!("  {}  {}", padded, desc)
                }
            }
            crate::render::MenuKind::ProviderEndpoints => {
                if desc.is_empty() {
                    if selected {
                        format!("▸ {}", name)
                    } else {
                        format!("  {}", name)
                    }
                } else if selected {
                    format!("▸ {}  {}", name, desc)
                } else {
                    format!("  {}  {}", name, desc)
                }
            }
            crate::render::MenuKind::Marketplace | crate::render::MenuKind::PluginInfo => {
                if selected {
                    format!("▸ {}", name)
                } else {
                    format!("  {}", name)
                }
            }
            // SessionList only reaches `build_menu_row` for its header chrome
            // (title row + blank separators + bottom hint); the 2-line session
            // items are rendered by `build_session_menu_rows`. Indent the title
            // and hint by PAD_COL so they line up with the search box's left
            // edge (its `│` border also sits at PAD_COL). Blank separators stay
            // empty so no stray trailing spaces leak out.
            crate::render::MenuKind::SessionList => {
                if name.is_empty() {
                    String::new()
                } else {
                    format!("{}{}", " ".repeat(PAD_COL), name)
                }
            }
        };

        let is_plugin_mgr = matches!(
            kind,
            crate::render::MenuKind::Plugin
                | crate::render::MenuKind::Marketplace
                | crate::render::MenuKind::PluginInfo
                | crate::render::MenuKind::ProviderEndpoints
                | crate::render::MenuKind::ModelPicker
                | crate::render::MenuKind::SessionList
                | crate::render::MenuKind::DirectoryList
        );
        let mut style = if selected && !is_plugin_mgr {
            CellStyle {
                fg: None,
                bold: true,
                reverse: true,
                faint: false,
                bg: None,
            }
        } else if selected && is_plugin_mgr {
            // Match /resume's selected colour (Accent on dark / Brand on light)
            // so the highlight is consistent across the plugin + provider panels.
            self.session_highlight_style()
        } else {
            // Use terminal default fg (Secondary) instead of Muted
            // (SGR 90 / DarkGrey). Several iTerm2 dark presets render
            // bright-black at near-zero contrast against the bg, which
            // makes the entire menu list invisible. Visual hierarchy
            // here comes from the ▸ arrow + reverse-video on the
            // selected row, not from a colour-contrast distinction.
            self.style_for(Role::Secondary)
        };
        let is_uninstall = name == "Uninstall" || name == "卸载";
        if is_uninstall {
            style.fg = Some(crossterm::style::Color::Red);
        }
        let is_hint = name.starts_with('—') && name.ends_with('—');
        if is_hint {
            style = self.style_for(Role::Muted);
        }
        let is_add_marketplace = name == "+ Add Marketplace";
        if is_add_marketplace {
            if selected {
                style = self.style_bold(Role::Border);
            } else {
                style = self.style_for(Role::Secondary);
            }
        }
        let is_add_title = name == "Add Marketplace";
        if is_add_title {
            style = CellStyle {
                fg: None,
                bold: true,
                reverse: false,
                faint: false,
                bg: None,
            };
        }
        let is_muted = name == "Examples:" || name.starts_with("  ·");
        if is_muted {
            style = self.style_for(Role::Muted);
        }
        if selected && content.starts_with("▸ ") && is_plugin_mgr {
            // Arrow + text share the highlight colour (parity with /resume).
            push_str_cells_sgr(&mut row, "▸ ", style.clone());
            push_str_cells_sgr(&mut row, &content[4..], style.clone());
        } else {
            push_str_cells_sgr(&mut row, &content, style.clone());
        }

        if selected {
            let content_w = crate::width::display_width(&content);
            let right_pad = rule_width.saturating_sub(content_w);
            for _ in 0..right_pad {
                row.push(Cell {
                    ch: ' ',
                    style: style.clone(),
                    width: 1,
                });
            }
        }
        row
    }

    /// Directory picker row: `▸ <path>  <label>`. The optional "current" label sits
    /// right after the path in a muted grey, distinct from the path — not right-aligned
    /// to the far edge like TwoColumn metadata.
    pub(super) fn build_directory_menu_row(
        &self,
        name: &str,
        desc: &str,
        selected: bool,
        rule_width: usize,
    ) -> Vec<Cell> {
        let full_w = rule_width + PAD_COL * 2;
        let marker = "▸";
        let marker_w = unicode_width::UnicodeWidthStr::width(marker);
        let indicator_w = marker_w + 1;
        let indicator = if selected {
            format!("{} ", marker)
        } else {
            " ".repeat(indicator_w)
        };
        let name_style = if selected {
            self.session_highlight_style()
        } else {
            self.style_for(Role::Secondary)
        };
        // High-contrast cool slate-blue for the "current" label instead of
        // SGR-2 faint on the default fg (which dims to near-black on dark
        // consoles).
        let label_style = self.style_for(Role::Hint);

        let mut row = Vec::new();
        push_str_cells_sgr(&mut row, &indicator, name_style.clone());

        let name_w = unicode_width::UnicodeWidthStr::width(name);
        if desc.is_empty() {
            let avail = full_w.saturating_sub(indicator_w);
            let (shown, shown_w) = if name_w <= avail {
                (name.to_string(), name_w)
            } else {
                let t = crate::width::truncate_to_width(name, avail);
                let w = unicode_width::UnicodeWidthStr::width(t.as_str());
                (t, w)
            };
            push_str_cells_sgr(&mut row, &shown, name_style.clone());
            let rest = full_w.saturating_sub(indicator_w + shown_w);
            for _ in 0..rest {
                row.push(Cell {
                    ch: ' ',
                    style: name_style.clone(),
                    width: 1,
                });
            }
        } else {
            let sep = 2usize;
            let desc_w = unicode_width::UnicodeWidthStr::width(desc);
            let avail = full_w.saturating_sub(indicator_w);
            let max_name = avail.saturating_sub(sep + desc_w);
            let (shown_name, shown_name_w) = if name_w <= max_name {
                (name.to_string(), name_w)
            } else {
                let t = crate::width::truncate_to_width(name, max_name);
                let w = unicode_width::UnicodeWidthStr::width(t.as_str());
                (t, w)
            };
            push_str_cells_sgr(&mut row, &shown_name, name_style.clone());
            push_str_cells_sgr(&mut row, &" ".repeat(sep), name_style.clone());
            push_str_cells_sgr(&mut row, desc, label_style.clone());
            let used = indicator_w + shown_name_w + sep + desc_w;
            let rest = full_w.saturating_sub(used);
            for _ in 0..rest {
                row.push(Cell {
                    ch: ' ',
                    style: name_style.clone(),
                    width: 1,
                });
            }
        }
        row
    }

    pub(super) fn plugin_item_height(&self, desc: &str, rule_width: usize) -> usize {
        let (_status, description) = if let Some(idx) = desc.find("  ·  ") {
            (&desc[..idx], &desc[idx + 5..])
        } else {
            (desc, "")
        };
        if description.is_empty() {
            2
        } else {
            let avail_w = rule_width.saturating_sub(4).max(1);
            let chunks = crate::width::wrap_line_to_width(description, avail_w);
            1 + chunks.len().min(2).max(1)
        }
    }

    pub(super) fn build_plugin_menu_rows(
        &self,
        name: &str,
        desc: &str,
        selected: bool,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        let (status, description) = if let Some(idx) = desc.find("  ·  ") {
            (&desc[..idx], &desc[idx + 5..])
        } else {
            (desc, "")
        };

        let name_style = if selected {
            CellStyle {
                fg: None,
                bold: true,
                reverse: false,
                faint: false,
                bg: None,
            }
        } else {
            CellStyle::default()
        };

        let status_style = if selected {
            CellStyle {
                fg: None,
                bold: false,
                reverse: false,
                faint: true,
                bg: None,
            }
        } else {
            let mut s = self.style_for(Role::Secondary);
            s.faint = true;
            s
        };

        let is_installed = status.ends_with("(installed)")
            || status.ends_with("(已安装)")
            || status.ends_with("(User)")
            || status.ends_with("(user)")
            || status.ends_with("(用户)")
            || status.ends_with("(用户级)")
            || status.ends_with("(Project)")
            || status.ends_with("(project)")
            || status.ends_with("(项目)")
            || status.ends_with("(项目级)")
            || status.ends_with("(Local)")
            || status.ends_with("(local)")
            || status.ends_with("(本地)")
            || status.ends_with("(本地级)");
        let name_width = unicode_width::UnicodeWidthStr::width(name);
        let check_width = 2; // "✓ " or "  "
        let pad = 24usize.saturating_sub(name_width + check_width);
        let padded = format!("{}{}", name, " ".repeat(pad));
        let part_b = format!("  {}", status);

        let mut row1 = Vec::new();
        if selected {
            let border_style = self.style_for(Role::Border);
            push_str_cells_sgr(&mut row1, "▸ ", border_style);
        } else {
            push_str_cells_sgr(&mut row1, "  ", CellStyle::default());
        }

        if is_installed {
            let mut gray_style = self.style_for(Role::Muted);
            if selected {
                gray_style.bold = true;
            }
            push_str_cells_sgr(&mut row1, "✓ ", gray_style);
        } else {
            push_str_cells_sgr(&mut row1, "  ", CellStyle::default());
        }

        push_str_cells_sgr(&mut row1, &padded, name_style.clone());
        push_str_cells_sgr(&mut row1, &part_b, status_style);

        let part_a_w = 2 + 2 + crate::width::display_width(&padded);
        let content_w1 = part_a_w + crate::width::display_width(&part_b);
        let right_pad1 = rule_width.saturating_sub(content_w1);
        for _ in 0..right_pad1 {
            row1.push(Cell {
                ch: ' ',
                width: 1,
                style: if selected {
                    name_style.clone()
                } else {
                    CellStyle::default()
                },
            });
        }

        let mut style2 = self.style_for(Role::Secondary);
        style2.faint = true;
        let style2 = if selected {
            CellStyle {
                fg: None,
                bold: false,
                reverse: false,
                faint: true,
                bg: None,
            }
        } else {
            style2
        };

        let avail_w = rule_width.saturating_sub(4).max(1);
        let mut chunks = if description.is_empty() {
            vec![String::new()]
        } else {
            crate::width::wrap_line_to_width(description, avail_w)
        };

        if chunks.len() > 2 {
            chunks.truncate(2);
            let second_line = &chunks[1];
            let max_w = avail_w.saturating_sub(3).max(1);
            let mut truncated = crate::width::truncate_to_width(second_line, max_w);
            truncated.push_str("...");
            chunks[1] = truncated;
        }

        let mut rows = Vec::new();
        rows.push(row1);

        for chunk in chunks {
            let line_str = if chunk.is_empty() {
                String::new()
            } else {
                format!("    {}", chunk)
            };
            let mut row = Vec::new();
            push_str_cells_sgr(&mut row, &line_str, style2.clone());
            let content_w = crate::width::display_width(&line_str);
            let right_pad = rule_width.saturating_sub(content_w);
            for _ in 0..right_pad {
                row.push(Cell {
                    ch: ' ',
                    width: 1,
                    style: if selected {
                        style2.clone()
                    } else {
                        CellStyle::default()
                    },
                });
            }
            rows.push(row);
        }

        rows
    }

    /// Two-line renderer for a `/resume` session row. Simpler than
    /// `build_plugin_menu_rows`: row 1 is an optional `▸ ` marker (Border when
    /// selected, else spaces) + the session title in the terminal's default fg
    /// (bold when selected) — NO `✓`, NO name padding, NO installed/scope suffix
    /// logic (a session literally named "… (local)" must NOT get a check). Row 2
    /// is the whole metadata string (`"12 messages · 1 week ago"`) indented four
    /// spaces in the muted style.
    pub(super) fn build_session_menu_rows(
        &self,
        name: &str,
        desc: &str,
        selected: bool,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        // Selected title + marker use the theme-aware highlight colour (cyan on
        // dark, magenta on light); unselected rows stay in the terminal default.
        let name_style = if selected {
            self.session_highlight_style()
        } else {
            CellStyle::default()
        };

        // Row 1: PAD_COL indent + marker + highlighted title. The leading
        // PAD_COL puts the `▸` marker under the search box's `│` border (col 2),
        // and the 2-col marker slot puts the title at col 4 — flush with the
        // search box text and the metadata row below.
        let mut row1 = Vec::new();
        push_str_cells_sgr(&mut row1, &" ".repeat(PAD_COL), CellStyle::default());
        if selected {
            push_str_cells_sgr(&mut row1, "▸ ", self.session_highlight_style());
        } else {
            push_str_cells_sgr(&mut row1, "  ", CellStyle::default());
        }
        push_str_cells_sgr(&mut row1, name, name_style.clone());

        let content_w1 = PAD_COL + 2 + crate::width::display_width(name);
        let right_pad1 = rule_width.saturating_sub(content_w1);
        for _ in 0..right_pad1 {
            row1.push(Cell {
                ch: ' ',
                width: 1,
                style: CellStyle::default(),
            });
        }

        // Row 2: gray metadata, indented four spaces.
        let meta_style = self.style_for(Role::Muted);
        let line_str = if desc.is_empty() {
            String::new()
        } else {
            format!("    {}", desc)
        };
        let mut row2 = Vec::new();
        push_str_cells_sgr(&mut row2, &line_str, meta_style.clone());
        let content_w2 = crate::width::display_width(&line_str);
        let right_pad2 = rule_width.saturating_sub(content_w2);
        for _ in 0..right_pad2 {
            row2.push(Cell {
                ch: ' ',
                width: 1,
                style: if selected {
                    meta_style.clone()
                } else {
                    CellStyle::default()
                },
            });
        }

        vec![row1, row2]
    }

    pub(super) fn build_marketplace_menu_rows(
        &self,
        name: &str,
        desc: &str,
        selected: bool,
        rule_width: usize,
    ) -> Vec<Vec<Cell>> {
        let parts: Vec<&str> = desc.split('|').collect();
        let source = parts.get(0).copied().unwrap_or("");
        let available = parts.get(1).copied().unwrap_or("0");
        let installed = parts.get(2).copied().unwrap_or("0");
        let updated = parts.get(3).copied().unwrap_or("");

        let bullet = if selected { "▸ ● " } else { "  ● " };
        let bullet_style = if selected {
            self.style_for(Role::Accent)
        } else {
            self.style_for(Role::Muted)
        };

        let name_style = CellStyle {
            fg: None,
            bold: true,
            reverse: false,
            faint: false,
            bg: None,
        };

        let mut row1 = Vec::new();
        if selected {
            let border_style = self.style_for(Role::Border);
            push_str_cells_sgr(&mut row1, "▸ ", border_style.clone());
            push_str_cells_sgr(&mut row1, "● ", border_style);
        } else {
            push_str_cells_sgr(&mut row1, bullet, bullet_style);
        }
        push_str_cells_sgr(&mut row1, name, name_style.clone());
        let content_w1 = crate::width::display_width(bullet) + crate::width::display_width(name);
        let right_pad1 = rule_width.saturating_sub(content_w1);
        for _ in 0..right_pad1 {
            row1.push(Cell {
                ch: ' ',
                width: 1,
                style: CellStyle::default(),
            });
        }

        let mut style2 = self.style_for(Role::Secondary);
        style2.faint = true;

        let line2_str = format!("  {}", source);
        let mut row2 = Vec::new();
        push_str_cells_sgr(&mut row2, &line2_str, style2.clone());
        let content_w2 = crate::width::display_width(&line2_str);
        let right_pad2 = rule_width.saturating_sub(content_w2);
        for _ in 0..right_pad2 {
            row2.push(Cell {
                ch: ' ',
                width: 1,
                style: CellStyle::default(),
            });
        }

        let line3_str = format!(
            "  {} available • {} installed • Updated {}",
            available, installed, updated
        );
        let mut row3 = Vec::new();
        push_str_cells_sgr(&mut row3, &line3_str, style2.clone());
        let content_w3 = crate::width::display_width(&line3_str);
        let right_pad3 = rule_width.saturating_sub(content_w3);
        for _ in 0..right_pad3 {
            row3.push(Cell {
                ch: ' ',
                width: 1,
                style: CellStyle::default(),
            });
        }

        vec![row1, row2, row3]
    }
}
