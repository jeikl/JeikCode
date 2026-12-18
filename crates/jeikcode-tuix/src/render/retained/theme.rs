use super::*;

impl<W: Write + Send> RetainedRenderer<W> {
    pub(super) fn style_for(&self, r: Role) -> CellStyle {
        CellStyle {
            fg: role(self.caps, r),
            bold: false,
            reverse: false,
            faint: false,
            bg: None,
        }
    }

    pub(super) fn style_bold(&self, r: Role) -> CellStyle {
        CellStyle {
            fg: role(self.caps, r),
            bold: true,
            reverse: false,
            faint: false,
            bg: None,
        }
    }

    /// Paired foreground/background style for the user-input block.
    ///
    /// Both channels are explicit because Windows cannot currently answer the
    /// automatic background probe. If `Auto` falls back to the dark palette
    /// while the terminal is actually light, inheriting its dark default
    /// foreground would make the prompt unreadable on `PanelBg`.
    /// Returns `bg: None` when colours are disabled — the caller treats that as
    /// "no block, use the plain layout".
    pub(super) fn style_panel_bg(&self) -> CellStyle {
        CellStyle {
            fg: role(self.caps, Role::PanelFg),
            bg: role(self.caps, Role::PanelBg),
            bold: false,
            reverse: false,
            faint: false,
        }
    }

    /// Theme-aware muting via SGR 2 (faint). Renders the role's fg
    /// at ~50% intensity so secondary text reads as "subordinate"
    /// without picking a fixed gray that may collide with the user's
    /// terminal palette. Pair with `Role::Secondary` (no fg) to dim
    /// the terminal default fg — the canonical "muted hint" look that
    /// adapts across light/dark themes.
    pub(super) fn style_faint(&self, r: Role) -> CellStyle {
        CellStyle {
            fg: role(self.caps, r),
            bold: false,
            reverse: false,
            faint: true,
            bg: None,
        }
    }

    /// The bold highlight colour for the selected `/resume` session (title text,
    /// `▸` marker, and the search-box caret). Theme-aware per user request: cyan
    /// on dark, magenta on light — both pop against their background without
    /// needing a full reverse-video bar.
    pub(super) fn session_highlight_style(&self) -> CellStyle {
        CellStyle {
            fg: role(self.caps, Role::Brand),
            bold: true,
            reverse: false,
            faint: false,
            bg: None,
        }
    }

    pub(super) fn tool_bullet_style(&self) -> CellStyle {
        self.style_bold(Role::ToolName)
    }

    /// Build the cells for a spinner body row: `<frame> <label>`,
    /// flush-left at col 0 (no PAD_COL indent) so the frame glyph
    /// aligns with `❯` user echoes and `▸` tool calls in the same
    /// column. Used by the live spinner path to paint / re-paint
    /// the "in-progress" row each tick.
    pub(super) fn build_spinner_body_row(&self, frame: &str, label: &str) -> Vec<Cell> {
        let mut row = Vec::new();
        let frame_style = self.style_for(Role::Brand);
        push_str_cells(&mut row, frame, &frame_style);
        push_str_cells(&mut row, " ", &CellStyle::default());
        // Label (`Pondering… · 161ms`) shares the frame's brand hue so the whole
        // spinner reads as one colored unit. It was `Role::Secondary` (terminal-
        // default fg) after the 16-colour theme-adaptivity migration, which left the
        // text uncolored; `Brand` is a defined palette colour (theme-safe, same as the
        // glyph) so it restores the colour without hardcoding a raw SGR.
        let label_style = self.style_bold(Role::Brand);
        push_str_cells(&mut row, &scrub_controls(label), &label_style);
        row
    }

    pub(super) fn append_inflight_output(buf: &mut String, chunk: &str) {
        buf.push_str(chunk);
        if buf.len() <= Self::LIVE_TAIL_MAX_CHARS {
            return;
        }
        // `len - cap` is a raw byte offset and can land inside a CJK /
        // emoji scalar. Slicing there panics (`start byte index 2048 is
        // not a char boundary; it is inside '本'`) while live-tailing
        // bash stdout — the process then restore-terminals to home, so
        // the caret jumps to row 1 and keys look dead.
        let mut drain_to = buf.len() - Self::LIVE_TAIL_MAX_CHARS;
        while drain_to < buf.len() && !buf.is_char_boundary(drain_to) {
            drain_to += 1;
        }
        // Prefer a line boundary so the preview does not start mid-row,
        // but never drain the whole buffer: a long CLIXML / CJK line with
        // its only `\n` at the end would otherwise wipe the tail, shrink
        // the inflight strip, and fall back to CUP at row 1.
        let cut = match buf[drain_to..].find('\n') {
            Some(i) if drain_to + i + 1 < buf.len() => drain_to + i + 1,
            _ => drain_to,
        };
        buf.drain(..cut);
    }

    pub(super) fn live_tail_preview_lines(buf: &str) -> Vec<&str> {
        let mut lines: Vec<&str> = buf.lines().collect();
        if lines.len() > Self::LIVE_TAIL_MAX_LINES {
            let skip = lines.len() - Self::LIVE_TAIL_MAX_LINES;
            lines = lines[skip..].to_vec();
        }
        lines
    }

    pub(super) fn build_live_tail_rows(&self, buf: &str) -> Vec<Vec<Cell>> {
        let lines = Self::live_tail_preview_lines(buf);
        if lines.is_empty() {
            return Vec::new();
        }
        let unicode = self.caps.unicode_symbols;
        let bar = if unicode { "│ " } else { "| " };
        let border = self.style_for(Role::Border);
        let body = self.style_for(Role::Secondary);
        let screen_w = self.screen.width() as usize;
        let mut rows = Vec::with_capacity(lines.len());
        for line in lines {
            let mut row = Vec::new();
            push_str_cells(&mut row, bar, &border);
            let safe = scrub_controls(line);
            push_str_cells(&mut row, &safe, &body);
            rows.push(clip_cells_to_width(&row, screen_w.max(1)));
        }
        rows
    }

    /// Build prefixed rows where the first-row body has mixed styling:
    /// `name` in `name_style`, `detail` in `detail_style`. Continuation
    /// rows use `detail_style`. Falls back to `build_prefixed_rows` with
    /// `name_style` when detail is empty.
    pub(super) fn build_mixed_style_rows(
        &self,
        prefix: &str,
        prefix_style: &CellStyle,
        name: &str,
        name_style: &CellStyle,
        detail: &str,
        detail_style: &CellStyle,
        meta: &str,
        meta_style: &CellStyle,
        full_body: &str,
    ) -> Vec<Vec<Cell>> {
        // Downgrade decorative glyphs (the `●`/`▸` prefix + any in name/detail) on
        // non-unicode terminals — 1-col ASCII stand-ins preserve prefix_w alignment.
        let u = self.caps.unicode_symbols;
        let prefix_cow = crate::glyph::downgrade_glyphs(prefix, u);
        let name_cow = crate::glyph::downgrade_glyphs(name, u);
        let detail_cow = crate::glyph::downgrade_glyphs(detail, u);
        let meta_cow = crate::glyph::downgrade_glyphs(meta, u);
        let full_body_cow = crate::glyph::downgrade_glyphs(full_body, u);
        let (prefix, name, detail, meta, full_body) = (
            prefix_cow.as_ref(),
            name_cow.as_ref(),
            detail_cow.as_ref(),
            meta_cow.as_ref(),
            full_body_cow.as_ref(),
        );
        if detail.is_empty() {
            // No detail: append meta (if any) to name, all in name_style.
            let body = if meta.is_empty() {
                name.to_string()
            } else {
                format!("{}{}", name, meta)
            };
            return self.build_prefixed_rows(prefix, prefix_style, &body, name_style, None);
        }
        let w = (self.screen.width() as usize).saturating_sub(PAD_COL);
        if w == 0 {
            return Vec::new();
        }
        let prefix_w = crate::width::display_width(prefix);
        let first_budget = w.saturating_sub(prefix_w);
        let cont_pad: String = " ".repeat(prefix_w);
        let name_dw = crate::width::display_width(name);
        let detail_dw = crate::width::display_width(detail);
        let meta_dw = crate::width::display_width(meta);
        let mut rows = Vec::new();
        if name_dw + detail_dw + meta_dw <= first_budget {
            // Single-line: bold name + secondary detail + bold meta.
            let mut row = Vec::new();
            push_str_cells(&mut row, prefix, prefix_style);
            push_str_cells(&mut row, name, name_style);
            push_str_cells(&mut row, detail, detail_style);
            if !meta.is_empty() {
                push_str_cells(&mut row, meta, meta_style);
            }
            rows.push(row);
        } else {
            // Wrapping: first chunk splits at the name boundary; continuation
            // chunks are padded under the name. `full_body` excludes `meta`
            // (the ` · 12s` time anchor) — it's appended AFTER the wrapped body
            // below, matching the single-line order (name → detail → meta).
            let chunks: Vec<String> =
                crate::width::wrap_line_to_width(full_body, first_budget.max(1))
                    .into_iter()
                    .map(|c| c.to_string())
                    .collect();
            for (i, chunk) in chunks.iter().enumerate() {
                let mut row = Vec::new();
                let pad = CellStyle::default();
                if i == 0 {
                    push_str_cells(&mut row, prefix, prefix_style);
                    let chunk_dw = crate::width::display_width(chunk);
                    if chunk_dw <= name_dw {
                        push_str_cells(&mut row, chunk, name_style);
                    } else {
                        let name_part = crate::width::truncate_to_width(chunk, name_dw);
                        push_str_cells(&mut row, &name_part, name_style);
                        let rest = &chunk[name_part.len()..];
                        if !rest.is_empty() {
                            push_str_cells(&mut row, rest, detail_style);
                        }
                    }
                } else {
                    push_str_cells(&mut row, &cont_pad, &pad);
                    // Continuation chunks: track cumulative width so we know
                    // whether we're still within the tool name or past it.
                    let chunk_dw = crate::width::display_width(chunk);
                    let consumed_dw: usize = chunks[..i]
                        .iter()
                        .map(|c| crate::width::display_width(c))
                        .sum();
                    if consumed_dw + chunk_dw <= name_dw {
                        // Entire chunk is still within the tool name
                        push_str_cells(&mut row, chunk, name_style);
                    } else if consumed_dw < name_dw {
                        // Chunk straddles name/detail boundary
                        let name_remain = name_dw - consumed_dw;
                        let name_part = crate::width::truncate_to_width(chunk, name_remain);
                        push_str_cells(&mut row, &name_part, name_style);
                        let rest = &chunk[name_part.len()..];
                        if !rest.is_empty() {
                            push_str_cells(&mut row, rest, detail_style);
                        }
                    } else {
                        // Chunk is entirely past the tool name
                        push_str_cells(&mut row, chunk, detail_style);
                    }
                }
                rows.push(row);
            }
            // Append `meta` after the wrapped body. Appending it to the FIRST
            // row (as the old code did) overflowed the screen by meta's width —
            // the first chunk already fills `first_budget`, so `prefix + chunk +
            // meta` exceeds `w` and the terminal clips or re-wraps it, dropping
            // the `· 93.7s` time anchor on narrow windows. Put it on the last
            // row when it fits, otherwise on its own continuation row.
            if !meta.is_empty() {
                let last_w: usize = rows
                    .last()
                    .map(|r| r.iter().map(|c| c.width as usize).sum())
                    .unwrap_or(0);
                if last_w + meta_dw <= w {
                    if let Some(last) = rows.last_mut() {
                        push_str_cells(last, meta, meta_style);
                    }
                } else {
                    let mut row = Vec::new();
                    push_str_cells(&mut row, &cont_pad, &CellStyle::default());
                    // meta is typically " · 12s"; drop the leading space so it
                    // lines up under the body on its own row.
                    push_str_cells(&mut row, meta.trim_start(), meta_style);
                    rows.push(row);
                }
            }
        }
        rows
    }
}
