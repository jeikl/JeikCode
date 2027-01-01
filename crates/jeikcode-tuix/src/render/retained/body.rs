use super::*;

impl<W: Write + Send> RetainedRenderer<W> {
    /// Render (or re-render) the in-flight tool-call body text using
    /// `icon` as the prefix, with proper multi-line wrapping via
    /// `push_body_prefixed`. Removes any previously rendered inflight
    /// tool lines from `body_lines` first so the spinner animation
    /// replaces in-place rather than accumulating rows.
    /// Last N lines of live tool stdout, each prefixed with a left border so
    /// the strip reads as a terminal panel (OpenCode BlockTool). Capped so
    /// growing output does not change the inflight row count after fill —
    /// in-place rewrite requires a stable height.
    pub(super) const LIVE_TAIL_MAX_LINES: usize = 8;

    pub(super) const LIVE_TAIL_MAX_CHARS: usize = 4096;

    /// Pad a partially-built row with blank default-style cells until it
    /// spans `target_w` display columns. Footer rows MUST be padded before
    /// `draw_row` — otherwise stale body cells (welcome banner /provider
    /// hint, previous turn text scrolled up through DECSTBM, etc.) bleed
    /// through past the footer text on both iTerm2 and Terminal.app.
    /// Our screen cell model doesn't track bytes written via
    /// `emit_body_line_inner` (direct stdout), so the diff can't detect
    /// the staleness and won't emit erase bytes unless we write explicit
    /// blanks here.
    pub(super) fn pad_row_to_width(row: &mut Vec<Cell>, target_w: usize, style: CellStyle) {
        let cur: usize = row.iter().map(|c| c.width as usize).sum();
        if cur >= target_w {
            return;
        }
        let blank = Cell {
            ch: ' ',
            style,
            width: 1,
        };
        for _ in cur..target_w {
            row.push(blank.clone());
        }
    }

    /// Maximum task rows shown in the footer process panel (overflow moves to
    /// `/tasks`, keeping the composer usable on short terminals).
    pub(super) const MAX_TASK_PANEL_ROWS: usize = 3;

    /// Append-only model: copy the body_lines tail into screen.cells
    /// at rows `[0, body_rows_on_screen)`. Width-clipped to the screen
    /// width. Mirrors the geometry math in `paint_footer` so the
    /// body+footer together exactly span `[0, body_rows + total_rows)`.
    pub(super) fn paint_body_into_cells(&mut self) {
        let w = self.screen.width() as usize;
        let h = self.screen.height() as usize;
        if h == 0 || w == 0 || self.body_lines.is_empty() {
            return;
        }
        let footer_rows = self.current_footer_rows();
        let body_height = h.saturating_sub(footer_rows);
        if body_height == 0 {
            return;
        }
        let display_total = self.body_display_total();
        // Anything before `scrolled_off` already lives in native
        // scrollback and must not be re-painted into the viewport.
        if self.scrolled_off >= display_total {
            return;
        }
        let body_width = self.screen.width() as usize;
        // Permanent transcript rows are top-anchored at `scrolled_off`:
        // the terminal row at the top of the viewport MUST correspond
        // to `body_lines[scrolled_off]`, because the next bottom-row LF
        // promotes that physical row and advances `scrolled_off` by one.
        //
        // A live spinner is transient and bypasses the permanent body's
        // eager overflow-LF path. When the permanent body already fills
        // `body_height`, appending the spinner (and optional spacer) can
        // therefore make the retained tail longer than the viewport. Do
        // not tail-anchor that overfull model: doing so shifts the physical
        // top past `scrolled_off`, so the next permanent push records the
        // wrong row as promoted and can duplicate or lose transcript rows.
        //
        // Instead, overlay the transient strip in the final visible slots.
        // Any covered permanent tail rows remain in `body_lines` and are
        // restored by the next paint after the spinner is cleared.
        //
        // The in-flight tool strip (`render_inflight_tool` → `inflight_tool_rows`)
        // is the SAME kind of transient bottom-anchored overlay: it is written
        // by a raw in-place path that positions itself at `body_bottom_row()`.
        // It must be counted here too, otherwise a footer-height change while a
        // tool animates — newly common in v5.0.3, where the pending-messages /
        // subtask panels grow and shrink the footer mid-turn — top-anchors the
        // overfull body and DROPS the strip's tail rows from this cell model.
        // paint would then disagree with the raw write about where (or whether)
        // the strip is, leaving a ghost copy of the strip block on screen (the
        // reported "渲染重叠"). The two are mutually exclusive (the live spinner
        // only runs when no tool is in flight), so an `else` is sufficient.
        let transient_rows = self.body_transient_rows(display_total, body_height);
        let permanent_end = display_total.saturating_sub(transient_rows);
        let permanent_slots = body_height.saturating_sub(transient_rows);
        let permanent_visible = permanent_end.saturating_sub(self.scrolled_off);
        self.live_spinner_tail_compacted =
            transient_rows > 0 && permanent_visible > permanent_slots;
        let compact_for_user_input = self.status.user_input.is_some()
            && !self.force_continuous_body_projection
            && transient_rows == 0
            && permanent_visible > permanent_slots;
        self.user_input_tail_compacted = compact_for_user_input;

        // Clone before drawing — `screen.draw_row` takes &mut self.screen
        // and direct iteration would otherwise double-borrow.
        //
        // A permanent-only viewport must stay continuous from `scrolled_off`:
        // the next overflow LF promotes physical row 0 and advances that
        // logical boundary by one. Footer growth can make the retained body
        // temporarily taller than its new capacity; in that case omit the
        // newest tail rather than creating a non-contiguous projection.
        //
        // A live spinner is different: it is transient and must keep the
        // newest permanent tail visible beneath the pinned logical top. The
        // resulting middle omission is recorded by
        // `live_spinner_tail_compacted` and restored before any permanent push.
        let mut rows: Vec<Vec<Cell>> = if permanent_visible <= permanent_slots {
            self.body_lines[self.scrolled_off..permanent_end].to_vec()
        } else if permanent_slots == 0 {
            Vec::new()
        } else if transient_rows == 0 && !compact_for_user_input {
            let continuous_end = self
                .scrolled_off
                .saturating_add(permanent_slots)
                .min(permanent_end);
            self.body_lines[self.scrolled_off..continuous_end].to_vec()
        } else {
            // Pin only physical row 0 (`body_lines[scrolled_off]`, required
            // for overflow-LF alignment) and draw the newest
            // `permanent_slots - 1` rows below it. The transient omission is
            // thus confined to the OLDEST middle rows, never the recent tail.
            //
            // A prior version kept a large old prefix plus only the two
            // newest rows, which dropped the recent middle — e.g. the user's
            // own echo once a tool committed rows after it — so a just-
            // submitted prompt disappeared until the turn finished. Tail-
            // anchoring the remainder keeps that recent context on screen.
            let prefix_slots = 1usize.min(permanent_slots);
            let tail_slots = permanent_slots.saturating_sub(prefix_slots);
            let prefix_end = self.scrolled_off.saturating_add(prefix_slots);
            let tail_start = permanent_end.saturating_sub(tail_slots);
            let mut visible = self.body_lines[self.scrolled_off..prefix_end].to_vec();
            visible.extend_from_slice(&self.body_lines[tail_start..permanent_end]);
            visible
        };
        if transient_rows > 0 {
            rows.extend_from_slice(&self.body_lines[display_total - transient_rows..display_total]);
        }
        // Top-anchor the startup / initial screen so the welcome banner and
        // early turns grow downward from row 1 instead of leaving a large
        // blank gap above the logo. Once the transcript has scrolled into
        // native scrollback (`scrolled_off > 0`), short tail projections
        // bottom-anchor: when a dock panel (todo / processes) collapses after
        // a turn, the content hugs the composer instead of leaving a blank
        // middle gap.
        let painted = rows.len();
        let row_offset = if self.body_bottom_anchored() {
            body_height.saturating_sub(painted)
        } else {
            0
        };
        for (i, row) in rows.iter().enumerate() {
            let clipped = clip_cells_to_width(row, body_width);
            self.screen.draw_row(row_offset + i, 0, &clipped);
        }
        // Clear both the top padding (when the transcript is shorter than the
        // body area) and any rows left over from a previously taller footer
        // or a shrinking body projection.
        let blank_row = vec![Cell::blank(); w.min(body_width)];
        for r in 0..row_offset {
            self.screen.draw_row(r, 0, &blank_row);
        }
        for r in (row_offset + painted)..body_height {
            self.screen.draw_row(r, 0, &blank_row);
        }
    }

    /// Whether short body projections hug the composer. Before the transcript
    /// has ever scrolled (`scrolled_off == 0`), rows stay top-anchored so the
    /// startup welcome banner starts at the top of the screen; once scrollback
    /// exists, short projections bottom-anchor so dock collapses hug the
    /// composer instead of leaving a blank middle gap.
    pub(super) fn body_bottom_anchored(&self) -> bool {
        self.scrolled_off > 0
    }

    fn menu_hides_input_box(&self) -> bool {
        matches!(
            self.menu.as_ref().map(|m| m.kind),
            Some(
                crate::render::MenuKind::Plugin
                    | crate::render::MenuKind::Marketplace
                    | crate::render::MenuKind::PluginInfo
                    | crate::render::MenuKind::ProviderEndpoints
                    | crate::render::MenuKind::ModelPicker
                    | crate::render::MenuKind::SessionList
                    | crate::render::MenuKind::DirectoryList
            )
        )
    }

    /// Number of logical rows that participate in the body projection. Modal
    /// footers that replace the composer ignore a trailing blank design row.
    fn body_display_total(&self) -> usize {
        let total = self.body_lines.len();
        let hide_input_box = self.menu_hides_input_box();
        let has_trailing_empty = total > 0 && self.body_lines[total - 1].is_empty();
        if hide_input_box && has_trailing_empty {
            total - 1
        } else {
            total
        }
    }

    /// Number of transient tail rows (live spinner / in-flight tool strip) that
    /// overlay the bottom of the body projection.
    fn body_transient_rows(&self, display_total: usize, body_height: usize) -> usize {
        if self.scrolled_off >= display_total {
            return 0;
        }
        if self.live_spinner_active {
            1 + usize::from(self.live_spinner_spacer_active)
        } else {
            self.inflight_tool_rows
        }
        .min(display_total.saturating_sub(self.scrolled_off))
        .min(body_height)
    }

    /// Map a logical `body_lines` index to its 1-indexed physical row on the
    /// current frame, or `None` when the row is outside the visible body area
    /// (including rows omitted by the compacted transient-tail projection).
    /// Mirrors `paint_body_into_cells`'s top/bottom anchoring and compaction.
    pub(super) fn body_row_for_index(&self, idx: usize) -> Option<u16> {
        let h = self.screen.height() as usize;
        let footer_rows = self.current_footer_rows();
        let body_height = h.saturating_sub(footer_rows);
        if body_height == 0 {
            return None;
        }
        let display_total = self.body_display_total();
        if self.scrolled_off >= display_total || idx < self.scrolled_off || idx >= display_total {
            return None;
        }
        let transient_rows = self.body_transient_rows(display_total, body_height);
        let permanent_end = display_total - transient_rows;
        let permanent_slots = body_height.saturating_sub(transient_rows);
        let permanent_visible = permanent_end.saturating_sub(self.scrolled_off);
        let compact_for_user_input = self.status.user_input.is_some()
            && !self.force_continuous_body_projection
            && transient_rows == 0
            && permanent_visible > permanent_slots;

        let (position, painted) = if idx >= permanent_end {
            // Transient overlay rows always trail the painted permanent rows.
            let permanent_painted = if permanent_visible <= permanent_slots {
                permanent_visible
            } else if permanent_slots == 0 {
                0
            } else if transient_rows == 0 && !compact_for_user_input {
                permanent_slots.min(permanent_visible)
            } else {
                permanent_slots
            };
            (
                permanent_painted + (idx - permanent_end),
                permanent_painted + transient_rows,
            )
        } else if permanent_visible <= permanent_slots {
            (idx - self.scrolled_off, permanent_visible + transient_rows)
        } else if permanent_slots == 0 {
            return None;
        } else if transient_rows == 0 && !compact_for_user_input {
            let vis = idx - self.scrolled_off;
            let painted = permanent_slots.min(permanent_visible);
            if vis >= painted {
                return None;
            }
            (vis, painted)
        } else {
            // Match the compacted layout in `paint_body_into_cells`: pin the
            // logical top row for overflow-LF alignment, then draw the newest
            // permanent tail above the transient rows. Rows omitted from this
            // projection cannot be rewritten in place.
            let prefix_slots = 1usize.min(permanent_slots);
            let tail_slots = permanent_slots.saturating_sub(prefix_slots);
            let tail_start = permanent_end - tail_slots;
            let painted = permanent_slots + transient_rows;
            if idx == self.scrolled_off {
                (0, painted)
            } else if tail_slots > 0 && idx >= tail_start && idx < permanent_end {
                (prefix_slots + (idx - tail_start), painted)
            } else {
                return None;
            }
        };
        let row_offset = if self.body_bottom_anchored() {
            body_height.saturating_sub(painted)
        } else {
            0
        };
        Some((row_offset + position + 1) as u16)
    }

    /// 1-indexed row where the LAST EXISTING body row sits on
    /// screen. `0` means "no body rows on screen yet" — callers
    /// that operate on the existing tail (live spinner update,
    /// commit_inflight_tool erase, etc.) should treat 0 as
    /// "nothing to do".
    ///
    /// Append-only model: body grows downward from row 1 until it hits the
    /// viewport cap (`h - footer_rows`); past that, the terminal's native
    /// scrollback absorbs new rows. Before scrollback exists (`scrolled_off ==
    /// 0`) the last row sits at `min(visible_body_len, cap)`; afterwards short
    /// projections bottom-anchor at `cap`.
    pub(super) fn body_bottom_row(&self) -> u16 {
        let h = self.screen.height() as usize;
        let footer_rows = self.current_footer_rows();
        let cap = h.saturating_sub(footer_rows);
        let visible_len = self.body_lines.len().saturating_sub(self.scrolled_off);
        if visible_len == 0 {
            0
        } else if self.body_bottom_anchored() {
            cap as u16
        } else {
            visible_len.min(cap) as u16
        }
    }

    /// 1-indexed row where the NEXT body emit would land. When the
    /// visible body still has room, this is `visible_body_len + 1`.
    /// Once the visible body fills the viewport, this saturates at the
    /// cap so the LF in `emit_body_line_inner` triggers terminal-native
    /// scrolling (the oldest visible row promotes to scrollback).
    pub(super) fn next_body_emit_row(&self) -> u16 {
        let h = self.screen.height() as usize;
        let footer_rows = self.current_footer_rows();
        let cap = h.saturating_sub(footer_rows);
        let visible_len = self.body_lines.len().saturating_sub(self.scrolled_off);
        (visible_len + 1).min(cap) as u16
    }

    /// Append-only model: emit one body row via the
    /// "CUP-to-footer-top → erase-to-end-of-screen → write-row + LF"
    /// cycle. The cursor before this call is somewhere inside the
    /// footer (parked there by the last `paint_footer` →
    /// `render_diff`), so we use ABSOLUTE CUP — relative moves would
    /// land at the wrong row.
    ///
    /// The `bottom` parameter is retained for source compatibility
    /// with callers (`push_body_row`, `resume_from_external` body
    /// re-emit) but unused in the new model — position is computed
    /// from `body_lines.len()` and the screen geometry.
    ///
    /// `skip_body_scroll_count` is consumed (decremented) so callers
    /// that set it stay backwards-compatible, but the value no
    /// longer changes behaviour: in append-only mode, popping rows
    /// from `body_lines` (the trigger that arms `skip_body_scroll_count`
    /// in `commit_inflight_tool`) naturally shrinks the body region,
    /// and subsequent pushes naturally fill the freed slots via the
    /// next `paint_frame` cell-diff.
    /// The field will be deleted in a follow-up cleanup commit.
    pub(super) fn emit_body_line_inner(&mut self, row: &[Cell], _bottom: u16) {
        if self.skip_body_scroll_count > 0 {
            self.skip_body_scroll_count -= 1;
        }
        // A legacy-conhost resize first rebuilds the retained model without
        // terminal I/O. A bounded physical-row suffix is emitted once after
        // the semantic replay completes.
        // 仅在弹窗或替换输入框的模态菜单打开时延后物理换行/scrollback 推进；
        // 非模态底部补全菜单（如斜杠命令执行 `/whoami` 时仍停留在 state 中）必须继续推进 scrollback，
        // 避免被顶出的正文行丢失。
        let modal_menu_open = self.menu_hides_input_box();
        if (self.replaying && (self.caps.legacy_conhost || self.history_replay_max_rows.is_some()))
            || self.initial_history_replay_active
            || self.modal_overlay.is_some()
            || modal_menu_open
        {
            if self.modal_overlay.is_some() || modal_menu_open {
                self.body_screen_synced = false;
                self.dirty = true;
            }
            return;
        }
        let h = self.screen.height() as usize;
        let footer_rows = self.current_footer_rows();
        if h == 0 {
            return;
        }
        let cap = h.saturating_sub(footer_rows);
        if cap == 0 {
            // Footer fills the entire viewport — no room for body.
            return;
        }
        let visible_before = self.body_lines.len().saturating_sub(self.scrolled_off);
        if visible_before < cap && !self.force_physical_body_emit {
            // The row fits in the bottom-anchored body area without native
            // scrolling. Let the coalesced paint_frame re-anchor the whole
            // transcript (and its top padding) in one diff.
            self.body_screen_synced = false;
            self.dirty = true;
            return;
        }
        if !self.force_physical_body_emit && !self.body_screen_synced {
            // An overflow LF scrolls whatever is physically on the terminal.
            // Flush the bottom-anchored body projection first so the oldest
            // visible content row — not a blank top padding row or an unpainted
            // row — is promoted into native scrollback.
            self.paint_frame();
            self.flush_frame();
            self.body_screen_synced = true;
        }
        // Live scrollback feed: when this push would put body_lines.len()
        // above the visible cap, the oldest currently-visible row must
        // leave the viewport. Without help, the cell-diff just overwrites
        // it in place — the row vanishes without ever entering the host
        // terminal's native scrollback, so `cmd+↑` / mouse-wheel during
        // the session show nothing above the jeikcode frame.
        //
        // Fix: position the cursor at the absolute last screen row and
        // emit LF. Terminals interpret LF at the bottom row as "scroll
        // the entire visible area up by 1, the row that was at the top
        // enters scrollback, the bottom row becomes blank". The cursor
        // lands at (h, 1) afterwards.
        //
        // The internal cells / prev_cells cache must mirror this
        // shift, otherwise the next paint_frame's cell-diff treats the
        // shift as "the whole frame moved" and emits a redundant
        // full-frame redraw. `screen.shift_prev_up(1)` performs the
        // same logical rotate on prev_cells so the diff stays small
        // (only the slot where the new body row lands plus the freshly
        // re-laid-out footer differ).
        //
        // `visible_len >= cap` is the entry condition because
        // `push_body_row` calls `emit_body_line_inner` BEFORE pushing
        // the new row. With visible_len == cap-1, the push lands at
        // visible-index cap-1 (still inside the visible region). With
        // visible_len == cap, the push would land at visible-index cap
        // (just past the visible region) — at that exact moment the
        // oldest visible row (`body_lines[scrolled_off]`) needs to
        // scroll out.
        //
        // `visible_len = body_lines.len() - scrolled_off` (NOT raw
        // `body_lines.len()`): rows at indices `< scrolled_off` already
        // live in native scrollback from a prior overflow LF. Using raw
        // len conflates them with visible rows and double-promotes the
        // front of `body_lines` after a tail pop (spinner clear,
        // approval pop, ...) — exact mechanism of the user-reported
        // "duplicate rows in scrollback" bug. See the `scrolled_off`
        // field doc for the full write-up.
        let mut visible_len = self.body_lines.len().saturating_sub(self.scrolled_off);
        let overflow_initial = visible_len >= cap;
        crate::tuix_trace!(
            "BEMIT",
            "len={} scrolled_off={} cap={} visible_len={} overflow={}",
            self.body_lines.len(),
            self.scrolled_off,
            cap,
            visible_len,
            overflow_initial
        );
        // Catch-up loop, not a single `if`: when `current_footer_rows()`
        // GROWS between two pushes (slash menu opens, multi-line input
        // wrap, attachment chip appears), `cap` shrinks but `visible_len`
        // doesn't — the prior bottom body rows are now logically under
        // the new footer strip yet still counted as visible. A single LF
        // (the original behaviour) only promotes ONE row, leaving
        // `visible_len = cap + N - 1` after the push. Net effect: the
        // direct write below lands at `target_1idx = visible_len + 1`,
        // which is BEYOND `cap` and stomps the footer/prompt cells.
        // Reproducer per BPUSH/BEMIT trace: at slash-menu open + Enter,
        // footer grows 4→7, cap shrinks 64→61, every /whoami push
        // emitted at `target_1idx=64` overlapping rows 62/63/64 of the
        // footer — visible as the screenshot's `❯ /whoami@csdn.net`
        // (the `cuizk@csdn.net` body row leaked into the user-echo
        // row's cells). LFing until `visible_len < cap` promotes the
        // exact excess to scrollback in one shot.
        let mut overflow_iters = 0u32;
        while visible_len >= cap {
            overflow_iters += 1;
            crate::trace::pulse(
                "BEMIT",
                "overflow_lf_loop",
                format_args!(
                    "iter={} visible_len={} cap={} scrolled_off={} h={}",
                    overflow_iters, visible_len, cap, self.scrolled_off, h
                ),
            );
            let scroll_seq = format!("\x1b[{};1H\n", h);
            let _ = self.out.write_all(scroll_seq.as_bytes());
            self.screen.shift_prev_up(1);
            // The just-LFed row (front of the visible window) now lives
            // in native scrollback. Advance the marker so subsequent
            // pushes don't treat it as visible — and don't re-promote
            // it on the next overflow LF after an intervening tail pop.
            self.scrolled_off = self.scrolled_off.saturating_add(1);
            // The whole-viewport scroll just lifted the footer up one row;
            // flag it so the render worker repaints the footer this tick
            // (see `take_pending_scroll_flush`) instead of waiting ~5ms for
            // the event loop's deferred FlushDeferred.
            self.pending_scroll_flush = true;
            visible_len -= 1;
        }
        let mut invalidate_from = visible_len;
        if overflow_iters > 0
            && !self.force_physical_body_emit
            && !self.replaying
            && self.last_painted_footer_rows > 0
        {
            // 当临时 footer（steer 提示、待办/任务面板、斜杠菜单等）先于本次 push
            // 重绘并覆盖底部正文行时，上面的 `\x1b[h;1H\n` 会把旧 footer 像素上移进
            // 正文可视区。继续写入新行或上滚前，必须先用 `body_lines` 恢复这些行，
            // 否则临时提示会被永久滚入终端 scrollback 并吞掉原本的工具名行。
            let prev_body_height = h.saturating_sub(self.last_painted_footer_rows);
            let restore_start = prev_body_height.saturating_sub(overflow_iters as usize);
            if restore_start < visible_len {
                let mut restore_bytes = Vec::new();
                for r in restore_start..visible_len {
                    if let Some(body_row) = self.body_lines.get(self.scrolled_off + r) {
                        use std::fmt::Write as _;
                        let mut prefix = String::new();
                        let _ = write!(prefix, "\x1b[{};1H\x1b[K", r + 1);
                        restore_bytes.extend_from_slice(prefix.as_bytes());
                        restore_bytes.extend_from_slice(&serialize_row(body_row));
                    }
                }
                if !restore_bytes.is_empty() {
                    let _ = self.out.write_all(&restore_bytes);
                    invalidate_from = restore_start;
                }
            }
        }
        // 1-indexed row where the NEW body line should land on the
        // physical terminal. After the catch-up loop above
        // `visible_len < cap` always holds, so `visible_len + 1 ≤ cap`
        // is the next-empty body slot in both cases (loop ran ⇒
        // post-loop vl = cap-1, +1 = cap, matches the pre-refactor
        // overflow branch; loop didn't run ⇒ vl unchanged, +1 = the
        // natural append slot just under the existing tail). One
        // formula, no branch.
        //
        // The pre-refactor `if overflow { cap }` arm was load-bearing
        // against a regression where writing at `cap + 1` left a
        // ghost glyph below the body — the unified formula keeps that
        // fix intact. See `retained_overflow_does_not_duplicate_last_body_row`.
        let target_1idx = (visible_len + 1) as u16;
        // CUP to target → EL (`\x1b[K`, erase ONLY the target line),
        // NOT ED 0 (`\x1b[0J`, which also erases every footer row below
        // it). The footer is fully owned by the synchronized
        // `render_diff` path: `invalidate_rows_from(footer_top_0idx)`
        // below sentinels every row from here to the screen bottom, so
        // the next `flush_deferred` repaints the whole footer region
        // inside its DECSET 2026 envelope regardless of physical
        // pre-state — the ED 0 erase was REDUNDANT with that repaint.
        // Its only observable effect was a blank-input-box frame between
        // this eager direct write and the ≤5ms deferred repaint: during
        // streaming (a body line every few ms) the box strobes, very
        // visible on low-latency GPU terminals (the wezterm "输入框一直
        // 在闪动" report). Erasing just the target line keeps the new
        // body row's slot clean (no ghost tail) while leaving the footer
        // pixels untouched until the diff atomically repaints them. Same
        // lesson as `commit_inflight_tool` (per-row EL, never ED, so the
        // input box never vanishes). Pre-format into one buffer so the
        // write hits stdout as one call — the chunk-counting test
        // harness asserts on chunk boundaries.
        let seq = format!("\x1b[{};1H\x1b[K", target_1idx);
        let _ = self.out.write_all(seq.as_bytes());
        // Write the body row at target, then LF. The LF advances cursor
        // within the screen (no scroll) because target is always
        // strictly less than `h` (cap < h since footer_rows >= 1).
        let bytes = serialize_row(row);
        let _ = self.out.write_all(&bytes);
        let _ = self.out.write_all(b"\n");
        self.park_physical_cursor();
        // ED 0 above blanked the physical terminal from `target_1idx`
        // down — but `screen.prev_cells` still holds whatever was there
        // last frame. Without resyncing, the next `render_diff` may
        // suppress a patch for a row whose newly-laid-out cells happen
        // to be byte-equal to the now-stale prev cells (the classic
        // case: the new footer's top_rule lining up with the old
        // footer's bot_rule — both are full rows of `─` in identical
        // style, so the diff sees "no change" and emits nothing, but
        // the physical terminal is blank there because the ED 0 wiped
        // it). Resync prev_cells to mirror the ED so the diff sees the
        // real delta and emits the necessary patches.
        let footer_top_0idx = invalidate_from.min(target_1idx.saturating_sub(1) as usize);
        self.screen.invalidate_rows_from(footer_top_0idx);
        // Mark dirty so the next 5ms `paint_frame` tick redraws
        // the footer below the new body row via the cell-diff path.
        self.dirty = true;
    }

    /// Erase the live spinner if one is active: pop the transient
    /// last row from `body_lines`, wipe its cells from the terminal
    /// at `body_bottom`, and clear the active flag. Returns true iff
    /// a clear actually happened, so callers (e.g. `push_body_row`)
    /// can arrange for their replacement row to overwrite in-place
    /// instead of scrolling.
    ///
    /// The spinner is treated as an in-progress indicator, not a
    /// historical paragraph header: any transition away from it
    /// (assistant text arriving, tool call pushing, user returning
    /// to the input prompt) means the row's purpose is done and it
    /// should disappear without residue — that matches what users
    /// expected from the old footer-based spinner (cell diff
    /// naturally cleared it on the next frame).
    pub(super) fn clear_live_spinner(&mut self) -> bool {
        if !self.live_spinner_active {
            return false;
        }
        self.live_spinner_active = false;
        let remove = 1 + usize::from(self.live_spinner_spacer_active);
        self.live_spinner_spacer_active = false;
        self.live_spinner_tail_compacted = false;
        // (Cursor visibility is no longer coupled to the spinner — the
        // input box stays editable during streaming, so the caret is
        // always shown at the input position. See `paint_footer`.)
        // Capture the physical bottom BEFORE popping. With a full body,
        // `next_body_emit_row()` saturates at the same last body row after
        // the pop, so walking forward from it would erase the spinner and
        // then the footer top rule while leaving the spacer untouched.
        // The strip occupies the `remove` rows ending at this bottom.
        let bottom_before_pop = self.body_bottom_row();
        crate::tuix_trace!(
            "BPOP",
            "site=spinner len_before={} n={} scrolled_off={}",
            self.body_lines.len(),
            remove,
            self.scrolled_off
        );
        for _ in 0..remove {
            self.body_lines.pop();
        }
        if bottom_before_pop > 0 && self.modal_overlay.is_none() {
            let start = bottom_before_pop.saturating_sub(remove as u16 - 1).max(1);
            let mut seq = String::new();
            for row in start..=bottom_before_pop {
                seq.push_str(&format!("\x1b[{};1H\x1b[K", row));
            }
            let _ = self.out.write_all(seq.as_bytes());
            self.screen
                .invalidate_rows_from(start.saturating_sub(1) as usize);
        } else if self.modal_overlay.is_some() {
            self.body_screen_synced = false;
            self.dirty = true;
        }
        true
    }

    /// Clear a live spinner before appending permanent transcript rows.
    ///
    /// A painted full-viewport spinner may temporarily preserve the newest
    /// permanent tail by omitting an older middle row. Before any eager body
    /// emit can issue LF, restore the continuous permanent projection so the
    /// physical rows promoted to native scrollback stay aligned with
    /// `body_lines[scrolled_off..]`.
    pub(super) fn clear_live_spinner_before_permanent_body(&mut self) -> bool {
        let restore_compacted_tail = self.live_spinner_tail_compacted;
        let cleared = self.clear_live_spinner();
        if cleared && restore_compacted_tail {
            self.paint_frame();
            self.flush_frame();
        }
        cleared
    }

    /// Restore the continuous permanent-body projection before an append.
    ///
    /// A tall `request_user_input` footer can temporarily pin the logical top
    /// row while showing the newest transcript tail. That projection is safe
    /// for display, but an append may emit an LF and promote physical row 0 to
    /// native scrollback. Repaint the continuous projection first so physical
    /// and logical scroll ownership remain aligned. This does not mutate the
    /// transcript or advance `scrolled_off`.
    pub(super) fn restore_user_input_projection_before_permanent_body(&mut self) {
        if !self.user_input_tail_compacted {
            return;
        }
        self.force_continuous_body_projection = true;
        self.paint_frame();
        self.flush_frame();
        self.force_continuous_body_projection = false;
        self.user_input_tail_compacted = false;
    }

    /// Lift the live in-flight tool-call strip off the body tail — the multi-line mirror of
    /// [`clear_live_spinner`]. Pops the strip's `inflight_tool_rows` rows so a following
    /// `push_body_row` appends CLEANLY at the tail instead of burying the strip mid-buffer.
    /// Keeps `inflight_tool` Some and zeroes `inflight_tool_rows`, so the next spinner /
    /// StreamingBox tick re-emits a fresh strip below the just-pushed row (its `prev_rows == 0`
    /// path). Without this, a tool that streams body rows WHILE inflight (the `task` fan-out's
    /// `↻`/`✓` progress lines) orphans one frozen `●Task…` snapshot per streamed line — the
    /// reported time-lapse trail. Returns true if a strip was lifted.
    pub(super) fn lift_inflight_strip(&mut self) -> bool {
        let n = self.inflight_tool_rows;
        if n == 0 {
            return false;
        }
        crate::tuix_trace!(
            "BPOP",
            "site=inflight len_before={} n={} scrolled_off={}",
            self.body_lines.len(),
            n,
            self.scrolled_off
        );
        for _ in 0..n {
            self.body_lines.pop();
        }
        self.inflight_tool_rows = 0;
        // EL-erase the vacated slots for immediate feedback (anti-flash); the next
        // paint_frame cell-diff also redraws this region. Mirrors clear_live_spinner, but
        // clamped to the screen height so a multi-row strip lifted while the body overflows
        // (target saturated at the footer boundary) can't erase past the terminal bottom.
        let target = self.next_body_emit_row();
        if target > 0 && self.modal_overlay.is_none() {
            let h = self.screen.height();
            let mut seq = String::new();
            for i in 0..n as u16 {
                let r = target.saturating_add(i);
                if r == 0 || r > h {
                    break;
                }
                seq.push_str(&format!("\x1b[{r};1H\x1b[K"));
            }
            let _ = self.out.write_all(seq.as_bytes());
            self.screen
                .invalidate_rows_from(target.saturating_sub(1) as usize);
        } else if self.modal_overlay.is_some() {
            self.body_screen_synced = false;
            self.dirty = true;
        }
        true
    }

    /// Append a fully-cell-formatted body row to history AND emit it
    /// immediately so it enters terminal scrollback. Trims oldest
    /// `body_lines` when over the retention cap (memory-only — rows
    /// already pushed to scrollback live on in the terminal's buffer).
    ///
    /// If a live spinner row is currently sitting at `body_bottom`,
    /// erase it first and overwrite in-place: the spinner is
    /// transient, the new row takes its slot without scrolling other
    /// history up by one.
    pub(super) fn push_body_row(&mut self, mut row: Vec<Cell>) {
        // Cell-level ASCII fallback backstop: every body row funnels through here, so a
        // single pass catches decorative glyphs built as cells DIRECTLY (rule `─`, tool
        // `●`/`└`, i18n `✓`/`✗`) that the string-level chokepoints miss. No-op on unicode
        // terminals. Also fixes width for a downgraded 2-col glyph (emoji → 1-col ASCII).
        if !self.caps.unicode_symbols {
            for cell in row.iter_mut() {
                if let Some(a) = crate::glyph::single_char_ascii(cell.ch) {
                    cell.ch = a;
                    cell.width = 1;
                }
            }
        }
        self.restore_user_input_projection_before_permanent_body();
        // Diagnostic trace for the user-reported "duplicate rows in
        // scrollback" bug — every push goes through here, so a single
        // log point captures the full sequence. Enable via
        // JEIKCODE_TUIX_LOG=/path. Snippet is the first ~40 chars of
        // the row's text content so duplicates are visually distinct
        // in the log.
        if crate::trace::enabled() {
            let snippet: String = row
                .iter()
                .map(|c| if c.ch == '\0' { ' ' } else { c.ch })
                .collect::<String>()
                .chars()
                .take(40)
                .collect();
            crate::tuix_trace!(
                "BPUSH",
                "len={} scrolled_off={} content={:?}",
                self.body_lines.len(),
                self.scrolled_off,
                snippet
            );
        }
        // Any external body push freezes an active live-group: the
        // group's child rows are no longer guaranteed to sit at the
        // bottom (they may have scrolled into native scrollback the
        // moment this push commits a `\n`). Future ToolGroupChildUpdate
        // events fall back to no-op rather than CUP-rewriting some
        // unrelated row that took the group child's screen position.
        self.live_group = None;
        if self.clear_live_spinner_before_permanent_body() {
            // `clear_live_spinner` already popped the spinner row from
            // `body_lines`. In append-only mode the next emit naturally
            // lands in the freed slot (footer_top shifted up by 1, the
            // new row pushes it back down). `skip_body_scroll_count`
            // remains armed for source-compat with callers that consult
            // it; its decrement path is now a no-op (kept to avoid a
            // bigger refactor in this combined commit).
            self.skip_body_scroll_count = self.skip_body_scroll_count.saturating_add(1);
        }
        // Same discipline for the live in-flight tool strip: a body push must not bury it
        // mid-buffer (that orphans a frozen snapshot per push — the `task` streaming trail).
        // Lift it here; the next tick re-emits it at the new tail below this row.
        let lifted = self.inflight_tool_rows as u16;
        if self.lift_inflight_strip() {
            self.skip_body_scroll_count = self.skip_body_scroll_count.saturating_add(lifted);
        }
        // Append-only: `next_body_emit_row` checks the cap; emit is
        // a no-op when the footer occupies the whole viewport.
        // Unlike the old DECSTBM model we always emit on the first
        // push (no `bottom > 0` short-circuit) because emit_body_line
        // computes its own target row from `body_lines.len()`.
        if self.next_body_emit_row() > 0 {
            self.emit_body_line_inner(&row, 0);
        }
        self.body_lines.push(row);
        if self.body_lines.len() > MAX_SCROLLBACK_ROWS {
            let drain = self.body_lines.len() - MAX_SCROLLBACK_ROWS;
            self.body_lines.drain(0..drain);
            self.message_marks.retain(|m| m.line_idx >= drain);
            for m in self.message_marks.iter_mut() {
                m.line_idx -= drain;
            }
            // `scrolled_off` indexes the same vector — when we drop
            // front entries, slide it down by the same amount (saturating
            // because the drained rows were all `< scrolled_off` anyway:
            // we only ever drain rows that have already been promoted
            // to native scrollback once `body_lines` exceeds
            // MAX_SCROLLBACK_ROWS ≫ visible cap).
            self.scrolled_off = self.scrolled_off.saturating_sub(drain);
            // The live reasoning preview tracks a `body_lines` index too.
            if let Some(idx) = self.live_reasoning_row {
                self.live_reasoning_row = idx.checked_sub(drain);
            }
            // welcome_line_count is also a front-anchored index; keep
            // it consistent or `reflow_welcome_prefix.splice(0..wlc)`
            // would later splice over non-welcome rows.
            self.welcome_line_count = self.welcome_line_count.saturating_sub(drain);
        }
    }

    /// Whether the body tail is empty or a blank spacer row.
    pub(super) fn body_tail_is_blank(&self) -> bool {
        self.body_lines
            .last()
            .is_none_or(|row| row.iter().all(|cell| cell.ch == ' '))
    }

    /// Insert one blank spacer row when the transcript tail is non-blank.
    pub(super) fn ensure_blank_separator_before_block(&mut self) {
        if !self.body_tail_is_blank() {
            self.push_body_row(Vec::new());
        }
    }

    /// Record the start of a new logical message in `message_marks`.
    /// The mark's `line_idx` is set to the CURRENT length of `body_lines`
    /// (i.e. the index the NEXT `push_body_row` will occupy).
    /// Called before any push in the render arm that starts a new message.
    pub(super) fn mark_message(&mut self, kind: crate::render::MarkKind) {
        let line_idx = self.body_lines.len();
        self.message_marks
            .push(crate::render::MessageMark { line_idx, kind });
    }

    /// Push or update the live spinner body row. On the first call of a
    /// run it appends only to the retained cell model and marks the row live.
    /// On subsequent calls (every tick), it REPLACES `body_lines.last()`
    /// without using the permanent body's eager `\n`/scrollback feed. A
    /// spinner can be cleared and recreated repeatedly while tool status
    /// changes; treating each recreation as a body push would promote one
    /// row into terminal scrollback every time and leave an ever-growing
    /// blank gap above the spinner.
    pub(super) fn push_or_update_live_spinner(&mut self, row_cells: Vec<Cell>) {
        if self.live_spinner_active {
            // Update body_lines in place; the next `flush_deferred`
            // (≤5ms) lets the cell-diff path compute and emit only
            // the cells that actually changed between this tick and
            // the last (typically just the elapsed-seconds digits).
            //
            // Earlier this branch did its own direct write:
            //   `\x1b[{bottom};1H\x1b[K` + `serialize_row(&row_cells)`
            // The `\x1b[K` cleared the row visible before the serialize
            // re-painted it. Inside `render_diff`'s DECSET 2026
            // synchronized-output envelope that would be fine, but the
            // direct write bypassed the envelope entirely — so on hosts
            // that ignore BSU/ESU (pwsh7 on native Win10 conhost) the
            // user saw a per-tick "row blanks then refills left→right"
            // shake, with the leading icon stable (first byte after EL)
            // and the trailing chars wobbling as they trickled into the
            // terminal's cell buffer. Reported as 「字在左右抖动，图标
            // 还好」on the Pondering spinner. Letting the cell-diff
            // path do the work keeps the update inside the BSU envelope
            // (where supported) and produces minimal patches (where not),
            // which is the smallest visible change a host can render.
            if let Some(last) = self.body_lines.last_mut() {
                *last = row_cells;
            }
            self.dirty = true;
        } else {
            // The spinner is transient: append it to the retained model
            // without `push_body_row`, whose eager LF is reserved for
            // permanent transcript rows. Keep exactly one blank row above
            // it; reuse an existing trailing blank when the preceding body
            // block already supplied one.
            self.live_spinner_spacer_active = self
                .body_lines
                .last()
                .is_some_and(|row| !row.iter().all(|cell| cell.ch == ' '));
            if self.live_spinner_spacer_active {
                self.body_lines.push(Vec::new());
            }
            self.body_lines.push(row_cells);
            self.live_spinner_active = true;
            self.live_spinner_tail_compacted = false;
            self.dirty = true;
        }
        // (Cursor visibility is driven by `paint_footer` reading
        // `inflight_tool` only — the spinner no longer hides the input
        // caret. No direct DECTCEM write here, otherwise the next
        // render_diff would re-emit \x1b[?25h based on
        // screen.cursor_visible and visually undo our hide on a 5ms
        // cadence.)
    }

    /// Freeze the current inflight_tool row into the body transcript
    /// using `push_body_prefixed` so long commands are properly wrapped
    /// across multiple terminal lines. Used as the uniform commit path
    /// for: `ToolCallCommit`, `TurnComplete`, `TurnCancelled`, and the
    /// `ToolResult` fallback — same wrapping pipeline as
    /// `render_inflight_tool` but pushes a frozen `▸` icon and clears
    /// `inflight_tool_rows` so the next live tick starts fresh.
    pub(super) fn commit_inflight_tool(&mut self) {
        if let Some((_id, name, detail)) = self.inflight_tool.take() {
            let safe_name = scrub_controls(&name);
            let safe_detail = scrub_controls(&detail);
            let output_snapshot = std::mem::take(&mut self.inflight_output);
            self.inflight_icon.clear();
            self.inflight_meta.clear();
            // Clear any previously rendered inflight tool rows so
            // push_body_prefixed appends fresh committed lines.
            self.live_spinner_active = false;
            // The hint rode inside the strip (counted in inflight_tool_rows),
            // so the erase below covers it; just drop the state so it can't
            // leak onto the next tool's spinner.
            self.inflight_hint = None;
            let remove = self.inflight_tool_rows.min(self.body_lines.len());
            // CRITICAL: capture the bottom row BEFORE truncating. With
            // the top-anchored body model, `body_bottom_row()` returns
            // `min(body_lines.len(), cap)` — calling it AFTER truncate
            // would point at the LAST `remove` rows of REMAINING body
            // content (the rows just above the inflight strip), which
            // erases real markers instead of the spinner rows we meant
            // to clear. The pre-truncate bottom is the 1-idx terminal
            // row of the LAST inflight row, exactly what we want.
            let bottom_before_truncate = self.body_bottom_row();
            crate::tuix_trace!(
                "BPOP",
                "site=commit_inflight len_before={} n={} scrolled_off={}",
                self.body_lines.len(),
                remove,
                self.scrolled_off
            );
            self.body_lines.truncate(self.body_lines.len() - remove);
            self.inflight_tool_rows = 0;
            if bottom_before_truncate > 0 && remove > 0 {
                // Erase ALL terminal rows previously occupied by the
                // inflight spinner (may be >1 when the command was long
                // enough to wrap). Without this, the old `⠙ Bash(...)`
                // row lingers on-screen above the freshly committed
                // `● Bash(...)` row, producing a visual duplicate.
                let start_row = bottom_before_truncate
                    .saturating_sub(remove as u16 - 1)
                    .max(1);
                let mut seq =
                    String::with_capacity((bottom_before_truncate - start_row + 1) as usize * 8);
                use std::fmt::Write as _;
                for row in start_row..=bottom_before_truncate {
                    let _ = write!(seq, "\x1b[{};1H\x1b[K", row);
                }
                if self.modal_overlay.is_none() {
                    let _ = self.out.write_all(seq.as_bytes());
                    self.screen
                        .invalidate_rows_from(start_row.saturating_sub(1) as usize);
                } else {
                    self.body_screen_synced = false;
                    self.dirty = true;
                }
            }
            // The CUP+EL above erased the inflight rows in place — the
            // committed rows should land in those exact slots. Without
            // this flag, `push_body_prefixed`'s underlying
            // `emit_body_line_inner` emits an LF that scrolls the body
            // region up by one, leaving the just-erased row as a
            // second blank between the user message and the committed
            // tool call (visible as the `> question \n \n ● tool`
            // double-gap in screenshots). Use `remove` (not just 1)
            // so multi-row inflight spinners are fully covered.
            self.skip_body_scroll_count = self.skip_body_scroll_count.saturating_add(remove as u16);
            if super::is_shell_display_name(&safe_name) && !safe_detail.is_empty() {
                // Live bash commit: produce the same `● Bash` + `  └ <cmd>` block as
                // the static `UiLine::ToolCall` arm, via the shared helper.
                self.push_bash_command_block(&safe_name, &safe_detail);
            } else if safe_detail.is_empty() {
                self.push_body_prefixed(
                    "\u{25cf} ",
                    &self.tool_bullet_style(),
                    &safe_name,
                    &self.style_bold(Role::ToolName),
                );
            } else {
                // Mixed styling: bold name + secondary detail
                let body_str = format!("{}({})", safe_name, safe_detail);
                let body_str = truncate_body_str(&body_str, 500);
                let detail_str = format!("({})", safe_detail);
                let prefix_style = self.tool_bullet_style();
                let name_style = self.style_bold(Role::ToolName);
                let detail_style = self.style_for(Role::Secondary);
                let rows = self.build_mixed_style_rows(
                    "\u{25cf} ",
                    &prefix_style,
                    &safe_name,
                    &name_style,
                    &detail_str,
                    &detail_style,
                    "",
                    &name_style,
                    &body_str,
                );
                for row in rows {
                    self.push_body_row(row);
                }
            }
            for row in self.build_live_tail_rows(&output_snapshot) {
                self.push_body_row(row);
            }
        }
    }

    /// Copy the visible body tail into the host terminal's native
    /// scrollback before we wipe the viewport on exit. Append-only
    /// model: body lives at the top of the viewport, so we repaint
    /// the tail at rows [1..=n], position the cursor at the bottom
    /// row of the terminal, and emit N LFs — each LF pushes the
    /// top row of the visible viewport into scrollback. After this
    /// runs `shutdown` proceeds to wipe the (now mostly blank)
    /// viewport, so it's fine that the footer also scrolls off.
    pub(super) fn promote_visible_body_to_scrollback(&mut self) {
        let bottom = self.body_bottom_row() as usize;
        if bottom == 0 || self.body_lines.is_empty() {
            return;
        }

        let screen_w = self.screen.width() as usize;
        let screen_h = self.screen.height() as usize;
        let visible_len = self.body_lines.len().saturating_sub(self.scrolled_off);
        let n = visible_len.min(bottom);
        if n == 0 {
            return;
        }
        let start = self.body_lines.len() - n;
        let rows: Vec<Vec<Cell>> = self.body_lines[start..]
            .iter()
            .map(|row| clip_cells_to_width(row, screen_w))
            .collect();

        // Repaint the tail at the top of the viewport (rows 1..=n).
        for (i, row) in rows.iter().enumerate() {
            let seq = format!("\x1b[{};1H\x1b[K", i + 1);
            let _ = self.out.write_all(seq.as_bytes());
            let bytes = serialize_row(row);
            let _ = self.out.write_all(&bytes);
        }
        // Park the cursor at the very bottom row of the terminal,
        // then emit N LFs. Each LF at the screen's last row triggers
        // a full-viewport scroll: the topmost row enters scrollback.
        // After N LFs all the rows we just painted have promoted.
        let park = screen_h.max(1) as u16;
        let seq = format!("\x1b[{};1H", park);
        let _ = self.out.write_all(seq.as_bytes());
        for _ in 0..n {
            let _ = self.out.write_all(b"\n");
        }
    }

    /// Build the single-row collapsed thinking header (`  + Thought: …`).
    /// Shared by `UiLine::ReasoningHeader` (create the row) and
    /// `UiLine::ReasoningPreview` (refresh it in place). Always exactly one
    /// terminal row: long previews are ellipsized at the content width so live
    /// updates never wrap/scroll the transcript (WebUI's collapsed key-details
    /// preview is likewise single-line ellipsis).
    pub(super) fn build_reasoning_header_row(&self, title: &str) -> Vec<Cell> {
        let style = self.style_bold(Role::ThinkingHeader);
        let safe = scrub_controls(title);
        let label = if safe.is_empty() {
            "+ Thought".to_string()
        } else {
            format!("+ Thought: {safe}")
        };
        // Flush-left at col 0, matching tool-call (`● Bash`) and parallel-tool
        // batch (`● Running N tools in parallel`) headers via `build_one_row`.
        // The old PAD_COL prefix put `+ Thought` at col 2, making the thinking
        // block read like a second-level child of the preceding tool row.
        build_one_row(
            &label,
            &style,
            self.screen.width(),
            self.caps.unicode_symbols,
        )
    }

    /// Wrap `text` to content width and push each wrapped chunk as
    /// its own body row with a PAD_COL prefix. Used by variants
    /// whose content is plain (assistant text, command output).
    pub(super) fn push_body_text(&mut self, text: &str, style: &CellStyle) {
        // ASCII-downgrade decorative glyphs (`✓`/`✗`/`→`/box-drawing …) on non-unicode
        // terminals so hardcoded-in-i18n marks don't render as `□` tofu (see `glyph`).
        let text = crate::glyph::downgrade_glyphs(text, self.caps.unicode_symbols);
        let text = text.as_ref();
        let w = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if w == 0 {
            return;
        }
        // `text.split('\n')` on `"foo\n"` yields `["foo", ""]` and the
        // empty chunk pushes a blank row. Callers rely on this to add
        // a trailing breathing-row after their content (e.g. the
        // bash `Ctrl+O` hint, status echoes from `/model`/`/login`).
        // Internal `\n`s split into multiple rows. Don't pre-strip the
        // trailing `\n` — that's a meaningful "give me a separator"
        // signal at the call site, not noise.
        for phys in text.split('\n') {
            for chunk in crate::width::wrap_line_to_width(phys, w) {
                let mut row = Vec::new();
                let pad = CellStyle::default();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
                push_str_cells(&mut row, &chunk, style);
                self.push_body_row(row);
            }
        }
    }

    /// SGR-aware variant of `push_body_text` for **trusted** content
    /// that may carry inline `\x1b[...m` colour / bold / faint /
    /// reverse spans (e.g. the `/codingplan` setup report's red
    /// locked-model rows). Splits on `\n`, wraps each physical line,
    /// and feeds each chunk through `push_str_cells_sgr` so the
    /// working style mutates as cells are produced. SGR state resets
    /// at every `\n` so a forgotten reset doesn't bleed colour into
    /// the next logical row.
    ///
    /// Only used from the `UiLine::CommandOutput` arm — every other
    /// caller has plain text and stays on the simpler
    /// `push_body_text`.
    pub(super) fn push_body_text_sgr(&mut self, text: &str) {
        // Downgrade decorative glyphs on non-unicode terminals (see `glyph`). The inline
        // SGR escapes are ASCII and pass through untouched.
        let text = crate::glyph::downgrade_glyphs(text, self.caps.unicode_symbols);
        let text = text.as_ref();
        let w = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if w == 0 {
            return;
        }
        for phys in text.split('\n') {
            let mut style = CellStyle::default();
            for chunk in crate::width::wrap_line_to_width(phys, w) {
                let mut row = Vec::new();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &CellStyle::default());
                style = crate::render::cell::push_str_cells_sgr(&mut row, &chunk, style);
                self.push_body_row(row);
            }
        }
    }

    /// Build one row with a leading `prefix` (often an accent
    /// glyph with its own style) and a plain-styled body. Used by
    /// User echo ("> …"), ToolCall ("▸ name(detail)"), etc.
    ///
    /// Multi-line `body` (Shift+Enter in the input, or a tool detail
    /// that happens to contain `\n`) is split on '\n' BEFORE width
    /// wrapping — otherwise the newlines ride through as width-1 cells
    /// and `serialize_row` writes them to stdout as bare LF bytes,
    /// which under raw-mode + DECSTBM produces the staircase pattern
    /// (cursor drops a row without returning to col 1, every LF also
    /// triggers a region scroll).
    pub(super) fn push_body_prefixed(
        &mut self,
        prefix: &str,
        prefix_style: &CellStyle,
        body: &str,
        body_style: &CellStyle,
    ) {
        let rows = self.build_prefixed_rows(prefix, prefix_style, body, body_style, None);
        for row in rows {
            self.push_body_row(row);
        }
    }

    /// Like `push_body_prefixed` but continuation rows carry `cont_prefix`
    /// (e.g. a coloured `▎` left bar) instead of a blank pad, so a multi-line
    /// block reads as one unit with a full-height left marker. `cont_prefix`
    /// MUST be the same display width as `prefix` so the body stays aligned.
    pub(super) fn push_body_prefixed_cont(
        &mut self,
        prefix: &str,
        prefix_style: &CellStyle,
        cont_prefix: &str,
        cont_style: &CellStyle,
        body: &str,
        body_style: &CellStyle,
    ) {
        let rows = self.build_prefixed_rows(
            prefix,
            prefix_style,
            body,
            body_style,
            Some((cont_prefix, cont_style)),
        );
        for row in rows {
            self.push_body_row(row);
        }
    }

    /// Symbol-anchored row builder. Wraps `body` to `screen_width − PAD_COL`,
    /// emits the leading row with `prefix`; continuation rows use `cont`'s
    /// `(prefix, style)` when given, else a blank pad of equal display width.
    /// Pure: no side effects on `body_lines` or terminal output. Used by
    /// `push_body_prefixed` / `push_body_prefixed_cont` (which append each row
    /// via push_body_row) and `render_inflight_tool` (which writes in-place
    /// over previously-rendered inflight rows during spinner ticks — see that
    /// fn's doc comment for the scrollback-leak bug this split addresses).
    pub(super) fn build_prefixed_rows(
        &self,
        prefix: &str,
        prefix_style: &CellStyle,
        body: &str,
        body_style: &CellStyle,
        cont: Option<(&str, &CellStyle)>,
    ) -> Vec<Vec<Cell>> {
        // Downgrade decorative glyphs (the `●`/`▸` prefixes AND any glyphs in the body)
        // on non-unicode terminals — 1-col ASCII stand-ins keep prefix_w alignment.
        let u = self.caps.unicode_symbols;
        let prefix_cow = crate::glyph::downgrade_glyphs(prefix, u);
        let body_cow = crate::glyph::downgrade_glyphs(body, u);
        let prefix = prefix_cow.as_ref();
        let body = body_cow.as_ref();
        let w = (self.screen.width() as usize).saturating_sub(PAD_COL);
        if w == 0 {
            return Vec::new();
        }
        let prefix_w = crate::width::display_width(prefix);
        let first_budget = w.saturating_sub(prefix_w);
        let blank_pad: String = " ".repeat(prefix_w);
        let pad_style = CellStyle::default();
        let mut rows = Vec::new();
        let mut first_emitted = false;
        for phys in body.split('\n') {
            let chunks: Vec<String> = crate::width::wrap_line_to_width(phys, first_budget.max(1))
                .into_iter()
                .map(|c| c.to_string())
                .collect();
            for chunk in &chunks {
                let mut row = Vec::new();
                if !first_emitted {
                    push_str_cells(&mut row, prefix, prefix_style);
                    first_emitted = true;
                } else {
                    let (cp, cs) = cont.unwrap_or((blank_pad.as_str(), &pad_style));
                    push_str_cells(&mut row, cp, cs);
                }
                push_str_cells(&mut row, chunk.as_str(), body_style);
                rows.push(row);
            }
        }
        rows
    }

    /// Flush complete lines (those terminated by `\n`) from the
    /// streaming assistant buffer into `body_lines`, rendering
    /// each through the markdown inline renderer so bold / inline
    /// code / lists / headings get their styled cells.
    pub(super) fn flush_assistant_lines(&mut self, chunk: &str) {
        let Some(complete) = append_stream_chunk(&mut self.assistant_line_buf, chunk) else {
            return;
        };
        let md_width = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        let mut completed: Vec<String> = Vec::new();
        for content in complete.split_terminator('\n') {
            if let Some(rendered) = crate::markdown::render_line_with_width(
                content,
                &mut self.md_state,
                self.caps,
                md_width,
            ) {
                completed.push(rendered);
            }
            // NOTE: auto-copy is DELIBERATELY not done here (per-close-fence).
            // A reply may contain several ``` blocks; copying each as its fence
            // flushes would clobber the clipboard (last block wins) and spam a
            // "copied" hint per block. The decision is deferred to the turn
            // boundary (`flush_assistant_remainder` → `maybe_auto_copy_hint`),
            // which copies ONLY when the whole reply held exactly ONE block.
        }
        for rendered in completed {
            self.push_markdown_body(&rendered);
        }
    }

    /// Turn the partial buffer into a body row (as if `\n`
    /// terminated). Called on AssistantLineBreak / TurnComplete.
    /// Also drains any trailing markdown block buffer (tables that
    /// ended without a following non-table line).
    pub(super) fn flush_assistant_remainder(&mut self) {
        let md_width = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if !self.assistant_line_buf.is_empty() {
            let line = std::mem::take(&mut self.assistant_line_buf);
            if let Some(rendered) = crate::markdown::render_line_with_width(
                &line,
                &mut self.md_state,
                self.caps,
                md_width,
            ) {
                self.push_markdown_body(&rendered);
            }
        }
        if let Some(block) =
            crate::markdown::finalize_with_width(&mut self.md_state, self.caps, md_width)
        {
            self.push_markdown_body(&block);
        }
        // finalize_with_width may have flushed an unclosed code block
        // (stream ended without close fence). Same auto-copy logic as
        // flush_assistant_lines (issue #699).
        if let Some(hint) = self.maybe_auto_copy_hint() {
            self.push_markdown_body(&hint);
        }
    }

    pub(super) fn flush_reasoning_lines(&mut self, chunk: &str) {
        let Some(complete) = append_stream_chunk(&mut self.reasoning_line_buf, chunk) else {
            return;
        };
        let mut style = self.style_for(Role::ThinkingBody);
        style.faint = true;
        for content in complete.split_terminator('\n') {
            self.push_body_text(content, &style);
        }
    }

    pub(super) fn flush_reasoning_remainder(&mut self) {
        if !self.reasoning_line_buf.is_empty() {
            let line = std::mem::take(&mut self.reasoning_line_buf);
            let mut style = self.style_for(Role::ThinkingBody);
            style.faint = true;
            self.push_body_text(&line, &style);
        }
    }

    /// If the markdown parser just finished a code block, copy its raw
    /// source to the system clipboard and return a muted hint line for
    /// display. Returns `None` when no block was finished or auto-copy
    /// is disabled (see `auto_copy_enabled` field / `set_auto_copy_enabled`).
    pub(super) fn maybe_auto_copy_hint(&mut self) -> Option<String> {
        // Gate BEFORE consuming the source, so a disabled renderer never
        // touches the clipboard. Two reasons to bail:
        //   - auto-copy is off (the default now — opt-in via
        //     `config.ui.auto_copy_code_blocks` / `JEIKCODE_AUTO_COPY`; it used to
        //     silently clobber the user's clipboard on every code-block reply);
        //   - history replay (/resume, /undo, jeikcode -c): the markdown events are
        //     identical to live streaming, but replay must not overwrite the
        //     clipboard or inject stale "Copied" hints (issue #699 P1).
        if !self.auto_copy_enabled || self.suppress_auto_copy {
            return None;
        }
        // SINGLE-BLOCK gate: auto-copy only when the whole reply was essentially
        // ONE fenced code block. For a multi-block reply (`!= 1`) we neither copy
        // nor hint — copying each block would clobber the clipboard and the hint
        // would repeat, the user-reported side-effect. `== 0` (no closed block,
        // e.g. an unclosed/interrupted fence) also declines. `take()` past the
        // gate so a declined reply leaves no stale source for a later flush.
        if self.md_state.code_block_count != 1 {
            return None;
        }
        let source = self.md_state.last_code_block_source.take()?;
        if source.trim().is_empty() {
            return None;
        }
        // Write through `self.out` so the escape sequence stays ordered
        // with buffered body-content writes — avoids raw-stdout interleave
        // with the retained renderer's BufWriter.
        let ok =
            crate::event_loop::commands::copy_text_to_clipboard_osc52_via(&mut self.out, &source);
        // Only show the hint when the clipboard write actually succeeded
        // — a misleading "Copied" is worse than no hint (issue #699 P2).
        if !ok {
            return None;
        }
        // Leading `\n` gives the hint a blank line of separation from the
        // code block body, so it reads as a standalone annotation rather
        // than trailing the last code line.
        Some(format!(
            "\n{}{}{}",
            crate::highlight::theme::MD_MUTED_OPEN,
            t(Msg::CodeBlockCopied),
            crate::highlight::theme::MD_MUTED_CLOSE
        ))
    }

    /// Parse a markdown-rendered string (ANSI-tinted) into cells
    /// and push each wrapped line to body history. Wrap is done
    /// at cell level (not byte level) so wide glyphs and SGR
    /// state survive the split.
    pub(super) fn push_markdown_body(&mut self, rendered: &str) {
        let w = (self.screen.width() as usize).saturating_sub(PAD_COL * 2);
        if w == 0 {
            return;
        }
        // Collapse consecutive blank assistant lines. Some models
        // (MiniMax-M2.7 in particular) emit `\n\n\n…` between tool
        // calls and paragraphs; verbatim rendering produces multi-row
        // vertical gaps that feel "unfinished". Allow at most one
        // blank row in a row — enough for paragraph separation,
        // nothing more.
        //
        // Special case: when the live spinner is the tail row, also
        // skip blank pushes. Many models emit a leading `\n` warm-up
        // before the first real reply chunk. Without this, that
        // leading blank evicts the spinner + leaves a ghost blank
        // row that the NEXT (non-blank) chunk then scrolls above
        // the real content — producing a visible double-blank
        // between the user message and the assistant reply. The
        // spinner itself is transient (not a historical paragraph),
        // so there's no paragraph boundary here worth marking with
        // a blank.
        let is_blank = rendered.trim().is_empty();
        if is_blank {
            let tail_blank = self
                .body_lines
                .last()
                .map(|r| r.iter().all(|c| c.ch == ' '))
                .unwrap_or(true);
            if tail_blank || self.live_spinner_active {
                return;
            }
        }
        let lines_of_cells = parse_markdown_to_cells(rendered);
        for line_cells in lines_of_cells {
            let chunks = wrap_cells_to_width(&line_cells, w);
            for chunk in chunks {
                let mut row = Vec::new();
                let pad = CellStyle::default();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
                row.extend(chunk);
                self.push_body_row(row);
            }
        }
    }

    pub(super) fn flush_frame(&mut self) {
        let mut bytes = self.screen.render_diff();
        if let Some((r, c)) = self.screen.peek_cursor() {
            let cup = format!("\x1b[{};{}H", r, c);
            bytes.extend_from_slice(cup.as_bytes());
        }
        let _ = self.out.write_all(&bytes);
        self.last_painted_footer_rows = self.current_footer_rows();
        self.body_screen_synced = true;
    }

    pub(super) fn build_prefixed_wrapped_rows(
        &self,
        prefix: &str,
        prefix_style: &CellStyle,
        continuation_prefix: &str,
        continuation_style: &CellStyle,
        content: Vec<Cell>,
        content_width: usize,
    ) -> Vec<Vec<Cell>> {
        let prefix_w = crate::width::display_width(prefix);
        let cont_prefix_w = crate::width::display_width(continuation_prefix);
        let first_budget = content_width.saturating_sub(prefix_w).max(1);
        let cont_budget = content_width.saturating_sub(cont_prefix_w).max(1);

        let first_chunks = wrap_cells_to_width(&content, first_budget);
        let mut rows = Vec::with_capacity(first_chunks.len().max(1));
        for (idx, chunk) in first_chunks.into_iter().enumerate() {
            let mut row = Vec::new();
            let pad = CellStyle::default();
            push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
            if idx == 0 {
                push_str_cells(&mut row, prefix, prefix_style);
            } else {
                push_str_cells(&mut row, continuation_prefix, continuation_style);
            }
            row.extend(chunk);
            rows.push(row);
        }
        if rows.len() <= 1 {
            return rows;
        }

        let mut normalized = Vec::new();
        let mut first = true;
        for row in rows {
            if first {
                normalized.push(row);
                first = false;
                continue;
            }

            let mut content_only = row;
            let strip = PAD_COL + cont_prefix_w;
            content_only.drain(..strip.min(content_only.len()));

            let mut wrapped = wrap_cells_to_width(&content_only, cont_budget);
            for chunk in wrapped.drain(..) {
                let mut next = Vec::new();
                let pad = CellStyle::default();
                push_str_cells(&mut next, &" ".repeat(PAD_COL), &pad);
                push_str_cells(&mut next, continuation_prefix, continuation_style);
                next.extend(chunk);
                normalized.push(next);
            }
        }
        normalized
    }

    #[allow(dead_code)]
    pub(super) fn build_wrapped_text_rows(
        &self,
        parts: &[(&str, CellStyle)],
        content_width: usize,
    ) -> Vec<Vec<Cell>> {
        let mut content = Vec::new();
        for (text, style) in parts {
            push_str_cells(&mut content, text, style);
        }
        let chunks = wrap_cells_to_width(&content, content_width.max(1));
        let mut rows = Vec::with_capacity(chunks.len().max(1));
        for chunk in chunks {
            let mut row = Vec::new();
            let pad = CellStyle::default();
            push_str_cells(&mut row, &" ".repeat(PAD_COL), &pad);
            row.extend(chunk);
            rows.push(row);
        }
        rows
    }

    /// Render the baked mascot const into cell rows (no leading pad; caller
    /// positions it). Each cell is `▀` with fg=top-subpixel / bg=bottom-subpixel;
    /// a fully transparent cell is a blank space.
    pub(super) fn build_mascot_rows(&self) -> Vec<Vec<Cell>> {
        use crate::render::mascot::{mascot_color, MASCOT_ROWS, MASCOT_WIDTH};
        let mut rows = Vec::with_capacity(MASCOT_ROWS.len());
        for line in MASCOT_ROWS {
            let bytes = line.as_bytes();
            let mut row = Vec::with_capacity(MASCOT_WIDTH);
            for cell in 0..MASCOT_WIDTH {
                let top = bytes.get(2 * cell).copied().unwrap_or(b'.');
                let bot = bytes.get(2 * cell + 1).copied().unwrap_or(b'.');
                // Half-block choice (see `mascot_cell`): `▄` for transparent-top
                // pixels so they don't paint a default-fg bar across the ears.
                row.push(mascot_cell(mascot_color(top), mascot_color(bot)));
            }
            rows.push(row);
        }
        rows
    }

    pub(super) fn build_welcome_rows(
        &self,
        model: &str,
        working_dir: &str,
        tip_indices: &[usize],
    ) -> Vec<Vec<Cell>> {
        // Mirror AnsiRenderer::render_welcome, but allow narrow terminals
        // to reflow path/model/tips instead of truncating or colliding.
        let w = self.screen.width() as usize;
        let content_w = w.saturating_sub(PAD_COL * 2).max(1);

        // ---- Row 0: header (unchanged from the previous implementation) ----
        // Row 1: brand left + version right
        let left_txt = "◆ JeikCode";
        let right_ver = concat!("v", env!("CARGO_PKG_VERSION"));
        let left_w = crate::width::display_width(left_txt);
        let right_w = crate::width::display_width(right_ver);
        let mut rows: Vec<Vec<Cell>> = Vec::with_capacity(12);
        let pad = CellStyle::default();
        if content_w > left_w + right_w {
            let gap = content_w.saturating_sub(left_w + right_w);
            let mut row1 = Vec::new();
            push_str_cells(&mut row1, &" ".repeat(PAD_COL), &pad);
            push_str_cells(&mut row1, left_txt, &self.style_bold(Role::Brand));
            for _ in 0..gap {
                row1.push(Cell::blank());
            }
            push_str_cells(&mut row1, right_ver, &self.style_for(Role::Secondary));
            rows.push(row1);
        } else {
            let mut row1 = Vec::new();
            push_str_cells(&mut row1, &" ".repeat(PAD_COL), &pad);
            push_str_cells(&mut row1, left_txt, &self.style_bold(Role::Brand));
            rows.push(row1);

            let right_gap = content_w.saturating_sub(right_w);
            let mut row1b = Vec::new();
            push_str_cells(&mut row1b, &" ".repeat(PAD_COL), &pad);
            for _ in 0..right_gap {
                row1b.push(Cell::blank());
            }
            push_str_cells(&mut row1b, right_ver, &self.style_for(Role::Secondary));
            rows.push(row1b);
        }

        rows.push(Vec::new()); // blank separator

        // ---- Left block: mascot (if colors) + cwd + model ----
        let secondary = self.style_for(Role::Secondary);
        let bullet = self.style_for(Role::AccentDim);
        // The mascot is foreground-only block art (`█`/`▀`/`▄`, one colour per
        // cell) derived from the blue JeikCode "J" logo. It needs colour and
        // Unicode half-block support, but no per-cell background painting, so
        // it renders reliably even on terminals that drop cell backgrounds
        // (FinalShell / bare SSH). Legacy ASCII-only consoles still omit it
        // rather than downgrading to a `#`-soup.
        let show_mascot = self.caps.colors && self.caps.unicode_symbols;
        let mascot_w = crate::render::mascot::MASCOT_WIDTH;

        let mut left: Vec<Vec<Cell>> = Vec::new();
        if show_mascot {
            for mut mrow in self.build_mascot_rows() {
                // leading pad so the mascot aligns under the header's PAD_COL
                let mut row = Vec::with_capacity(PAD_COL + mrow.len());
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &CellStyle::default());
                row.append(&mut mrow);
                left.push(row);
            }
        }
        // cwd + model bullets render BELOW the two-column (mascot | tips) block —
        // NEVER zipped into it. If they were part of the left column, a tips list
        // taller than the mascot (e.g. 5 tip rows vs a 4-row mascot) would overflow
        // its extra rows onto the cwd/model rows (`∙ proj/goal  set a goal…`).
        let mut below: Vec<Vec<Cell>> = Vec::new();
        for text in [working_dir, model] {
            let mut cells = Vec::new();
            push_str_cells(&mut cells, text, &secondary);
            below.extend(self.build_prefixed_wrapped_rows(
                "∙ ",
                &bullet,
                "  ",
                &CellStyle::default(),
                cells,
                content_w,
            ));
        }

        // ---- Right block: tips heading + curated recommendations ----
        // Explanatory text uses the explicit cool slate-blue `Hint` role
        // instead of SGR-2 faint on the terminal default fg: faint dims the
        // default fg to near-black on dark consoles, which made the tips
        // heading/descriptions unreadable against the black background.
        let heading = self.style_for(Role::Hint);
        let cmd_style = self.style_bold(Role::Accent);
        let desc_style = self.style_for(Role::Hint);
        let tips = crate::render::welcome_tips::tips_from_indices(tip_indices);
        let cmd_col = tips.iter().map(|tip| tip.cmd.len()).max().unwrap_or(0) + 2;
        let row_width = |r: &Vec<Cell>| -> usize { r.iter().map(|c| c.width as usize).sum() };

        let mut heading_row = Vec::new();
        push_str_cells(&mut heading_row, &t(Msg::WelcomeTipsHeading), &heading);
        let tip_rows: Vec<Vec<Cell>> = tips
            .iter()
            .map(|tip| {
                let mut trow = Vec::new();
                push_str_cells(&mut trow, tip.cmd, &cmd_style);
                let pad_spaces = cmd_col.saturating_sub(tip.cmd.len());
                push_str_cells(&mut trow, &" ".repeat(pad_spaces), &CellStyle::default());
                push_str_cells(&mut trow, &t(tip.desc), &desc_style);
                trow
            })
            .collect();

        // Four recommendation rows fit next to the 6-row mascot; extra tips
        // flow into additional columns using the empty right-hand space.
        const TIPS_PER_COLUMN: usize = 4;
        const TIPS_COL_GAP: usize = 4;
        let max_tip_cols = tip_rows.len().div_ceil(TIPS_PER_COLUMN);
        let columns_for_n = |ncols: usize| -> Vec<&[Vec<Cell>]> {
            if ncols == max_tip_cols {
                tip_rows.chunks(TIPS_PER_COLUMN).collect()
            } else {
                let per_col = tip_rows.len().div_ceil(ncols.max(1)).max(1);
                tip_rows.chunks(per_col).collect()
            }
        };

        let mut single_col_block: Vec<Vec<Cell>> = Vec::with_capacity(tip_rows.len() + 1);
        single_col_block.push(heading_row.clone());
        single_col_block.extend(tip_rows.iter().cloned());
        let single_block_w = single_col_block.iter().map(&row_width).max().unwrap_or(0);

        let build_multi_col_block = |cols: &[&[Vec<Cell>]]| -> (Vec<Vec<Cell>>, usize) {
            let mut block = Vec::new();
            block.push(heading_row.clone());
            let col_widths: Vec<usize> = cols
                .iter()
                .map(|col| col.iter().map(&row_width).max().unwrap_or(0))
                .collect();
            let rows_n = cols.iter().map(|col| col.len()).max().unwrap_or(0);
            for i in 0..rows_n {
                let mut row = Vec::new();
                for (ci, col) in cols.iter().enumerate() {
                    let col_start = row_width(&row);
                    if let Some(cells) = col.get(i) {
                        row.extend(cells.clone());
                    }
                    if ci + 1 < cols.len() {
                        let target = col_start + col_widths[ci];
                        let cur = row_width(&row);
                        for _ in cur..target {
                            row.push(Cell::blank());
                        }
                        for _ in 0..TIPS_COL_GAP {
                            row.push(Cell::blank());
                        }
                    }
                }
                block.push(row);
            }
            let width =
                col_widths.iter().sum::<usize>() + TIPS_COL_GAP * cols.len().saturating_sub(1);
            (block, width)
        };

        // ---- Compose: mascot | tips, with height-aware fallback ----
        // Leave at least four footer rows (input box borders + input + status).
        let max_welcome_rows = (self.screen.height() as usize).saturating_sub(4).max(1);
        let gap = 4usize;
        let left_w = PAD_COL + mascot_w;
        let tips_col = left_w + gap;
        // Fixed rows: brand + blank separator + cwd/model + trailing blank.
        let fixed_rows = rows.len() + below.len() + 1;

        let mut beside_choice: Option<(Vec<Vec<Cell>>, usize)> = None;
        if !left.is_empty() {
            let avail_block_rows = max_welcome_rows.saturating_sub(fixed_rows);
            if left.len() <= avail_block_rows {
                for ncols in (2..=max_tip_cols).rev() {
                    let cols = columns_for_n(ncols);
                    if cols.len() < 2 {
                        continue;
                    }
                    let (block, width) = build_multi_col_block(&cols);
                    if content_w >= tips_col + width && block.len() <= avail_block_rows {
                        beside_choice = Some((block, tips_col));
                        break;
                    }
                }
                if beside_choice.is_none()
                    && content_w >= tips_col + single_block_w
                    && single_col_block.len() <= avail_block_rows
                {
                    beside_choice = Some((single_col_block.clone(), tips_col));
                }
            }
        }

        if let Some((right_rows, left_col_w)) = beside_choice {
            let n = left.len().max(right_rows.len());
            for i in 0..n {
                let mut row = left.get(i).cloned().unwrap_or_default();
                let cur_w = row_width(&row);
                for _ in cur_w..left_col_w {
                    row.push(Cell::blank());
                }
                if let Some(rrow) = right_rows.get(i) {
                    row.extend(rrow.clone());
                }
                rows.push(row);
            }
            // cwd/model below the whole multi-column block.
            rows.extend(below);
        } else {
            // Stacked: try keeping the mascot, then drop it if height is tight,
            // then trim the tip list as a last resort so the brand row survives.
            let mut chosen: Option<(Vec<Vec<Cell>>, bool)> = None;
            for m in [!left.is_empty(), false] {
                let mascot_h = if m { left.len() } else { 0 };
                if fixed_rows + mascot_h > max_welcome_rows {
                    continue;
                }
                let avail = max_welcome_rows - fixed_rows - mascot_h;
                for ncols in (2..=max_tip_cols).rev() {
                    let cols = columns_for_n(ncols);
                    if cols.len() < 2 {
                        continue;
                    }
                    let (block, width) = build_multi_col_block(&cols);
                    if width <= content_w && block.len() <= avail {
                        chosen = Some((block, m));
                        break;
                    }
                }
                if chosen.is_none()
                    && single_block_w <= content_w
                    && single_col_block.len() <= avail
                {
                    chosen = Some((single_col_block.clone(), m));
                }
                if chosen.is_some() {
                    break;
                }
            }
            let (stacked_rows, use_mascot) = chosen.unwrap_or_else(|| {
                let avail = max_welcome_rows.saturating_sub(fixed_rows);
                let mut trimmed = Vec::new();
                if avail >= 1 {
                    trimmed.push(heading_row.clone());
                    let take = avail.saturating_sub(1).min(tip_rows.len());
                    trimmed.extend(tip_rows.iter().take(take).cloned());
                }
                (trimmed, false)
            });
            if use_mascot {
                rows.extend(left);
            }
            rows.extend(below);
            for rrow in &mut { stacked_rows } {
                clamp_cell_row(rrow, content_w);
                let mut row = Vec::new();
                push_str_cells(&mut row, &" ".repeat(PAD_COL), &CellStyle::default());
                row.extend(rrow.clone());
                rows.push(row);
            }
        }

        // Trailing blank so subsequent async events (MCP "已连接",
        // upgrade hints, etc.) don't butt up against the hint row.
        rows.push(Vec::new());

        rows
    }

    pub(super) fn push_welcome(&mut self, model: &str, working_dir: &str) {
        // Roll the random tip pick ONCE per session, then reuse it. `push_welcome`
        // runs again on every resize (via `reflow_body_to_current_width` replaying
        // the logged `UiLine::Welcome`), so rolling here unconditionally would
        // re-roll the tips on every resize — instead reuse the persisted
        // `welcome_tip_indices` (only `reset()` clears it for a fresh session).
        let chosen = match &self.welcome_tip_indices {
            Some(chosen) => chosen.clone(),
            None => {
                let mut rng = rand::thread_rng();
                let chosen = crate::render::welcome_tips::choose_pool_indices(&mut rng);
                self.welcome_tip_indices = Some(chosen.clone());
                chosen
            }
        };
        let rows = self.build_welcome_rows(model, working_dir, &chosen);
        self.welcome_banner = Some((model.to_string(), working_dir.to_string(), chosen));
        self.welcome_line_count = rows.len();
        for row in rows {
            self.push_body_row(row);
        }
    }

    /// Record a permanent body `UiLine` into `body_log` so a later
    /// resize can reflow it at the new width. No-op while replaying (so
    /// the reflow itself can't grow the log) and for transient / footer
    /// / modal variants (re-derived from live state by `paint_frame`).
    /// Consecutive streaming-text deltas are merged so per-token
    /// streaming produces one log entry per assistant paragraph, not
    /// one per token.
    pub(super) fn log_body_event(&mut self, line: &UiLine) {
        if self.replaying {
            return;
        }
        match line {
            // Transient / footer / modal: never part of the permanent
            // transcript, so re-derived from live state on every frame.
            UiLine::InputPrompt { .. }
            | UiLine::StreamingBox { .. }
            | UiLine::Spinner { .. }
            | UiLine::ClearTransient
            | UiLine::InputCommit
            | UiLine::DiffPanel { .. }
            | UiLine::PtyPanel { .. }
            | UiLine::ModalOverlayClear
            | UiLine::ReasoningPreview(_)
            | UiLine::ToolCallLiveTail { .. } => return,
            _ => {}
        }
        // Coalesce consecutive streaming text: feeding the markdown
        // state machine "he" + "llo\n" yields the same rows as "hello\n"
        // (partial lines buffer in `assistant_line_buf` until the LF),
        // so merging is loss-free and keeps the log ~one entry per
        // paragraph instead of one per token.
        match (self.body_log.last_mut(), line) {
            (Some(UiLine::AssistantText(prev)), UiLine::AssistantText(next)) => {
                prev.push_str(next);
                return;
            }
            (Some(UiLine::ReasoningText(prev)), UiLine::ReasoningText(next)) => {
                prev.push_str(next);
                return;
            }
            (Some(UiLine::CommandOutput(prev)), UiLine::CommandOutput(next)) => {
                prev.push_str(next);
                return;
            }
            _ => {}
        }
        self.body_log.push(line.clone());
        // Bound memory on very long sessions. Once we drop the oldest entry the
        // transcript prefix is unrecoverable by the reflow replay; flag it purely so
        // the resize trace can note the dropped prefix (see `body_log_truncated` —
        // it no longer gates the scrollback wipe).
        if self.body_log.len() > MAX_SCROLLBACK_ROWS {
            self.body_log.remove(0);
            if let Some(idx) = self.live_reasoning_log_idx {
                self.live_reasoning_log_idx = idx.checked_sub(1);
            }
            self.body_log_truncated = true;
        }
    }

    /// Re-render the entire logged transcript at the CURRENT screen
    /// geometry. Drops the old (wrong-width) body state, then replays
    /// `body_log` through the normal `render()` path so every line —
    /// welcome banner, user messages, assistant markdown, tool output —
    /// re-wraps to the new width and re-promotes the correct overflow
    /// into native scrollback via the append-only LF path. This is the
    /// width-correct replacement for the old clip-based body re-emit,
    /// which truncated rows instead of reflowing them. The caller owns
    /// the surrounding terminal wipe and sync envelope.
    pub(super) fn reflow_body_to_current_width(&mut self) {
        // Drop pre-reflow body + all state derived from it; the replay
        // rebuilds every field from scratch at the new width.
        self.body_lines.clear();
        self.scrolled_off = 0;
        self.welcome_line_count = 0;
        self.welcome_banner = None;
        self.message_marks.clear();
        self.assistant_line_buf.clear();
        self.reasoning_line_buf.clear();
        self.live_reasoning_row = None;
        self.live_reasoning_log_idx = None;
        self.md_state.reset();
        self.live_group = None;
        self.inflight_tool = None;
        self.inflight_tool_rows = 0;
        self.inflight_hint = None;
        self.inflight_output.clear();
        self.inflight_icon.clear();
        self.inflight_meta.clear();
        self.live_spinner_active = false;
        self.live_spinner_spacer_active = false;
        self.live_spinner_tail_compacted = false;
        self.user_input_tail_compacted = false;
        self.force_continuous_body_projection = false;
        self.last_mark_was_assistant = false;
        self.last_block_was_reasoning = false;
        self.skip_body_scroll_count = 0;
        // Take the log out so `render()` can borrow `self` mutably; the
        // `replaying` guard makes the re-log a no-op regardless.
        let log = std::mem::take(&mut self.body_log);
        self.replaying = true;
        for ev in &log {
            self.render(ev.clone());
        }
        self.replaying = false;
        self.body_log = log;
        // Re-attach live preview tracking to the replayed header row (if any)
        // and its matching log slot so mid-stream preview refreshes continue to
        // work after the width change.
        if self.live_reasoning_row.is_some() {
            self.live_reasoning_log_idx = self
                .body_log
                .iter()
                .rposition(|line| matches!(line, UiLine::ReasoningHeader(_)));
        }
    }

    /// Rebuild a bounded suffix of the retained body into native scrollback.
    /// The complete model remains available for marks and later rendering.
    pub(super) fn replay_bounded_scrollback(&mut self, max_rows: usize) {
        let full_body = std::mem::take(&mut self.body_lines);
        let suffix_start = full_body.len().saturating_sub(max_rows);
        let retained_rows: Vec<Vec<Cell>> = full_body[suffix_start..].to_vec();

        self.scrolled_off = 0;
        self.force_physical_body_emit = true;
        for row in retained_rows {
            if self.next_body_emit_row() > 0 {
                self.emit_body_line_inner(&row, 0);
            }
            self.body_lines.push(row);
        }
        self.force_physical_body_emit = false;

        let visible_rows = self.body_lines.len().saturating_sub(self.scrolled_off);
        self.body_lines = full_body;
        self.scrolled_off = self.body_lines.len().saturating_sub(visible_rows);
    }

    pub(super) fn replay_legacy_conhost_scrollback(&mut self) {
        self.replay_bounded_scrollback(LEGACY_CONHOST_REFLOW_MAX_ROWS);
    }

    pub(super) fn reflow_welcome_prefix(&mut self) {
        let Some((model, working_dir, chosen)) = self.welcome_banner.clone() else {
            return;
        };
        if self.welcome_line_count == 0 || self.body_lines.len() < self.welcome_line_count {
            return;
        }
        let rows = self.build_welcome_rows(&model, &working_dir, &chosen);
        let old_len = self.welcome_line_count;
        let new_len = rows.len();
        self.body_lines.splice(0..old_len, rows.into_iter());
        self.welcome_line_count = new_len;
        if let Some(idx) = self.live_reasoning_row {
            self.live_reasoning_row = if idx >= old_len {
                Some(idx - old_len + new_len)
            } else {
                None
            };
        }
    }

    pub(super) fn push_user_message(&mut self, text: &str, attachments: &[usize]) {
        // A new user block owns its leading paragraph boundary. Reuse the
        // previous turn's trailing blank when present; otherwise insert one so
        // navigation anchors point at the chevron rather than the spacer.
        let tail_is_blank = self
            .body_lines
            .last()
            .is_none_or(|row| row.iter().all(|cell| cell.ch == ' '));
        if !tail_is_blank {
            self.push_body_row(Vec::new());
        }
        self.mark_message(crate::render::MarkKind::User);
        self.last_mark_was_assistant = false;
        self.last_block_was_reasoning = false;
        let safe = scrub_controls(text);

        let bg = self.style_panel_bg();

        // No panel background (NO_COLOR / colours disabled): keep the original
        // plain layout byte-for-byte so nothing regresses.
        if bg.bg.is_none() {
            let accent = self.style_bold(Role::Accent);
            let text_style = CellStyle::default();
            self.push_body_prefixed_cont(
                self.caps.prompt_chevron(),
                &accent,
                self.caps.prompt_continuation_bar(),
                &accent,
                &safe,
                &text_style,
            );
            let muted = self.style_for(Role::Muted);
            for n in attachments {
                self.push_body_text(&format!("└ [Image #{}]", n), &muted);
            }
            self.push_body_row(Vec::new());
            self.md_state.reset();
            return;
        }

        let w = (self.screen.width() as usize).saturating_sub(PAD_COL);

        // Marker / text / attachment styles keep their fg but gain the panel
        // bg so the colour sits behind the whole block.
        let mut accent = self.style_bold(Role::Accent);
        accent.bg = bg.bg;
        let text_style = bg.clone();
        let mut muted = self.style_for(Role::Muted);
        muted.bg = bg.bg;

        // Content rows: `❯ ` on the first row, then a plain bg-filled indent of
        // equal width on continuation rows. The panel background now delineates
        // the block, so the coloured `▎` continuation bar is redundant — drop it,
        // keeping the indent so wrapped/multi-line text stays aligned and the
        // background has no left-edge hole.
        let chevron = self.caps.prompt_chevron();
        let cont_indent = " ".repeat(crate::width::display_width(chevron));
        let mut rows = self.build_prefixed_rows(
            chevron,
            &accent,
            &safe,
            &text_style,
            Some((cont_indent.as_str(), &bg)),
        );
        for row in &mut rows {
            Self::pad_row_to_width(row, w, bg.clone());
        }
        for row in rows {
            self.push_body_row(row);
        }

        // Attachment rows live inside the block. Reuse build_prefixed_rows with
        // a PAD_COL-wide bg indent as the "prefix" so glyph downgrade + wrap
        // (to width − 2·PAD_COL) match the plain `push_body_text` path.
        for n in attachments {
            let indent = " ".repeat(PAD_COL);
            let mut arows = self.build_prefixed_rows(
                &indent,
                &bg,
                &format!("└ [Image #{}]", n),
                &muted,
                Some((&indent, &bg)),
            );
            for row in &mut arows {
                Self::pad_row_to_width(row, w, bg.clone());
            }
            for row in arows {
                self.push_body_row(row);
            }
        }

        // Keep the usual paragraph gap after the user message, but let the
        // panel background hug the actual content without top/bottom padding.
        self.push_body_row(Vec::new());
        self.md_state.reset();
    }

    /// Build a single child row for a live tool-group. Downgrades decorative
    /// glyphs, scrubs controls, and renders muted + width-clipped via
    /// `build_one_row` — bash children now read `  └ Bash <cmd>` like any other
    /// child (no `$` prefix / accent). Called from both the initial
    /// `ToolGroupRender` child loop and the `ToolGroupChildUpdate` in-place
    /// rewrite path so both share identical width and styling behaviour.
    pub(super) fn build_group_child_row(&self, text: &str, muted: &CellStyle) -> Vec<Cell> {
        let unicode = self.caps.unicode_symbols;
        let screen_w = self.screen.width();
        let downgr = crate::glyph::downgrade_glyphs(text, unicode);
        let safe = scrub_controls(&downgr);
        let avail = (screen_w as usize).saturating_sub(PAD_COL).max(1);
        let safe = crate::width::truncate_with_ellipsis(&safe, avail);
        // Parallel batch children keep the branch glyph/status muted, but the
        // tool name uses the same accent blue as single-tool rows so parallel
        // names don't collapse into flat grey text.
        let marker = if unicode { "\u{2514} " } else { "` " };
        let Some(pos) = safe.find(marker) else {
            return build_one_row(&safe, muted, screen_w, unicode);
        };
        let rest_start = pos + marker.len();
        let rest = &safe[rest_start..];
        let name_end = rest
            .find('(')
            .or_else(|| rest.find(' '))
            .unwrap_or(rest.len());
        let (name, tail) = rest.split_at(name_end);
        if name.is_empty() {
            return build_one_row(&safe, muted, screen_w, unicode);
        }
        let mut row = Vec::new();
        push_str_cells(&mut row, &safe[..rest_start], muted);
        let name_style = self.style_bold(Role::ToolName);
        push_str_cells(&mut row, name, &name_style);
        push_str_cells(&mut row, tail, muted);
        clip_cells_to_width(&row, avail)
    }
}
