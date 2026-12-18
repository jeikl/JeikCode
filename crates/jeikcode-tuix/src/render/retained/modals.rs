use super::*;

impl<W: Write + Send> RetainedRenderer<W> {
    /// Single-entry-point for painting a full frame. Append-only
    /// model: body is also painted into screen cells (in addition to
    /// being emitted via `\n` for scrollback), so the cell-diff
    /// stays consistent when the footer shifts row position as body
    /// grows. Without this, the cell-diff would emit blanks at the
    /// rows where prior footer cells lived — wiping the body row
    /// we just wrote there.
    pub(super) fn paint_frame(&mut self) {
        self.paint_body_into_cells();
        self.paint_footer();
        // Overlay modal drawn on top of body+footer so the diff sees
        // the combined frame. When modal_overlay is None this is a no-op.
        if let Some(ref overlay) = self.modal_overlay {
            for (dy, row) in overlay.cells.iter().enumerate() {
                self.screen
                    .draw_row(overlay.y as usize + dy, overlay.x as usize, row);
            }
        }
    }

    /// Build a borderless `/diff` panel in the `/usage` house style: no box
    /// frame, no input box — a top rule (the separator that stands in for the
    /// input box's top border), the title, the content, a blank spacer, and a
    /// muted hint. The panel has a FIXED height (`win_height`, chosen per view —
    /// taller for the file detail) and renders inline where the input box sits,
    /// right after the conversation, so it follows the scrollback rather than
    /// pinning to the screen bottom. It slides up only when it can't fit below
    /// the body. `win_width` is ignored (laid out against the live screen width).
    pub(super) fn build_diff_panel_overlay(
        &self,
        title: &DiffPanelRow,
        rows: &[DiffPanelRow],
        footer: &str,
        _win_width: u16,
        win_height: u16,
    ) -> ModalOverlayState {
        let width = (self.screen.width() as usize).max(1);
        let screen_h = (self.screen.height() as usize).max(1);
        let muted = self.style_for(Role::Muted);

        let make_row = |src: &DiffPanelRow| -> Vec<Cell> {
            let mut target = vec![Cell::blank(); width];
            self.paint_diff_panel_row(&mut target, src);
            target
        };
        let blank_row = || vec![Cell::blank(); width];
        let rule_row = || -> Vec<Cell> {
            (0..width)
                .map(|_| Cell {
                    ch: '─',
                    style: muted.clone(),
                    width: 1,
                })
                .collect()
        };

        // Panel height, chosen by the caller (`DiffViewer::redraw` — the list,
        // loading and error views fit their content; the file-detail view uses a
        // tall ~75%-of-screen fixed height so a diff has room to scroll) and only
        // clamped to the live screen here. Chrome = 4 rows (rule, title, blank
        // spacer, hint); the rest is the content area. Bound to the screen so `y`
        // below can never push the panel off the bottom.
        let panel_h = (win_height as usize).clamp(1, screen_h);
        let content_cap = panel_h.saturating_sub(4);

        let mut cells: Vec<Vec<Cell>> = Vec::with_capacity(panel_h);
        // Row 0: the horizontal rule separating the panel from the conversation
        // above (stands in for the input box's top border).
        cells.push(rule_row());
        // Row 1: title (filename + counts, or "Uncommitted changes …").
        cells.push(make_row(title));
        // Content area, padded with blanks to the fixed height so the hint
        // always parks at the bottom edge of the panel.
        let mut used = 0usize;
        for row in rows.iter().take(content_cap) {
            cells.push(make_row(row));
            used += 1;
        }
        for _ in used..content_cap {
            cells.push(blank_row());
        }
        // Blank spacer + the muted key hint at the bottom of the fixed panel.
        cells.push(blank_row());
        let footer_row = DiffPanelRow::new(vec![DiffPanelSpan::new(footer, DiffPanelTone::Muted)]);
        cells.push(make_row(&footer_row));
        cells.truncate(panel_h);

        // Anchor inline where the input box sits (right after the body); slide up
        // only when the fixed-height panel can't fit below the body.
        let body_bottom = self.body_bottom_row() as usize;
        let y = body_bottom.min(screen_h.saturating_sub(cells.len())) as u16;
        ModalOverlayState { cells, x: 0, y }
    }

    /// Paint one `/diff` row into a pre-sized, full-width blank `target`. The
    /// row carries a one-column left pad, then its themed spans. Selection is
    /// conveyed purely by span colour (`DiffPanelTone::Highlight`, the same
    /// theme-aware foreground the `/resume` picker uses) — no reverse-video bar.
    pub(super) fn paint_diff_panel_row(&self, target: &mut Vec<Cell>, row: &DiffPanelRow) {
        let total_width = target.len();
        if total_width == 0 {
            return;
        }
        let mut content: Vec<Cell> = Vec::with_capacity(total_width);
        content.push(Cell::blank());

        for span in &row.spans {
            let style = if matches!(span.tone, DiffPanelTone::Highlight) {
                self.session_highlight_style()
            } else {
                let role = match span.tone {
                    DiffPanelTone::Default => Role::Secondary,
                    DiffPanelTone::Muted => Role::Muted,
                    DiffPanelTone::Brand => Role::Brand,
                    DiffPanelTone::Add => Role::DiffAdd,
                    DiffPanelTone::Remove => Role::DiffRemove,
                    DiffPanelTone::Warning => Role::Warning,
                    // Handled above; the compiler needs an exhaustive arm.
                    DiffPanelTone::Highlight => Role::Accent,
                };
                if span.bold {
                    self.style_bold(role)
                } else {
                    self.style_for(role)
                }
            };
            let safe = scrub_controls(&span.text);
            for ch in safe.chars() {
                if matches!(ch, '\n' | '\r') {
                    continue;
                }
                if ch == '\t' {
                    let spaces = crate::render::cell::SOFT_TAB_WIDTH
                        .min(total_width.saturating_sub(content.len()));
                    for _ in 0..spaces {
                        content.push(Cell {
                            ch: ' ',
                            style: style.clone(),
                            width: 1,
                        });
                    }
                    continue;
                }
                let width = crate::width::cell_char_width(ch).unwrap_or(1);
                if width == 0 || content.len().saturating_add(width) > total_width {
                    continue;
                }
                content.push(Cell {
                    ch,
                    style: style.clone(),
                    width: width as u8,
                });
                for _ in 1..width {
                    content.push(Cell::continuation());
                }
            }
        }
        while content.len() < total_width {
            content.push(Cell::blank());
        }
        content.truncate(total_width);
        *target = content;
    }
}
