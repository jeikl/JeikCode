// crates/jeikcode-tuix/src/render/retained.rs
//
// Retained-mode `Renderer` implementation — the alternative to
// `AnsiRenderer`. Enabled by `JEIKCODE_TUIX_RETAINED=1` (dual-track
// until Phase 6).
//
// Phase 2 scope: smoke test of the plumbing. Only `InputPrompt`
// actually draws anything; every other `UiLine` is a no-op.
// Phase 3 fills in the full footer (rules / spinner / menu / status);
// Phase 4 adds body append (scroll_up + draw). Phase 5 adds the 16ms
// frame-coalesce tick. Phase 6 deletes `AnsiRenderer`.
//
// Architecture:
//   event_loop ── UiLine ─▶ RetainedRenderer ── updates widget state
//                                           ── re-draws into Screen
//                                           ── render_diff → bytes
//                                           ── out.write_all(bytes)

use std::fs::File;
use std::io::{BufWriter, Stdout, Write};

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;

use super::cell::{push_str_cells, push_str_cells_sgr, serialize_row, Cell, CellStyle};
use super::screen::Screen;
use super::theme::{role, Role};
use super::{
    DiffPanelRow, DiffPanelSpan, DiffPanelTone, MenuPayload, Renderer, StatusLine, SystemEventTone,
    TasksPanelView, UiLine,
};
use crate::i18n::{t, Msg};
use crate::sanitize::scrub_controls;
use crate::terminal::TerminalCaps;
use crossterm::style::Color;
use jeikcode_coding;

const PAD_COL: usize = 2;

/// Max body_lines kept in the in-app scrollback buffer (matches alt-screen).
/// Bounded so memory doesn't grow without limit on long sessions.
pub const MAX_SCROLLBACK_ROWS: usize = 5000;

/// Match Codex's conservative fallback for unidentified terminals. Classic
/// conhost cannot usefully retain an unbounded resize replay and may fastfail
/// on very large ANSI bursts.
const LEGACY_CONHOST_REFLOW_MAX_ROWS: usize = 1000;

/// Hard cap on the partial-line buffer for streaming assistant text. It's
/// normally drained per newline; this bounds a pathological newline-less stream
/// so it can't grow the buffer until allocation fails. 1 MiB ≫ any real line.
const ASSISTANT_LINE_BUF_MAX: usize = 1 << 20;

/// Append one stream chunk and remove its complete-line prefix.
/// The existing buffer has no newline, so only the new chunk needs a scan.
fn append_stream_chunk(buffer: &mut String, chunk: &str) -> Option<String> {
    let buffered_len = buffer.len();
    let last_newline = chunk.rfind('\n');
    buffer.push_str(chunk);
    let split_at = buffered_len + last_newline? + 1;
    Some(buffer.drain(..split_at).collect())
}

/// Word-aware display-width wrapping for human-facing prompt prose. English
/// breaks at spaces; oversized tokens and CJK fall back to grapheme-safe wrap.
fn wrap_prompt_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for token in text.split_whitespace() {
        let token_width = crate::width::display_width(token);
        if token_width > width {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            let mut chunks = crate::width::wrap_line_to_width(token, width);
            if let Some(last) = chunks.pop() {
                lines.extend(chunks);
                current_width = crate::width::display_width(&last);
                current = last;
            }
            continue;
        }
        let separator = usize::from(!current.is_empty());
        if current_width + separator + token_width > width {
            lines.push(std::mem::take(&mut current));
            current.push_str(token);
            current_width = token_width;
        } else {
            if separator == 1 {
                current.push(' ');
            }
            current.push_str(token);
            current_width += separator + token_width;
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

struct UserInputRows {
    rows: Vec<Vec<Cell>>,
    /// Full rendered range belonging to the active option/input/submit row.
    active: std::ops::Range<usize>,
}

impl std::ops::Deref for UserInputRows {
    type Target = [Vec<Cell>];

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

/// Hard cap on how many rows the input box may DISPLAY before it scrolls
/// internally. Bounds the footer so a long paste / typed text can't grow it
/// past the screen height (the overflow bug). This caps DISPLAY only — the
/// full text always lives in `input_buf` and is sent verbatim on submit.
const MAX_INPUT_ROWS: usize = 6;

/// Render context usage as `12.3k/131k tok` when both used and window
/// are known, or `12.3k tok` when only the used count is known (provider
/// hasn't reported its window yet, e.g. pre-config or fallback).
///
/// Unit ladder is k below 1M and m at/above 1M, so a 1_000_000-token
/// window reads as `1m` instead of the visually-confusing `1000k`. Round
/// values stay clean (`1m`, `131k`); non-round values get one decimal
/// (`1.5m`, `10.4k`).
fn format_ctx_usage(used: usize, window: usize) -> String {
    let used_label = format_tok_count(used, /*round_clean=*/ false);
    if window == 0 {
        format!("{} tok", used_label)
    } else {
        let window_label = format_tok_count(window, /*round_clean=*/ true);
        // Always surface the utilization percentage so the user can watch the
        // context fill toward the auto-compaction threshold (~70%), not only
        // once it's near-full. Auto-compaction at 0.7 was effectively invisible
        // when the % only appeared at >=90%.
        let pct = (used as f64 / window as f64 * 100.0).round() as u64;
        format!("{}/{} tok ({}%)", used_label, window_label, pct)
    }
}

/// Marker prefix for the dedicated footer goal row. A width-1 BMP "ring" from
/// the Geometric Shapes block when the terminal's font has it, ASCII `*`
/// otherwise — the SAME `unicode_symbols` gate the spinner (`◐`→`|/-\`) and
/// ellipsis (`…`→`...`) use, so Windows legacy conhost / Consolas don't show
/// `□` tofu. Deliberately NOT an emoji (e.g. 🎯): emoji width is rendered
/// inconsistently across terminals and would drift every column after it in the
/// cell-diff renderer, and emoji font coverage is far spottier than Geometric
/// Shapes. Both variants are width-1 + a trailing space, so the layout math is
/// identical either way.
fn goal_marker(unicode: bool) -> &'static str {
    if unicode {
        "◎ "
    } else {
        "* "
    }
}

/// The three display segments of the dedicated footer goal row, width-fitted:
/// `(marker, condition, meta)`. The caller styles each independently — marker as
/// an accent, condition as normal text, `meta` (` · round N · elapsed`) muted —
/// so the row reads as a calm persistent status with hierarchy, not a loud
/// activity line. Joining the three reproduces the full row text.
///
/// `round` is shown verbatim (callers pass a 1-based value). Elapsed is `13s`
/// under a minute else `2m13s`. The meta is RESERVED (always shown); the
/// condition fills the remaining columns and is truncated with `…`. When the row
/// is too narrow for any condition, the condition (and the leading separator)
/// drop entirely but round/elapsed survive. CJK/width-safe via `crate::width`.
fn goal_row_parts(
    condition: &str,
    round: u32,
    elapsed_secs: u64,
    max_cols: usize,
    unicode: bool,
) -> (&'static str, String, String) {
    let condition = goal_condition_preview(condition);
    let marker = goal_marker(unicode);
    let m = elapsed_secs / 60;
    let s = elapsed_secs % 60;
    let elapsed = if m == 0 {
        format!("{s}s")
    } else {
        format!("{m}m{s}s")
    };
    let icon_w = crate::width::display_width(marker);
    let meta = format!(" · round {round} · {elapsed}");
    let meta_w = crate::width::display_width(&meta);
    let cond_budget = max_cols.saturating_sub(icon_w).saturating_sub(meta_w);
    if cond_budget == 0 {
        // Too narrow for any condition — drop it (and the leading separator),
        // keep marker + round/elapsed, truncating the meta to the cols left.
        let bare = format!("round {round} · {elapsed}");
        let meta_only = crate::width::truncate_to_width(&bare, max_cols.saturating_sub(icon_w));
        return (marker, String::new(), meta_only);
    }
    let cond = crate::width::truncate_with_ellipsis(&condition, cond_budget);
    (marker, cond, meta)
}

fn goal_condition_preview(condition: &str) -> String {
    let mut lines = condition
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{first}…")
    } else {
        first.to_string()
    }
}

/// Full goal-row text (marker + condition + meta joined). Thin wrapper over
/// [`goal_row_parts`] for width assertions / tests; the renderer styles the
/// parts separately via `goal_row_parts` directly.
#[cfg(test)]
fn format_goal_row(
    condition: &str,
    round: u32,
    elapsed_secs: u64,
    max_cols: usize,
    unicode: bool,
) -> String {
    let (marker, cond, meta) = goal_row_parts(condition, round, elapsed_secs, max_cols, unicode);
    format!("{marker}{cond}{meta}")
}

/// Phase-aware version of `goal_row_parts`: returns `(marker, body, meta)` for
/// the four badge states. The caller
/// styles each segment independently; joining them reproduces the full row text.
///
/// - **Pursuing**: delegates to `goal_row_parts` (condition + round + elapsed).
/// - **PausedAtCap**: `⏸ goal 暂停 · 已达 {round} 轮 · 继续对话即推进`.
/// - **Satisfied**: `✓ goal 已达成 · /goal clear 结束`.
fn goal_row_parts_phase(
    condition: &str,
    round: u32,
    elapsed_secs: u64,
    max_cols: usize,
    unicode: bool,
    phase: jeikcode_coding::GoalPhase,
) -> (&'static str, String, String) {
    match phase {
        jeikcode_coding::GoalPhase::Pursuing => {
            goal_row_parts(condition, round, elapsed_secs, max_cols, unicode)
        }
        jeikcode_coding::GoalPhase::Paused => {
            let marker = if unicode { "⏸ " } else { "* " };
            fit_fixed_goal_row(
                marker,
                "goal 已暂停",
                " · 继续对话即恢复 · /goal stop 结束",
                max_cols,
            )
        }
        jeikcode_coding::GoalPhase::PausedAtCap => {
            let marker = if unicode { "⏸ " } else { "* " };
            let meta = format!(" · 已达 {round} 轮 · 继续对话即推进");
            fit_fixed_goal_row(marker, "goal 暂停", &meta, max_cols)
        }
        jeikcode_coding::GoalPhase::Satisfied => {
            let marker = if unicode { "✓ " } else { "* " };
            fit_fixed_goal_row(marker, "goal 已达成", " · /goal clear 结束", max_cols)
        }
        jeikcode_coding::GoalPhase::Ended => {
            // Ended rows are never constructed (goal_condition is cleared first),
            // but fall back to Pursuing display defensively.
            goal_row_parts(condition, round, elapsed_secs, max_cols, unicode)
        }
    }
}

fn fit_fixed_goal_row(
    marker: &'static str,
    body: &str,
    meta: &str,
    max_cols: usize,
) -> (&'static str, String, String) {
    let budget = max_cols.saturating_sub(crate::width::display_width(marker));
    let body_width = crate::width::display_width(body);
    if body_width >= budget {
        return (
            marker,
            crate::width::truncate_with_ellipsis(body, budget),
            String::new(),
        );
    }
    (
        marker,
        body.to_string(),
        crate::width::truncate_with_ellipsis(meta, budget - body_width),
    )
}

/// Phase-aware full goal-row text. Thin wrapper over [`goal_row_parts_phase`]
/// for tests; the renderer uses `goal_row_parts_phase` directly for styling.
#[cfg(test)]
fn format_goal_row_phase(
    condition: &str,
    round: u32,
    elapsed_secs: u64,
    max_cols: usize,
    unicode: bool,
    phase: jeikcode_coding::GoalPhase,
) -> String {
    let (marker, body, meta) =
        goal_row_parts_phase(condition, round, elapsed_secs, max_cols, unicode, phase);
    format!("{marker}{body}{meta}")
}

const MAX_TODO_PANEL_ROWS: usize = 7;
/// Header + at most three live children + one folded terminal/pending summary.
const MAX_SUBTASK_PANEL_ROWS: usize = 6;
const MAX_VISIBLE_RUNNING_SUBTASKS: usize = 3;

fn format_subtask_progress(activity: &str, elapsed: &str, tokens: u64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let tokens = crate::i18n::fmt_tokens(tokens as usize);
    let metadata = [
        format!(" \u{b7} {elapsed} \u{b7} \u{2191} {tokens} tokens"),
        format!(" \u{b7} {elapsed} \u{b7} \u{2191}{tokens}"),
        format!(" {elapsed} \u{2191}{tokens}"),
        format!("\u{2191}{tokens}"),
    ]
    .into_iter()
    .find(|candidate| crate::width::display_width(candidate) <= width);

    let Some(metadata) = metadata else {
        return crate::width::truncate_to_width(&format!("\u{2191}{tokens}"), width);
    };
    let activity_width = width.saturating_sub(crate::width::display_width(&metadata));
    let activity = crate::width::truncate_with_ellipsis(&scrub_controls(activity), activity_width);
    crate::width::truncate_to_width(&format!("{activity}{metadata}"), width)
}

fn clamp_cell_row(row: &mut Vec<Cell>, width: usize) {
    if row.len() <= width {
        return;
    }
    row.truncate(width);
    // Never leave the leading half of a wide glyph at the right edge.
    if row.last().is_some_and(|cell| cell.width > 1) {
        row.pop();
    }
}

/// One logical row of the collapsed todo panel. Pure structure — glyphs,
/// i18n words, styling and width-fitting are applied in `build_todo_rows`.
#[derive(Debug, Clone, PartialEq)]
enum TodoPanelRow {
    /// A blank spacer row prepended before the Header to add visual breathing
    /// room between the transcript body and the todo panel.
    Spacer,
    Header {
        completed: usize,
        in_progress: usize,
        total: usize,
    },
    Item {
        /// 0-based position in the FULL todo list, rendered as `#{index+1}`.
        index: usize,
        status: jeikcode_capabilities::tools::todo::TodoStatus,
        content: String,
    },
    More {
        hidden: usize,
    },
}

/// Collapse a todo list into at most `max_rows` panel rows (incl. spacer + header).
///
/// When the whole list fits, every item shows in order. Otherwise a WINDOW around
/// the current frontier (in-progress / first pending) shows recent history + the
/// current/next work; pending items hidden below become a single `More` row. Items
/// hidden above need no indicator — the header already reports the done/open totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TodoWindow {
    start: usize,
    end: usize,
    hidden_below: usize,
    auto_start: usize,
    anchor: usize,
}

fn todo_anchor(items: &[(jeikcode_capabilities::tools::todo::TodoStatus, String)]) -> usize {
    use jeikcode_capabilities::tools::todo::TodoStatus;
    items
        .iter()
        .position(|(s, _)| *s == TodoStatus::InProgress)
        .or_else(|| items.iter().position(|(s, _)| *s == TodoStatus::Pending))
        .unwrap_or(items.len().saturating_sub(1))
}

fn todo_window(
    items_len: usize,
    anchor: usize,
    body_budget: usize,
    scroll_offset: isize,
) -> TodoWindow {
    if items_len == 0 || body_budget == 0 {
        return TodoWindow {
            start: 0,
            end: 0,
            hidden_below: 0,
            auto_start: 0,
            anchor: 0,
        };
    }
    let mut auto_start = items_len.saturating_sub(body_budget);
    if auto_start > anchor {
        auto_start = anchor;
    }
    let max_start = items_len.saturating_sub(1);
    let start = (auto_start as isize + scroll_offset).clamp(0, max_start as isize) as usize;
    let mut end = (start + body_budget).min(items_len);
    if items_len - end > 0 {
        end = end.saturating_sub(1); // reserve the last row for the `+N more` marker
    }
    if end < start {
        end = start;
    }
    TodoWindow {
        start,
        end,
        hidden_below: items_len.saturating_sub(end),
        auto_start,
        anchor,
    }
}

fn todo_panel_rows(
    items: &[(jeikcode_capabilities::tools::todo::TodoStatus, String)],
    completed: usize,
    in_progress: usize,
    total: usize,
    max_rows: usize,
    scroll_offset: isize,
) -> Vec<TodoPanelRow> {
    // Spacer goes first — one blank line between the transcript body above and
    // the `☐ Todos` header, so the panel doesn't feel cramped. But on a terminal
    // too short to afford the cosmetic row (max_rows < 2) we drop it, so the
    // panel never emits more rows than max_rows.
    let mut rows = if max_rows >= 2 {
        vec![
            TodoPanelRow::Spacer,
            TodoPanelRow::Header {
                completed,
                in_progress,
                total,
            },
        ]
    } else {
        vec![TodoPanelRow::Header {
            completed,
            in_progress,
            total,
        }]
    };
    // body_budget = whatever's left after the header (+ spacer when present).
    let body_budget = max_rows.saturating_sub(rows.len());
    if body_budget == 0 {
        return rows;
    }

    // If the WHOLE list fits, show every item in order with its real status
    // (✔ completed, ☐ open) — no fold, no `+N more`, no padding. Only when the
    // list overflows the budget do we fall through to the scrolled/folded view.
    if items.len() <= body_budget {
        for (i, (status, content)) in items.iter().enumerate() {
            rows.push(TodoPanelRow::Item {
                index: i,
                status: *status,
                content: content.clone(),
            });
        }
        return rows;
    }

    // Overflow: show a WINDOW of items around the current frontier by default
    // (in-progress / first pending / last), and let PageUp/PageDown shift the
    // window via `scroll_offset`. Hidden items below fold into `+N more`; the
    // footer draws a small scrollbar beside the window.
    let anchor = todo_anchor(items);
    let window = todo_window(items.len(), anchor, body_budget, scroll_offset);
    for (idx, (status, content)) in items.iter().enumerate().take(window.end).skip(window.start) {
        rows.push(TodoPanelRow::Item {
            index: idx,
            status: *status,
            content: content.clone(),
        });
    }
    if window.hidden_below > 0 {
        rows.push(TodoPanelRow::More {
            hidden: window.hidden_below,
        });
    }
    rows
}

/// Format a token count using k/m units. `round_clean=true` drops the
/// decimal when the value is an exact multiple of the unit (used for
/// the model's advertised window — `128_000` → `128k`, `1_000_000` →
/// `1m`). `round_clean=false` always emits one decimal at unit scale
/// (used for the live counter — `10_400` → `10.4k`, `1_500_000` → `1.5m`).
fn format_tok_count(n: usize, round_clean: bool) -> String {
    if n >= 1_000_000 {
        if round_clean && n % 1_000_000 == 0 {
            format!("{}m", n / 1_000_000)
        } else {
            format!("{:.1}m", (n as f64) / 1_000_000.0)
        }
    } else if n >= 1000 {
        if round_clean && n % 1000 == 0 {
            format!("{}k", n / 1000)
        } else if round_clean {
            format!("{:.0}k", (n as f64) / 1000.0)
        } else {
            format!("{:.1}k", (n as f64) / 1000.0)
        }
    } else {
        format!("{}", n)
    }
}

// ── Markdown → Cell parser ─────────────────────────────────────────
//
// `crate::markdown::render_line` returns an ANSI-tinted string: the
// markdown text with SGR escapes embedded (e.g. `**bold**` →
// `\x1b[1mbold\x1b[22m`, `` `code` `` → `\x1b[97mcode\x1b[39m`).
// AnsiRenderer wrote those bytes straight to stdout. Retained mode
// works on `Cell`s, so we parse the ANSI string back into a stream
// of cells carrying their computed style. Minimal parser — handles
// only the SGR vocabulary our markdown crate emits:
//
//   1     bold on
//   22    bold off
//   3     italic on   (folded — CellStyle has no italic bit, so
//                      italic text renders plain. Same visual loss
//                      we'd have without markdown support at all;
//                      acceptable for Phase 6.)
//   23    italic off
//   7     reverse on
//   27    reverse off
//   39    fg default
//   90    fg DarkGrey (borders / soft headings)
//   97    fg White (inline code / code blocks — bright white)
//   0     reset everything
//
// Other SGR params (RGB, 256-color, italic, underline) are silently
// ignored — the glyph still renders with the current accumulated
// style. CSI sequences with a non-`m` final byte are skipped whole.

/// Map a mascot cell's `(top, bottom)` subpixel colours to a rendered cell.
/// Uses `▄` (lower-half) when ONLY the bottom is coloured so the transparent
/// top stays the terminal background — NOT `▀` with a `None` fg, which paints
/// the top half in the terminal's default fg (the "dark bar across the ears"
/// bug). A cell whose two subpixels share one colour becomes a foreground-only
/// `█` (no background required); only a mixed-colour cell falls back to
/// `▀` with fg=top / bg=bottom.
fn mascot_cell(top_c: Option<Color>, bot_c: Option<Color>) -> Cell {
    match (top_c, bot_c) {
        (None, None) => Cell::blank(),
        (Some(t), None) => Cell {
            ch: '▀',
            style: CellStyle {
                fg: Some(t),
                bg: None,
                ..CellStyle::default()
            },
            width: 1,
        },
        (None, Some(b)) => Cell {
            ch: '▄',
            style: CellStyle {
                fg: Some(b),
                bg: None,
                ..CellStyle::default()
            },
            width: 1,
        },
        (Some(t), Some(b)) if t == b => Cell {
            ch: '█',
            style: CellStyle {
                fg: Some(t),
                bg: None,
                ..CellStyle::default()
            },
            width: 1,
        },
        (Some(t), Some(b)) => Cell {
            ch: '▀',
            style: CellStyle {
                fg: Some(t),
                bg: Some(b),
                ..CellStyle::default()
            },
            width: 1,
        },
    }
}

/// Parse an ANSI-tinted markdown string into one or more cell
/// lines, split on `\n`. Wide glyphs get one real cell + N-1
/// `Cell::continuation()` cells so `cell_index == terminal_column`
/// stays true.
fn parse_markdown_to_cells(s: &str) -> Vec<Vec<Cell>> {
    let mut lines: Vec<Vec<Cell>> = vec![Vec::new()];
    let mut style = CellStyle::default();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next(); // consume '['
                let mut params = String::new();
                while let Some(&p) = chars.peek() {
                    chars.next();
                    if p.is_ascii_alphabetic() || p == '~' {
                        if p == 'm' {
                            apply_sgr(&params, &mut style);
                        }
                        break;
                    }
                    params.push(p);
                }
            }
            continue;
        }
        if c == '\n' {
            lines.push(Vec::new());
            continue;
        }
        let w = crate::width::cell_char_width(c).unwrap_or(1);
        if w == 0 {
            continue;
        }
        lines.last_mut().unwrap().push(Cell {
            ch: c,
            style: style.clone(),
            width: w as u8,
        });
        for _ in 1..w {
            lines.last_mut().unwrap().push(Cell::continuation());
        }
    }
    lines
}

/// Clip a cell row to at most `max_cols` display columns. Drops
/// trailing cells (including their continuation cells) so the total
/// `cell.width` sum of the returned row is ≤ `max_cols`. A wide
/// glyph that straddles `max_cols` is dropped whole — we never emit
/// the left half without its continuation, which would leak into
/// the next line on real terminals once auto-wrap kicks in.
///
/// Used on the resize path to make cached `body_lines` (built for
/// the OLD screen width) safe to re-emit against a narrower new
/// terminal. Without this, `serialize_row` would emit glyphs past
/// the right edge; the terminal's own auto-wrap then spills them
/// into the next row — which is the footer strip or a phantom body
/// row — producing the "everything shifted by one column and the
/// footer has garbage in it" symptom after a resize-smaller drag.
fn clip_cells_to_width(cells: &[Cell], max_cols: usize) -> Vec<Cell> {
    if max_cols == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(cells.len().min(max_cols));
    let mut used = 0usize;
    for cell in cells {
        let w = cell.width as usize;
        if w > 0 && used + w > max_cols {
            break;
        }
        out.push(cell.clone());
        used += w;
    }
    out
}

/// Cell-based wrap: splits a cell sequence into chunks whose sum
/// of `cell.width` stays ≤ `max_cols`. Continuation cells (width 0)
/// travel with their preceding real cell — the combined "grapheme"
/// never splits mid-wide-glyph.
fn wrap_cells_to_width(cells: &[Cell], max_cols: usize) -> Vec<Vec<Cell>> {
    if max_cols == 0 || cells.is_empty() {
        return vec![cells.to_vec()];
    }
    let mut chunks: Vec<Vec<Cell>> = vec![Vec::new()];
    let mut cur_width = 0usize;
    for cell in cells {
        let w = cell.width as usize;
        if w > 0 && cur_width + w > max_cols && !chunks.last().unwrap().is_empty() {
            chunks.push(Vec::new());
            cur_width = 0;
        }
        chunks.last_mut().unwrap().push(cell.clone());
        cur_width += w;
    }
    chunks
}

fn apply_sgr(params: &str, style: &mut CellStyle) {
    // Reuse the single SGR parser from the cell module so markdown/theme
    // colours support 256-colour and truecolor (including the WebUI-derived
    // palette tokens emitted by highlight::theme).
    crate::render::cell::apply_sgr_params(params, style);
}

pub struct RetainedRenderer<W: Write + Send> {
    out: W,
    caps: TerminalCaps,
    screen: Screen,
    // ── widget state ──
    input_buf: String,
    input_cursor_byte: usize,
    menu: Option<MenuPayload>,
    status: StatusLine,
    /// Marker numbers (`N`) that should render as `└ [Image #N]`
    /// preview rows directly under the input box. Pre-computed by
    /// `event_loop::compute_input_attachments` (intersect of buffer
    /// `[Image #N]` markers with `pending_image_markers` +
    /// `pending_recalled_attachments`), so we draw a row only when
    /// the buffer text really maps to image bytes ready to ship —
    /// not for literal `[Image #N]` strings the user typed by hand.
    /// Always rendered in `Role::Muted`, mirroring the post-submit
    /// `UiLine::ImageAttachment` echo style so the visual contract
    /// pre- and post-submit reads identically.
    input_attachments: Vec<usize>,
    // ── body history ──
    /// Pre-wrapped body rows, oldest first. Trimmed when exceeds
    /// 2× screen height. Symbol-bearing rows (`❯`, `▸`, `▶`, `⎿`)
    /// are flush-left at col 0; plain text rows (assistant prose,
    /// errors, cancelled, cmd output, diff, turn separator) carry a
    /// `PAD_COL` indent. `paint_body` just `draw_row`s the last N
    /// directly.
    body_lines: Vec<Vec<Cell>>,
    /// Message boundary markers for "jump to prev/next message" navigation.
    /// Tracks which line_idx marks the start of a User / Assistant / ToolCall / ToolResult message.
    message_marks: Vec<crate::render::MessageMark>,
    /// True if the last mark pushed was `MarkKind::Assistant`. Used to de-duplicate
    /// marks for multi-chunk `UiLine::AssistantText` streams — only the first chunk
    /// of a turn gets a new mark; subsequent chunks within the same assistant turn are silent.
    /// Cleared whenever a User / ToolCall / ToolCallInFlight / TurnSeparator fires.
    last_mark_was_assistant: bool,
    /// True when the latest permanent body block was reasoning (`+ Thought:`).
    /// Drives one blank row above the thinking block and one below it before
    /// the next assistant/tool block, matching the user-message paragraph gap.
    last_block_was_reasoning: bool,
    /// Set by `set_suppress_auto_copy(true)` before history replay
    /// (`/resume`, `/undo`, `jeikcode -c`). Suppresses clipboard writes
    /// and "Copied" hint lines so replay doesn't overwrite the user's
    /// clipboard or inject stale annotations (issue #699).
    suppress_auto_copy: bool,
    /// Master switch for the code-block auto-copy feature (issue #699).
    /// Default OFF: auto-copy silently overwrote the user's clipboard on every
    /// code-block reply, so it is now opt-in via `config.ui.auto_copy_code_blocks`
    /// (or `JEIKCODE_AUTO_COPY`), plumbed in at startup via `set_auto_copy_enabled`.
    /// Explicit `/copy` stays available regardless.
    auto_copy_enabled: bool,
    /// Line-buffer for streaming assistant text — chunks accumulate
    /// here until a `\n` boundary, at which point the completed
    /// physical line is appended to `body_lines`.
    assistant_line_buf: String,
    /// Last sanitized terminal title emitted by the TUI (without marker).
    last_title: Option<String>,
    /// Line-buffer for streaming reasoning text.
    reasoning_line_buf: String,
    /// True when the initial `+ Thought` header was rendered for the current reasoning segment.
    reasoning_header_emitted: bool,
    /// Index into `body_lines` of the collapsed `+ Thought:` row created by
    /// the latest `UiLine::ReasoningHeader`. `UiLine::ReasoningPreview`
    /// rewrites that row in place while reasoning streams (WebUI key-details
    /// parity). Adjusted on front drains and rebuilt by the resize reflow.
    live_reasoning_row: Option<usize>,
    /// Matching slot in `body_log` for the logged `ReasoningHeader`; preview
    /// refreshes update it too so a resize reflow replays the latest preview
    /// without growing the log.
    live_reasoning_log_idx: Option<usize>,
    /// Markdown parser state (code-block tracking, table row
    /// buffering) passed to `crate::markdown::render_line` on each
    /// completed assistant line.
    md_state: crate::markdown::MdState,
    // ── Phase 5: frame coalescing ──
    /// True when widget state has changed since the last frame
    /// emit. `render()` flips this to true instead of painting
    /// immediately; `flush_deferred()` (called every 5ms by the
    /// event loop tick) checks this and does the paint+emit at
    /// most once per tick. An IME burst of 40 keystrokes in 1ms
    /// thus produces ONE frame instead of 40 — the difference
    /// between 40 Mac Terminal repaints and 1.
    dirty: bool,
    /// Footer row count at the last successful emit. When footer
    /// geometry changes (wrap, menu open/close), absolute row
    /// positions of the internal layout stay the same for some
    /// rows but shift for others — and on Mac Terminal.app we've
    /// observed the "rule" rows occasionally rendering as
    /// half-width after such a transition, even though
    /// `cells[row_57]` holds the full 209 dashes. Rather than
    /// chase the terminal-side glitch, we invalidate prev_cells
    /// on geometry change so the next paint emits every row
    /// full-frame, guaranteeing the terminal re-processes the
    /// rule regardless of diff skip.
    last_painted_footer_rows: usize,
    /// Number of upcoming `push_body_row` calls that should overwrite in
    /// place instead of scrolling the body region. Set by
    /// `commit_inflight_tool` when the committed inflight strip occupied
    /// more than one terminal row — each skipped scroll closes one row
    /// of the gap between the last content row and body_bottom.
    /// Decremented on every `emit_body_line_inner` call.
    skip_body_scroll_count: u16,
    /// Number of `body_lines` front entries that have already been
    /// physically promoted to the host terminal's native scrollback via
    /// the bottom-row LF in `emit_body_line_inner`. Monotonically grows
    /// (one increment per overflow LF) and only resets in `reset()`.
    ///
    /// Why this exists: `body_lines` keeps the full history vector so
    /// `message_marks` / `welcome_line_count` / `live_group.child_indices`
    /// can index into it stably. But the VISIBLE window must never include
    /// rows whose copies already sit in native scrollback — otherwise a
    /// tail-pop (spinner clear, approval pop, ImageAttachment, inflight
    /// commit) shrinks `body_lines.len()`, lowers `start = len - cap`,
    /// and re-exposes a row whose `emit_body_line_inner` LF will then
    /// promote it to scrollback a SECOND time. Result: adjacent
    /// duplicates the user sees when scrolling up.
    ///
    /// `paint_body_into_cells` floors `start` at `scrolled_off` and the
    /// overflow check / target row both operate on the live window
    /// `body_lines.len() - scrolled_off`, which makes the visible
    /// region monotonically advance through `body_lines` regardless of
    /// tail mutations.
    scrolled_off: usize,
    /// During bounded scrollback rebuilds we still need the legacy top-down
    /// physical body emit so promoted rows land in native scrollback in order.
    force_physical_body_emit: bool,
    /// Whether the physical screen currently mirrors the retained body rows
    /// (needed before an eager overflow LF when recent short pushes were only
    /// queued for the coalesced cell-diff paint).
    body_screen_synced: bool,
    /// Cached `(model, working_dir, chosen_pool_indices)` so resize rebuilds
    /// the SAME mascot + tips instead of re-rolling the random pick.
    welcome_banner: Option<(String, String, Vec<usize>)>,
    /// The randomly-chosen welcome-tip POOL indices, rolled ONCE per session
    /// and reused for every subsequent welcome render. Deliberately survives
    /// `reflow_body_to_current_width` (a resize clears `welcome_banner` and
    /// replays `body_log`, re-emitting `UiLine::Welcome` → `push_welcome`) so a
    /// resize does NOT re-roll the tips. Reset to `None` only in `reset()` (a
    /// fresh session / `/clear`), where new tips are appropriate.
    welcome_tip_indices: Option<Vec<usize>>,
    /// Number of rows occupied by the welcome banner prefix in
    /// `body_lines`.
    welcome_line_count: usize,
    /// True when `body_lines.last()` is a LIVE spinner row (the
    /// emoji/label pair emitted by `UiLine::Spinner` /
    /// `UiLine::StreamingBox`). A live row gets in-place re-emitted
    /// on each subsequent spinner tick so body_lines doesn't grow
    /// one entry per frame. Any non-spinner body push finalises
    /// the row (flag flips to false) so the last animation frame
    /// stays frozen as a historical paragraph header.
    live_spinner_active: bool,
    /// True when the row immediately before the live spinner is a transient
    /// spacer inserted by `push_or_update_live_spinner`. It is removed with
    /// the spinner and never enters terminal scrollback.
    live_spinner_spacer_active: bool,
    /// True after a painted full-viewport spinner frame temporarily replaced
    /// one older middle row with the newest permanent tail. A following
    /// permanent push must restore the continuous body before emitting LF.
    live_spinner_tail_compacted: bool,
    /// True while a `request_user_input` footer temporarily shows the newest
    /// transcript tail in the smaller body viewport. This is a display-only
    /// projection: `scrolled_off` and `body_lines` remain unchanged. Before a
    /// permanent body row is emitted, the continuous projection is restored so
    /// the terminal LF promotes the same row that `scrolled_off` records.
    user_input_tail_compacted: bool,
    /// One-frame guard used while restoring a compacted user-input projection
    /// before a permanent append. Without it, `paint_frame` would immediately
    /// select the compacted projection again while the footer panel is still
    /// present.
    force_continuous_body_projection: bool,
    /// Set by `emit_body_line_inner` when an overflow LF scrolled the whole
    /// viewport (footer included) up one row; consumed (cleared) by
    /// `take_pending_scroll_flush` so the render worker repaints the footer
    /// the same tick instead of waiting ~5ms for the deferred FlushDeferred.
    pending_scroll_flush: bool,
    /// True between `begin_sync()` and `end_sync()` — a single OUTER DECSET
    /// 2026 envelope spanning a whole multi-operation burst (the `/resume`
    /// replay). While set, `screen.sync_suppressed` is held on so per-frame
    /// `render_diff`s don't emit nested envelopes. Tracked at the renderer
    /// level (not only on `screen`) because `reset()` rebuilds `screen` —
    /// the flag is re-applied to the fresh `screen` so suppression survives.
    in_sync_batch: bool,
    /// `/resume` rebuilds the complete retained model while suppressing eager
    /// terminal writes, then emits one bounded suffix at replay completion.
    history_replay_max_rows: Option<usize>,
    initial_history_replay_active: bool,
    /// When `Some`, the live row at body_bottom is the animated
    /// in-flight tool-call line (`<frame> Bash(cmd)`), not the generic
    /// spinner. The Spinner / StreamingBox tick handlers consult this:
    /// if Some they build a tool-call row with the new frame as icon;
    /// if None they build the generic `<frame> Pondering…` spinner row.
    /// Cleared by `ToolCallCommit`, which freezes the row to a static
    /// `▸` icon (no longer live) so the next push_body_row appends
    /// cleanly below it and the spinner can resume on the next tick.
    /// A body push that arrives while the strip is STILL live (e.g. a
    /// `task` tool streaming `↻`/`✓` progress rows) no longer buries the
    /// strip: `push_body_row` calls `lift_inflight_strip` to pop it first
    /// (keeping `inflight_tool` Some), and the next tick re-emits it at
    /// the new tail — otherwise each such push orphaned a frozen snapshot.
    /// (call_id, name, detail).
    inflight_tool: Option<(String, String, String)>,
    /// Number of body lines occupied by the multi-line wrapped in-flight
    /// tool call (rendered via `render_inflight_tool`). Used to replace
    /// those lines on each spinner tick and to clean up on commit.
    inflight_tool_rows: usize,
    /// Optional ephemeral hint (e.g. the bash "Press Ctrl+o …" line) rendered
    /// inside the inflight strip by `render_inflight_tool`, so it's counted in
    /// `inflight_tool_rows` and cleared atomically with the spinner on commit.
    /// Must NOT be pushed as a standalone body row — that breaks the "inflight
    /// strip = body tail" invariant and orphans the spinner glyph next to the
    /// committed `●` (bash-only, since the hint is).
    inflight_hint: Option<String>,
    /// Live stdout/stderr captured for the current inflight tool (bash). Shown
    /// as a left-bordered terminal tail inside the strip (last N lines) and
    /// frozen into the transcript on commit so the call reads like a CLI.
    inflight_output: String,
    /// Last spinner glyph / elapsed-meta forwarded into `render_inflight_tool`,
    /// so a `ToolCallLiveTail` rewrite can keep the Running row in sync.
    inflight_icon: String,
    inflight_meta: String,
    /// Active multi-row "live group" — the tail of `body_lines` is one
    /// header + N child rows for a parallel tool batch. Subsequent
    /// `UiLine::ToolGroupChildUpdate` events resolve `call_id` →
    /// `body_lines` index via the `child_indices` map and CUP+rewrite
    /// in place, mirroring CC's `Read 4 files` block where each row
    /// lights up `✓` as its result lands. Any external `push_body_row`
    /// freezes the group (flag taken: subsequent updates fall back to
    /// no-op since the group rows are no longer at the bottom and may
    /// have scrolled out of the visible body strip).
    live_group: Option<LiveGroup>,
    /// Modal overlay state: a floating window drawn on top of body+footer.
    /// When Some, `paint_frame` paints the overlay cells after the normal
    /// body+footer, so the diff sees the combined frame.
    modal_overlay: Option<ModalOverlayState>,
    /// True while the `/diff` panel owns the frame. The panel is a borderless,
    /// fixed-height overlay drawn inline where the input box sits, covering it,
    /// so the terminal caret must be hidden — otherwise it blinks on top of the
    /// panel at the now-covered input row.
    diff_overlay_active: bool,
    /// Append-only log of the permanent body-producing `UiLine`s in
    /// render order — the semantic source needed to REFLOW the whole
    /// transcript when the terminal width changes. `body_lines` holds
    /// cells already wrapped to the width they were produced at, so a
    /// resize can only CLIP them (drops the overflow) — it cannot
    /// re-wrap. Replaying this log through `render()` at the new
    /// geometry rebuilds every row correctly wrapped (same mechanism
    /// as the `/resume` replay). Transient / footer / modal variants
    /// (InputPrompt, Spinner, ModalOverlay…) are NOT logged — they are
    /// re-derived from live state by `paint_frame`.
    /// Consecutive AssistantText / ReasoningText deltas are coalesced
    /// so per-token streaming doesn't bloat the log.
    body_log: Vec<UiLine>,
    /// True only while `reflow_body_to_current_width` is replaying
    /// `body_log` — suppresses re-logging so replay never grows the log.
    replaying: bool,
    /// Set once `body_log` evicts its oldest entry (session exceeded
    /// `MAX_SCROLLBACK_ROWS` logged events): the oldest transcript prefix
    /// can no longer be reconstructed by the reflow replay. DIAGNOSTIC ONLY
    /// — `on_resize` clears the host scrollback (`\x1b[3J`) unconditionally;
    /// this flag merely annotates the resize trace to record that the
    /// un-reflowable prefix was dropped. (It used to GATE the wipe, but
    /// skipping it let the reflow stack a duplicate transcript on every
    /// resize — the "一直重复输出" bug — so the wipe now always fires.)
    body_log_truncated: bool,
}

/// Pre-computed overlay cell grid + screen position for a modal window.
#[derive(Debug, Clone)]
struct ModalOverlayState {
    cells: Vec<Vec<Cell>>,
    x: u16,
    y: u16,
}

/// Tracking state for an active multi-row live group. Populated by
/// `UiLine::ToolGroupRender`, consulted by `UiLine::ToolGroupChildUpdate`,
/// cleared by any unrelated `push_body_row`.
#[derive(Debug, Clone)]
struct LiveGroup {
    batch_id: String,
    /// Index of the header row in `body_lines`. Reserved for a
    /// follow-up `ToolGroupHeaderUpdate` variant that appends the
    /// `· N/M ok · Xs wall` summary in-place on batch completion
    /// instead of pushing a separate row.
    #[allow(dead_code)]
    header_idx: usize,
    /// `call_id` → index into `body_lines` for each child row. Indices
    /// are absolute; they remain valid as long as no rows are drained
    /// from the front of `body_lines` while the group is live.
    child_indices: std::collections::HashMap<String, usize>,
}

/// Wraps the real stdout writer with an optional mirror file. When
/// `JEIKCODE_RENDER_DUMP=/path` is set at startup, every byte the
/// renderer writes to stdout is also appended to that file. Used to
/// diagnose xterm.js / shell-integration disagreements where the
/// renderer-model thinks one thing but the on-screen result is
/// different — having the exact byte stream lets us replay through
/// any terminal emulator out-of-band. No-op overhead when the env
/// var is unset (the `None` branch is a single conditional).
pub struct StdoutTap {
    inner: BufWriter<Stdout>,
    mirror: Option<File>,
}

impl Write for StdoutTap {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(ref mut f) = self.mirror {
            let _ = f.write_all(buf);
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(ref mut f) = self.mirror {
            let _ = f.flush();
        }
        self.inner.flush()
    }
}

impl RetainedRenderer<StdoutTap> {
    pub fn new(caps: TerminalCaps) -> Self {
        let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
        let mirror = std::env::var("JEIKCODE_RENDER_DUMP")
            .ok()
            .filter(|s| !s.is_empty())
            .and_then(|path| File::create(path).ok());
        let tap = StdoutTap {
            inner: BufWriter::new(std::io::stdout()),
            mirror,
        };
        // NO console-mode management. jeikcode defers ALL mouse handling — wheel,
        // drag-select, copy, right-click-paste — to the terminal's NATIVE behavior
        // on every Windows host, including legacy conhost. The earlier
        // `disable_conhost_quick_edit` (clearing `ENABLE_QUICK_EDIT_MODE` to stop
        // the conhost click-to-freeze) broke that entire native suite: on conhost it
        // killed select/copy/paste, and on Windows Terminal / ConPTY it ALSO killed
        // native selection (ConPTY turns on mouse forwarding when QuickEdit is
        // cleared). So we never touch the console mode. (conhost's click-pause is its
        // standard, recoverable behavior — Esc cancels, Enter copies; far better than
        // losing the whole mouse.) See the deleted `render::conhost` module's history.
        Self::with_writer(tap, caps, w, h)
    }
}

mod body;
mod footer;
mod input;
mod modals;
mod theme;

include!("retained/renderer_impl.rs");

impl<W: Write + Send> Drop for RetainedRenderer<W> {
    /// Belt-and-suspenders cleanup for the panic path. `shutdown()`
    /// already runs on graceful exit, but a panic anywhere above this
    /// layer (e.g. inside `paint_frame`, channel send failures, OOM in
    /// a downstream consumer) bypasses `shutdown()` and would otherwise
    /// leave the host shell with: SGR mouse reports landing as stdin
    /// garbage on every click, a hidden cursor (spinner DECTCEM off
    /// never restored), autowrap off, or a leftover DECSTBM scroll
    /// region. Without this Drop, retained leaves the terminal in a
    /// broken state on any panic after `with_writer` ran.
    ///
    /// Minimal cleanup only — no paint, no flush retries, no body
    /// promotion. All sequences are idempotent: `shutdown()` emits the
    /// same bytes earlier on the graceful path, and the terminal
    /// accepts the duplicates as no-ops.
    fn drop(&mut self) {
        // Mouse-mode disable + Kitty keyboard flag pop + cursor show
        // (DECTCEM) + autowrap on (DECAWM) + release any DECSTBM
        // scroll region. The latter three mirror `shutdown()`'s
        // force-restore so a panic mid-spinner doesn't leak
        // DECTCEM-off into the parent shell.
        // \x1b[<1u POPS one level of Kitty keyboard enhancement (this is
        // crossterm's PopKeyboardEnhancementFlags). NOTE: the introducer is
        // `<` (pop), not `>` (push) — `\x1b[>1u` would *arm* the protocol on
        // the way out, leaving the parent shell in CSI-u mode. On JediTerm
        // (DevEco/IDEA) that armed state turns every mouse move into input-box
        // gibberish, so a panic here must never push. Popping a level we never
        // pushed is a harmless no-op (empty kitty stack).
        let _ = self
            .out
            .write_all(b"\x1b[?1006l\x1b[?1002l\x1b[<1u\x1b[?25h\x1b[?7h\x1b[r");
        let _ = self.out.flush();
    }
}

/// Build a single-line row from `text`, flush-left at col 0, truncated
/// with `…` when the text overflows the screen width. Used by the
/// live-group rendering path (ToolGroupRender header / children /
/// summary, ToolGroupChildUpdate) where each child must be exactly
/// one terminal row so child indices map 1:1 with terminal positions
/// for in-place CUP rewrites.
///
/// Flush-left, no leading PAD_COL: header glyph (●) sits at col 0
/// aligned with the user-message ❯ chevron and the single tool-call
/// ● glyph (push_body_prefixed paths). Children carry a 2-space
/// prefix in their own text (event_loop builds `"  └ Bash(...)"`),
/// so they still indent under the header without extra padding here.
/// The previous PAD_COL leading pad pushed the header glyph to col 2
/// and the children to col 4, breaking visual alignment with the
/// rest of the body which lives at col 0 (user messages, single
/// tool calls).
/// Detect a leading `ToolName(...)` / `ToolName: ...` prefix in a tool
/// summary so the tool name can carry the accent-blue `Role::ToolName` style.
fn leading_tool_name_prefix(s: &str) -> Option<(&str, &str)> {
    let paren = s.find('(');
    let colon = s.find(": ");
    let idx = match (paren, colon) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let name = &s[..idx];
    let mut chars = name.chars();
    let first = chars.next()?;
    if name.len() > 32
        || !first.is_ascii_uppercase()
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some((name, &s[idx..]))
}

fn build_one_row(text: &str, style: &CellStyle, screen_w: u16, unicode: bool) -> Vec<Cell> {
    let avail = (screen_w as usize).saturating_sub(PAD_COL);
    // Downgrade decorative glyphs (`●` header, `└` child branches) on non-unicode terminals.
    let text = crate::glyph::downgrade_glyphs(text, unicode);
    let safe = scrub_controls(&text);
    // Width-aware truncation: CJK glyphs occupy 2 cols each, so a row of
    // 30 汉字 (60 cols) on a 40-col screen must trip truncate and append `…`,
    // not slip past the chars().count() check and leak past the screen edge.
    let truncated = crate::width::truncate_with_ellipsis(&safe, avail.max(1));
    let mut row = Vec::new();
    push_str_cells(&mut row, &truncated, style);
    row
}

/// Truncate `body_str` so its display width is at most `max_cols`,
/// preserving grapheme clusters (never splits a multi-codepoint emoji or
/// a CJK glyph). Appends `… (truncated)` when a cut happened.
///
/// Rendering safeguard against degenerate bodies (e.g. multi-KB bash
/// commands) producing hundreds of terminal lines.
fn truncate_body_str(body_str: &str, max_cols: usize) -> String {
    if crate::width::display_width(body_str) <= max_cols {
        return body_str.to_string();
    }
    let suffix = "… (truncated)";
    let suffix_w = crate::width::display_width(suffix);
    let budget = max_cols.saturating_sub(suffix_w);
    if budget == 0 {
        // Budget too small to fit even one cluster of body + the suffix.
        // Emit just the suffix, capped at max_cols.
        return crate::width::truncate_to_width(suffix, max_cols);
    }
    let head = crate::width::truncate_to_width(body_str, budget);
    format!("{}{}", head, suffix)
}

/// Pluck the time/queue metadata suffix (` · N queued` and/or ` · 12s`) out
/// of a spinner label built by `format_spinner_label`, to forward onto an
/// in-flight tool row. Labels have the shape
/// `{base}{ellipsis}[ · thinking with {effort} effort][ · {n} queued][ · {elapsed}]`
/// — the effort hint comes FIRST among the metadata (and must NOT ride onto a
/// tool row, which isn't "thinking"). Returns the slice **including** its
/// leading ` · ` separator so callers can concatenate it directly, or `""` if
/// there's no time/queue metadata yet.
/// Shell detection for both raw kernel names (`run_command`/`bash`) and the
/// display names the TUI passes into `UiLine::ToolCall` / `ToolCallInFlight`
/// (`RunCommand`/`Shell`), so shell commands always use the static command
/// block + separate spinner status row instead of wrapping meta onto the
/// command tail.
fn is_shell_display_name(name: &str) -> bool {
    jeikcode_capabilities::tools::is_shell_tool_name(name.trim())
        || matches!(
            name.trim().to_ascii_lowercase().as_str(),
            "runcommand" | "shell"
        )
}

fn spinner_meta_suffix(label: &str) -> &str {
    const EFFORT_MARK: &str = " · thinking with ";
    // The metadata that trails the base label comes in two shapes: a ` · …`
    // run (queue / fold) and the trailing phase-clock group, which
    // `format_spinner_label` wraps in ONE pair of parens opening with ` (`
    // (`… (3s · ↑ 1.93K tokens)`). The forwarded suffix must begin at
    // whichever boundary comes first so the parens stay balanced on a bash
    // row (`Running (3s · ↑ 1.93K tokens)`). Keying off the ` · ` alone split
    // the group on the separator INSIDE the parens, dropping the `(3s` and
    // leaving a dangling `)` (reported: `Running · ↑ 1.93K tokens)`).
    let meta_start = |from: usize| -> Option<usize> {
        let dot = label[from..].find(" · ").map(|i| from + i);
        let paren = label[from..].find(" (").map(|i| from + i);
        match (dot, paren) {
            (Some(d), Some(p)) => Some(d.min(p)),
            (d, None) => d,
            (None, p) => p,
        }
    };
    if let Some(start) = label.find(EFFORT_MARK) {
        // Effort is the first metadata segment (a tool "isn't thinking", so
        // splice it out). It runs until the next boundary — a ` · ` queue run
        // or the ` (` clock group. Scanning past the fixed marker lands inside
        // the ASCII effort value, so the next boundary is unambiguously the
        // following segment.
        let scan_from = start + EFFORT_MARK.len();
        return meta_start(scan_from).map(|i| &label[i..]).unwrap_or("");
    }
    // No effort hint: metadata begins at the first ` · ` or ` (` after the base.
    meta_start(0).map(|i| &label[i..]).unwrap_or("")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod todo_panel_rows_tests;
