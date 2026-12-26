use super::*;
use crate::render::{BadgeColour, ModeBadge};
use crate::terminal::{EnvView, TerminalCaps};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

#[test]
fn ctx_usage_with_known_window_shows_ratio() {
    // The user's actual ask: "10.4k tokens" alone is uninformative —
    // they want to see how close to the limit the context is. With a
    // window, render `used/window tok` so saturation is visible.
    assert_eq!(format_ctx_usage(10_400, 131_000), "10.4k/131k tok (8%)");
}

#[test]
fn ctx_usage_with_known_window_shows_zero_before_first_turn() {
    assert_eq!(format_ctx_usage(0, 1_000_000), "0/1m tok (0%)");
}

#[test]
fn goal_row_shows_condition_round_and_elapsed() {
    // Wide row (unicode caps): ◎ marker + full condition + round + elapsed.
    let row = format_goal_row("重构 auth 模块直到测试全过", 3, 133, 80, true);
    assert!(row.starts_with("◎ "), "geometric marker present: {row}");
    assert!(!row.contains('🎯'), "must NOT use an emoji marker: {row}");
    assert!(
        row.contains("重构 auth 模块直到测试全过"),
        "full condition kept: {row}"
    );
    assert!(row.contains("· round 3 ·"), "round shown: {row}");
    assert!(row.contains("2m13s"), "elapsed mm/ss: {row}");
}

#[test]
fn goal_row_ascii_fallback_avoids_geometric_and_emoji_glyphs() {
    // Windows legacy conhost / Consolas (unicode_symbols=false): no ◎ tofu,
    // no emoji — a plain ASCII `*` marker, same gate as the spinner.
    let row = format_goal_row("ship it", 4, 7, 80, false);
    assert!(row.starts_with("* "), "ascii marker: {row}");
    assert!(
        !row.contains('◎') && !row.contains('🎯'),
        "no non-ASCII glyph: {row}"
    );
    assert!(
        row.contains("· round 4 · 7s"),
        "round/elapsed intact: {row}"
    );
}

#[test]
fn goal_row_parts_split_marker_condition_meta_for_styling() {
    // Marker / condition / meta are returned separately so the renderer can
    // style them with hierarchy (accent / normal / muted). Round shown verbatim.
    let (marker, cond, meta) = goal_row_parts("fix tests", 1, 8, 80, true);
    assert_eq!(marker, "◎ ");
    assert_eq!(cond, "fix tests");
    assert_eq!(meta, " · round 1 · 8s");
    // ASCII fallback marker on non-unicode terminals.
    assert_eq!(goal_row_parts("x", 1, 8, 80, false).0, "* ");
}

#[test]
fn goal_row_elapsed_under_a_minute_omits_minutes() {
    let row = format_goal_row("x", 1, 42, 80, true);
    assert!(row.contains("· 42s"), "seconds-only under a minute: {row}");
    assert!(!row.contains("0m"), "no leading 0m: {row}");
}

#[test]
fn goal_row_truncates_long_condition_but_keeps_round_and_elapsed() {
    let cond = "a".repeat(200);
    let row = format_goal_row(&cond, 7, 5, 40, true);
    assert!(
        crate::width::display_width(&row) <= 40,
        "row fits width: {row}"
    );
    assert!(
        row.contains("· round 7 · 5s"),
        "round/elapsed survive: {row}"
    );
    assert!(
        row.contains('…'),
        "condition truncated with ellipsis: {row}"
    );
}

#[test]
fn goal_row_summarizes_multiline_condition_without_flattening_details() {
    let row = format_goal_row(
        "查询长沙未来30天的天气预报\n1、表格展示\n2、华氏温度展示",
        1,
        5,
        100,
        true,
    );
    assert!(
        row.contains("查询长沙未来30天的天气预报…"),
        "first line: {row}"
    );
    assert!(
        !row.contains("表格展示"),
        "details stay out of footer: {row}"
    );
    assert!(!row.contains('\n'), "footer preview is one line: {row}");
}

#[test]
fn goal_row_degrades_to_round_elapsed_when_too_narrow() {
    // No room for any condition → drop it, keep marker + round/elapsed.
    let row = format_goal_row("some long condition", 2, 9, 14, true);
    assert!(
        crate::width::display_width(&row) <= 14,
        "row fits narrow width: {row}"
    );
    assert!(
        row.contains("round 2"),
        "round survives even when condition dropped: {row}"
    );
}

#[test]
fn goal_row_pursuing_shows_condition_and_round_non_empty() {
    // Pursuing phase: same as existing behaviour — condition + round + elapsed.
    let row = format_goal_row_phase(
        "fix all tests",
        3,
        30,
        80,
        true,
        jeikcode_coding::GoalPhase::Pursuing,
    );
    assert!(!row.is_empty(), "pursuing row must be non-empty: {row}");
    assert!(row.contains("fix all tests"), "condition present: {row}");
    assert!(row.contains("round 3"), "round present: {row}");
}

#[test]
fn goal_row_paused_at_cap_shows_pause_text_non_empty() {
    // PausedAtCap phase: shows 暂停 and 继续对话即推进.
    let row = format_goal_row_phase(
        "fix all tests",
        5,
        60,
        80,
        true,
        jeikcode_coding::GoalPhase::PausedAtCap,
    );
    assert!(!row.is_empty(), "paused row must be non-empty: {row}");
    assert!(row.contains("暂停"), "pause text present: {row}");
    assert!(row.contains("继续对话即推进"), "resume hint present: {row}");
    assert!(
        row.contains("已达 5 轮"),
        "round substitution locked: {row}"
    );
}

#[test]
fn goal_row_user_paused_shows_resume_and_stop_actions() {
    let row = format_goal_row_phase(
        "fix all tests",
        2,
        12,
        100,
        true,
        jeikcode_coding::GoalPhase::Paused,
    );
    assert!(row.contains("已暂停"), "pause state present: {row}");
    assert!(row.contains("继续对话即恢复"), "resume hint present: {row}");
    assert!(row.contains("/goal stop"), "stop action present: {row}");
}

#[test]
fn fixed_goal_phase_rows_fit_narrow_terminals() {
    for phase in [
        jeikcode_coding::GoalPhase::Paused,
        jeikcode_coding::GoalPhase::PausedAtCap,
        jeikcode_coding::GoalPhase::Satisfied,
    ] {
        let row = format_goal_row_phase("unused", 25, 12, 18, true, phase);
        assert!(
            crate::width::display_width(&row) <= 18,
            "{phase:?} row overflowed: {row}"
        );
    }
}

#[test]
fn goal_row_satisfied_shows_achieved_text_non_empty() {
    // Satisfied phase: shows 已达成.
    let row = format_goal_row_phase(
        "fix all tests",
        7,
        120,
        80,
        true,
        jeikcode_coding::GoalPhase::Satisfied,
    );
    assert!(!row.is_empty(), "satisfied row must be non-empty: {row}");
    assert!(row.contains("已达成"), "achieved text present: {row}");
    assert!(
        row.contains("/goal clear 结束"),
        "actionable hint locked: {row}"
    );
}

#[test]
fn ctx_usage_keeps_round_window_clean() {
    // 128k window is the common default — render as `128k`, not `128.0k`.
    assert_eq!(format_ctx_usage(50_000, 128_000), "50.0k/128k tok (39%)");
}

#[test]
fn ctx_usage_without_window_shows_used_only() {
    // Pre-first-turn / unknown-provider fallback — window unknown.
    // Better to show the count alone than a misleading "/0".
    assert_eq!(format_ctx_usage(10_400, 0), "10.4k tok");
}

#[test]
fn ctx_usage_under_one_thousand_keeps_raw_count() {
    assert_eq!(format_ctx_usage(523, 131_000), "523/131k tok (0%)");
    assert_eq!(format_ctx_usage(523, 0), "523 tok");
}

#[test]
fn ctx_usage_non_round_window_rounds_to_nearest_k() {
    // GLM-5.1 endpoint ships a 131_072 window; we display 131k, not 131.072k.
    assert_eq!(format_ctx_usage(50_000, 131_072), "50.0k/131k tok (38%)");
}

#[test]
fn ctx_usage_million_window_renders_as_m_not_thousand_k() {
    // 1m-context models would previously show `1000k`, mixing k/m in
    // the user's head and burning width on a leading zero parade.
    // Round million → bare `1m`; non-round million → one-decimal `1.5m`.
    assert_eq!(format_ctx_usage(1_400, 1_000_000), "1.4k/1m tok (0%)");
    assert_eq!(format_ctx_usage(50_000, 2_000_000), "50.0k/2m tok (3%)");
    assert_eq!(format_ctx_usage(50_000, 1_500_000), "50.0k/1.5m tok (3%)");
}

#[test]
fn ctx_usage_used_above_one_million_uses_m_unit() {
    // Long-running sessions on a 1m window can park `used` above 1M;
    // keep one decimal so the counter still moves visibly turn-to-turn.
    // 1.2m of a 1m window is 120% — over the limit, so the percentage shows.
    assert_eq!(format_ctx_usage(1_200_000, 1_000_000), "1.2m/1m tok (120%)");
    assert_eq!(format_ctx_usage(2_500_000, 0), "2.5m tok");
}

#[test]
fn ctx_usage_surfaces_pct_at_and_over_window() {
    // The over-window case (e.g. a 339k prompt into a 200k window) must be
    // visible, not silent — the percentage is the "near/over limit" signal.
    assert_eq!(format_ctx_usage(339_380, 200_000), "339.4k/200k tok (170%)");
}

#[test]
fn ctx_usage_at_ninety_percent() {
    // Exact 90%: 180k of 200k rounds cleanly to 90% — just a representative value now, not a gate.
    assert_eq!(format_ctx_usage(180_000, 200_000), "180.0k/200k tok (90%)");
}

#[test]
fn ctx_usage_always_shows_percentage() {
    // Previously terse below 90% — now % is always shown so the user can
    // watch context fill toward the 0.7 auto-compaction threshold.
    // 179k/200k = 89.5% → rounds to 90%.
    assert_eq!(format_ctx_usage(179_000, 200_000), "179.0k/200k tok (90%)");
}

#[test]
fn format_ctx_usage_shows_percentage_below_ninety() {
    // Pre-change this stayed terse ("138k/200k tok") below 90%, hiding the
    // climb toward the 0.7 auto-compaction threshold. Now % is always shown.
    let s = format_ctx_usage(138_000, 200_000);
    assert!(s.contains("(69%)"), "expected percentage, got: {s}");
}

#[test]
fn format_ctx_usage_no_percentage_when_window_unknown() {
    let s = format_ctx_usage(5_000, 0);
    assert!(!s.contains('%'), "no window ⇒ no percentage, got: {s}");
}

fn caps_with_color() -> TerminalCaps {
    TerminalCaps::from_env(EnvView {
        is_stdout_tty: true,
        term: Some("xterm-256color".into()),
        colorterm: Some("truecolor".into()),
        lang: Some("en_US.UTF-8".into()),
        ..Default::default()
    })
}

/// Writer that tallies byte count — for assert-byte-budget tests.
struct CountingSink(Arc<AtomicU64>);
impl Write for CountingSink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.fetch_add(b.len() as u64, Ordering::Relaxed);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Writer that tracks every individual `write` call — for tests
/// that assert emit is split into N chunks (Mac Terminal byte-drop
/// workaround).
#[derive(Clone)]
struct ChunkCountingSink {
    chunks: Arc<Mutex<Vec<usize>>>,
}
impl Write for ChunkCountingSink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.chunks.lock().unwrap().push(b.len());
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn new_chunk_counting(
    w: u16,
    h: u16,
) -> (RetainedRenderer<ChunkCountingSink>, Arc<Mutex<Vec<usize>>>) {
    let chunks = Arc::new(Mutex::new(Vec::<usize>::new()));
    let sink = ChunkCountingSink {
        chunks: chunks.clone(),
    };
    let r = RetainedRenderer::with_writer(sink, caps_with_color(), w, h);
    (r, chunks)
}

/// Writer that captures the ANSI byte stream — lets us inspect
/// structure (e.g. "all three wide chars emitted consecutively").
#[derive(Clone)]
struct CapturingSink(Arc<Mutex<Vec<u8>>>);
impl Write for CapturingSink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn new_counting(w: u16, h: u16) -> (RetainedRenderer<CountingSink>, Arc<AtomicU64>) {
    let counter = Arc::new(AtomicU64::new(0));
    let sink = CountingSink(counter.clone());
    let r = RetainedRenderer::with_writer(sink, caps_with_color(), w, h);
    (r, counter)
}

fn new_capturing(w: u16, h: u16) -> (RetainedRenderer<CapturingSink>, Arc<Mutex<Vec<u8>>>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let r = RetainedRenderer::with_writer(sink, caps_with_color(), w, h);
    (r, buf)
}

/// DA1 (`CSI c`) is the only sequence that completes crossterm's Unix
/// `CSI ? …` wait without injecting a key. Echoed DECSET (`?2026h`,
/// `?25h`, `?25l`) otherwise wedges `event::poll` at 100% CPU.
#[cfg(unix)]
#[test]
fn unstick_input_parser_emits_da1_query() {
    let (mut r, buf) = new_capturing(40, 12);
    buf.lock().unwrap().clear();
    r.unstick_input_parser();
    let bytes = buf.lock().unwrap().clone();
    assert_eq!(
        bytes, b"\x1b[c",
        "must emit DA1 so a wedged CSI-? parser sees a `c` terminator: {:?}",
        bytes
    );
}

#[cfg(windows)]
#[test]
fn unstick_input_parser_is_silent_on_windows() {
    let (mut r, buf) = new_capturing(40, 12);
    let before = buf.lock().unwrap().clone();
    r.unstick_input_parser();
    let after = buf.lock().unwrap().clone();
    assert_eq!(
        after, before,
        "Windows must not emit DA1 (no Unix ANSI parser to unstick)"
    );
    assert!(
        !after.windows(b"\x1b[c".len()).any(|w| w == b"\x1b[c"),
        "DA1 query must not appear on Windows: {:?}",
        after
    );
}

/// Phase 7 harness: drain the capture sink's accumulated
/// ANSI bytes into the virtual terminal so `vterm.cell_at` /
/// `row_text` / `dump` reflect the post-paint on-screen state.
/// The sink is left empty afterwards so subsequent renders
/// accumulate their own bytes for another feed cycle.
fn drain_into_vterm(buf: &Arc<Mutex<Vec<u8>>>, vterm: &mut crate::test_term::VirtualTerminal) {
    let bytes: Vec<u8> = std::mem::take(&mut *buf.lock().unwrap());
    vterm.feed(&bytes);
}

fn sample(c: &Arc<AtomicU64>) -> u64 {
    c.load(Ordering::Relaxed)
}

fn status_basic() -> StatusLine {
    StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/project/jeikcode".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: None,
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    }
}

#[test]
fn status_row_hides_cwd_first_but_keeps_context_on_narrow_rows() {
    let (r, _counter) = new_counting(80, 24);
    let status = StatusLine {
        provider: "command code".into(),
        model: "deepseek/deepseek-v4.1-flash".into(),
        reasoning_effort: Some("max".into()),
        cwd: "E:\\code\\very-long-workspace-directory\\jeikcode".into(),
        ctx_used: 165_300,
        ctx_window: 1_000_000,
        ..status_basic()
    };
    let wide = r.build_status_row(&status, 120, false);
    let wide_visible: String = wide.iter().map(|c| c.ch).collect();
    assert!(
        wide_visible.contains("very-long-workspace-directory"),
        "wide status row should show cwd: {wide_visible:?}"
    );
    let narrow = r.build_status_row(&status, 80, false);
    let narrow_visible: String = narrow.iter().map(|c| c.ch).collect();
    assert!(
        narrow_visible.contains("165.3k/1m tok (17%)"),
        "narrow status row must keep context usage: {narrow_visible:?}"
    );
    assert!(
        !narrow_visible.contains("very-long-workspace-directory"),
        "narrow status row should hide cwd before context: {narrow_visible:?}"
    );
}

#[test]
fn status_row_shows_provider_before_model_id_then_cwd_and_context() {
    let (r, _counter) = new_counting(120, 24);
    let status = StatusLine {
        provider: "command code".into(),
        model: "deepseek/deepseek-v4.1-flash".into(),
        cwd: "E:\\code\\jeikcode".into(),
        reasoning_effort: Some("max".into()),
        ctx_used: 165_300,
        ctx_window: 1_000_000,
        ..status_basic()
    };
    let row = r.build_status_row(&status, 120, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    let provider_at = visible
        .find("command code")
        .unwrap_or_else(|| panic!("provider missing: {visible:?}"));
    let model_at = visible
        .find("deepseek/deepseek-v4.1-flash [max]")
        .unwrap_or_else(|| panic!("model id + effort missing: {visible:?}"));
    let cwd_at = visible
        .find("E:\\code\\jeikcode")
        .unwrap_or_else(|| panic!("cwd missing: {visible:?}"));
    let ctx_at = visible
        .find("165.3k/1m tok (17%)")
        .unwrap_or_else(|| panic!("context usage missing: {visible:?}"));
    assert!(
        provider_at < model_at && model_at < cwd_at && cwd_at < ctx_at,
        "expected Provider · 模型ID · 工作路径 · 上下文占用 order; got: {visible:?}"
    );
}

#[test]
fn status_row_shows_known_context_window_before_first_turn() {
    let (r, _counter) = new_counting(80, 24);
    let mut status = status_basic();
    status.ctx_window = 1_000_000;

    let row = r.build_status_row(&status, 80, false);
    let visible: String = row.iter().map(|cell| cell.ch).collect();
    assert!(visible.contains("0/1m tok (0%)"), "{visible:?}");
}

#[test]
fn command_output_is_transient_footer_rows_below_input() {
    let (mut r, _counter) = new_counting(80, 24);
    r.status = status_basic();
    let baseline_footer_rows = r.current_footer_rows();
    r.status.command_output = Some("Prompt tokens: 120\nTotal tokens: 150".into());

    let rows = r.build_command_output_rows();
    let text = |row: &Vec<Cell>| row.iter().map(|cell| cell.ch).collect::<String>();
    assert_eq!(rows.len(), 2);
    assert!(text(&rows[0]).contains("Prompt tokens: 120"));
    assert!(text(&rows[1]).contains("Total tokens: 150"));
    assert_eq!(r.current_footer_rows(), baseline_footer_rows + 2);
    assert!(
        r.body_lines.is_empty() && r.body_log.is_empty(),
        "footer command output must never enter transcript scrollback"
    );

    r.status.command_output = None;
    assert_eq!(r.current_footer_rows(), baseline_footer_rows);
}

#[test]
fn pending_messages_render_as_transient_footer_rows() {
    let (mut r, _counter) = new_counting(80, 24);
    r.status = status_basic();
    let baseline_footer_rows = r.current_footer_rows();
    r.status.pending_messages = vec![
        "first pending message".into(),
        "second\npending\tmessage".into(),
    ];

    let rows = r.build_pending_message_rows();
    let text = |row: &Vec<Cell>| row.iter().map(|cell| cell.ch).collect::<String>();
    assert_eq!(
        rows.len(),
        5,
        "leading spacer, title, two message previews, trailing spacer"
    );
    assert!(text(&rows[0]).is_empty());
    assert!(text(&rows[1]).contains("Messages to be submitted"));
    assert!(text(&rows[2]).contains("first pending message"));
    assert!(text(&rows[3]).contains("second pending message"));
    assert!(text(&rows[4]).is_empty());
    assert_eq!(r.current_footer_rows(), baseline_footer_rows + 5);
    assert!(
        r.body_lines.is_empty() && r.body_log.is_empty(),
        "pending messages must never enter transcript scrollback"
    );
}

#[test]
fn pending_messages_have_one_blank_row_above_and_below_on_screen() {
    let width = 80u16;
    let height = 16u16;
    let (mut r, buf) = new_capturing(width, height);
    let mut vterm = crate::test_term::VirtualTerminal::new(width, height);
    let mut status = status_basic();
    status.pending_messages = vec!["你明白了吗？".into()];

    r.render(UiLine::AssistantText("assistant tail\n".into()));
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Brewing".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let spinner_row = (0..height as usize)
        .find(|row| vterm.row_text(*row).contains("Brewing"))
        .unwrap_or_else(|| panic!("spinner missing:\n{}", vterm.dump()));
    let pending_title_row = (0..height as usize)
        .find(|row| vterm.row_text(*row).contains("Messages to be submitted"))
        .unwrap_or_else(|| panic!("pending title missing:\n{}", vterm.dump()));
    let pending_message_row = pending_title_row + 1;
    assert!(
        vterm.row_text(pending_message_row).contains('↳'),
        "pending message missing:\n{}",
        vterm.dump()
    );
    let input_rule_row = (pending_message_row + 1..height as usize)
        .find(|row| vterm.row_text(*row).contains('─'))
        .unwrap_or_else(|| panic!("input top rule missing:\n{}", vterm.dump()));

    // The footer (including the pending panel) is bottom-docked: the
    // transcript/spinner stays top-anchored and the composer sticks to the
    // bottom, so the breathing row sits above the pending title and between
    // the pending panel and the input top rule.
    assert!(
        pending_title_row > spinner_row,
        "pending panel must stay below the streaming body:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.row_text(pending_title_row - 1).trim().is_empty(),
        "pending panel must keep a blank spacer above it:\n{}",
        vterm.dump()
    );
    assert_eq!(
        input_rule_row,
        pending_message_row + 2,
        "pending panel must leave exactly one blank row above the input:\n{}",
        vterm.dump()
    );
}

#[test]
fn pending_messages_drop_cosmetic_spacing_to_fit_short_terminal() {
    let (mut r, _buf) = new_capturing(80, 8);
    r.status = status_basic();
    r.status.pending_messages = (0..8).map(|i| format!("pending-{i}")).collect();

    let rows = r.build_pending_message_rows();
    assert!(
        rows.iter().all(|row| !row.is_empty()),
        "short terminal must drop cosmetic pending spacers first"
    );
    assert!(
        r.current_footer_rows() < r.screen.height() as usize,
        "footer must preserve at least one body row: footer={} height={}",
        r.current_footer_rows(),
        r.screen.height()
    );
}

#[test]
fn pending_and_todo_panels_do_not_stack_blank_rows() {
    use jeikcode_capabilities::tools::todo::TodoStatus;

    let (mut r, _buf) = new_capturing(80, 24);
    r.status = status_basic();
    r.status.pending_messages = vec!["pending steer".into()];
    r.status.todo = Some(crate::render::TodoProgress {
        current: Some("active task".into()),
        completed: 0,
        in_progress: 1,
        total: 1,
        items: vec![(TodoStatus::InProgress, "active task".into())],
    });

    let pending = r.build_pending_message_rows();
    let todo = r.build_todo_rows(r.status.todo.as_ref().unwrap(), 76);
    let combined: Vec<&Vec<Cell>> = pending.iter().chain(todo.iter()).collect();

    assert!(
        !combined
            .windows(2)
            .any(|pair| pair[0].is_empty() && pair[1].is_empty()),
        "pending and todo panels must never create consecutive spacer rows"
    );
    assert!(
        pending.first().is_some_and(|row| row.is_empty()),
        "the combined top panel should retain one leading breathing row"
    );
    assert!(
        todo.first().is_some_and(|row| row.is_empty()),
        "todo's leading spacer should be the sole separator after pending content"
    );
}

#[test]
fn command_output_footer_preserves_trusted_usage_sgr() {
    let (mut r, _counter) = new_counting(80, 24);
    r.status = status_basic();
    r.status.command_output =
        Some("  \x1b[1mRate limit\x1b[22m\n  \x1b[32m████\x1b[39m  42.0%".into());

    let rows = r.build_command_output_rows();
    let bold = rows[0]
        .iter()
        .find(|cell| cell.ch == 'R')
        .expect("heading cell");
    let green = rows[1]
        .iter()
        .find(|cell| cell.ch == '█')
        .expect("progress cell");

    assert!(bold.style.bold, "usage heading should match modal emphasis");
    assert_eq!(
        green.style.fg,
        Some(crossterm::style::Color::DarkGreen),
        "usage progress should keep the modal's SGR 32"
    );
    assert!(
        rows.iter()
            .flatten()
            .all(|cell| cell.ch != '\x1b' && cell.ch != '['),
        "SGR must become cell style, never visible text"
    );
}

#[test]
fn command_output_physically_sits_below_input_and_is_erased() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let mut status = status_basic();
    status.command_output = Some("Prompt tokens: 120\nTotal tokens: 150".into());

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let input_row = (0..24)
        .find(|&row| {
            let text = vterm.row_text(row);
            text.starts_with("> ") || text.starts_with("\u{276f} ")
        })
        .expect("input row");
    let prompt_row = (0..24)
        .find(|&row| vterm.row_text(row).contains("Prompt tokens: 120"))
        .expect("footer report row");
    assert!(
        prompt_row > input_row,
        "report must be below input:\n{}",
        vterm.dump()
    );
    assert!(
        r.body_lines.is_empty() && r.body_log.is_empty(),
        "footer report must not enter scrollback"
    );

    status.command_output = None;
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        !vterm.any_row(|row| row.contains("Prompt tokens: 120")),
        "closing the report must erase its physical rows:\n{}",
        vterm.dump()
    );
}

#[test]
fn build_mascot_rows_shape_and_colors() {
    let (r, _c) = new_counting(80, 24);
    let rows = r.build_mascot_rows();
    assert_eq!(rows.len(), crate::render::mascot::MASCOT_ROWS.len());
    for row in &rows {
        assert_eq!(row.len(), crate::render::mascot::MASCOT_WIDTH);
    }
    // The foreground-only blue "J" logo uses the refined palette (ice/cobalt/
    // indigo/deep-slate) and never relies on cell backgrounds.
    let blue_palette = [
        crossterm::style::Color::AnsiValue(111),
        crossterm::style::Color::AnsiValue(68),
        crossterm::style::Color::AnsiValue(62),
        crossterm::style::Color::AnsiValue(61),
    ];
    let has_blue = rows.iter().flatten().any(|c| {
        matches!(c.ch, '█' | '▀' | '▄') && c.style.fg.is_some_and(|fg| blue_palette.contains(&fg))
    });
    assert!(has_blue, "mascot must contain refined-blue block cells");
    assert!(
        rows.iter().flatten().all(|c| c.style.bg.is_none()),
        "the J logo must stay foreground-only (no per-cell background)"
    );
}

/// Shell mode (`!`) paints the input box rules + the prompt chevron + the
/// leading `!` in jeikcode's brand purple (`Role::Shell`), NOT the normal
/// cyan border/accent — and leaves the normal (non-shell) rows untouched.
#[test]
fn shell_mode_paints_input_box_chevron_and_bang_purple() {
    use crate::highlight::theme as md_theme;
    let _theme = md_theme::test_lock();
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    md_theme::set_theme_mode(false); // dark → deterministic Role::Shell
    let shell_fg = role(r.caps, Role::Shell);
    let border_fg = role(r.caps, Role::InputBorder);
    assert_ne!(
        shell_fg, border_fg,
        "precondition: shell purple differs from input border"
    );

    // Rule rows: purple in shell mode, border otherwise.
    let shell_rule = r.build_rule_row(40, true);
    assert!(
        shell_rule.iter().all(|c| c.style.fg == shell_fg),
        "shell-mode rule must be brand purple"
    );
    let normal_rule = r.build_rule_row(40, false);
    assert!(
        normal_rule.iter().all(|c| c.style.fg == border_fg),
        "non-shell rule stays the WebUI brand input border"
    );

    // First middle row: chevron + the leading `!` go purple in shell mode.
    let mid = r.build_middle_row("!ls -la", true, true);
    assert_eq!(mid[0].style.fg, shell_fg, "chevron painted shell purple");
    let bang = mid.iter().find(|c| c.ch == '!').expect("leading ! present");
    assert_eq!(bang.style.fg, shell_fg, "leading ! painted shell purple");
    // The rest of the command keeps the default fg (not purple).
    let s_cell = mid
        .iter()
        .find(|c| c.ch == 's')
        .expect("command char present");
    assert_ne!(
        s_cell.style.fg, shell_fg,
        "only the ! is tinted, not the whole command"
    );

    // Leading whitespace before the `!` (buffer `  !ls`) still tints the `!`
    // — `input_shell_mode` trims, so the box is purple; the `!` must match.
    let ws = r.build_middle_row("  !ls", true, true);
    let ws_bang = ws.iter().find(|c| c.ch == '!').expect("leading ! present");
    assert_eq!(
        ws_bang.style.fg, shell_fg,
        "! after leading spaces still painted purple"
    );

    // Non-shell first row: chevron stays accent, no purple leak.
    let plain = r.build_middle_row("ls", true, false);
    assert_eq!(
        plain[0].style.fg,
        role(r.caps, Role::Accent),
        "normal chevron stays accent"
    );
    md_theme::set_theme_mode(false); // restore
}

/// Mode indicator (Plan badge) renders BEFORE the model · cwd · tokens
/// run. Default Build mode (`mode_indicator = None`) keeps the row
/// unchanged so existing layout / byte-budget tests stay valid.
#[test]
fn build_status_row_renders_mode_badge_before_left_run() {
    let (mut r, _counter) = new_counting(80, 24);
    // Force unicode + colors so the brand SGR is reachable; without
    // this the test target (CI sometimes) drops the SGR and we can't
    // distinguish badge cells from body cells.
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "PLAN".into(),
            colour: BadgeColour::Mode,
        }),
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    // Concatenate visible chars from the cells. `PAD_COL` of leading
    // spaces, then the badge, then " · " separator, then the body.
    let visible: String = row.iter().map(|c| c.ch).collect();
    let trimmed = visible.trim_start();
    assert!(
        trimmed.starts_with("PLAN · "),
        "badge + separator must precede the model run; got: {:?}",
        visible
    );
    assert!(
        visible.contains("glm-5"),
        "model name must still appear in the row; got: {:?}",
        visible
    );
}

/// While composing a `!` command the status row shows a `shell` mode badge
/// (sibling of `PLAN`/`auto`), in jeikcode brand-purple, and it TAKES
/// PRECEDENCE over the persistent plan/auto badge — a `!` line runs in the
/// shell, bypassing the agent, so the agent mode is momentarily irrelevant.
#[test]
fn shell_mode_shows_shell_badge_overriding_plan() {
    use crate::highlight::theme as md_theme;
    let _theme = md_theme::test_lock();
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    md_theme::set_theme_mode(false); // dark → deterministic Role::Shell
    let shell_fg = role(r.caps, Role::Shell);
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "PLAN".into(),
            colour: BadgeColour::Mode,
        }),
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, /* shell */ true);
    let visible: String = row.iter().map(|c| c.ch).collect();
    assert!(
        visible.trim_start().starts_with("shell "),
        "shell badge takes the slot while composing !; got: {:?}",
        visible
    );
    assert!(
        !visible.contains("PLAN"),
        "plan badge is suppressed while the shell badge is showing; got: {:?}",
        visible
    );
    // Badge cells are brand-purple, not the plan periwinkle / border cyan.
    let first_glyph = row
        .iter()
        .find(|c| c.ch != ' ')
        .expect("badge glyph present");
    assert_eq!(
        first_glyph.style.fg, shell_fg,
        "shell badge painted brand purple"
    );
    md_theme::set_theme_mode(false); // restore
}

/// Default Build mode produces no badge — row is identical to the
/// pre-mode-indicator layout. Guards against accidental "PLAN" leak
/// when no mode is active.
#[test]
fn build_status_row_default_mode_emits_no_badge() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let row = r.build_status_row(&status_basic(), 60, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    assert!(
        !visible.contains("PLAN"),
        "no mode indicator should produce no PLAN badge; got: {:?}",
        visible
    );
}

/// `mode_indicator` (Plan) and `bypass_indicator` (Auto) are mutually
/// exclusive — they share ONE left badge slot. If both are somehow set,
/// the mode indicator wins and the bypass badge does not also render.
#[test]
fn build_status_row_mode_indicator_wins_over_bypass() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "PLAN".into(),
            colour: BadgeColour::Mode,
        }),
        bypass_indicator: Some("\u{26a0} BYPASS".into()),
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    // PLAN badge on the left.
    assert!(
        visible.trim_start().starts_with("PLAN "),
        "PLAN badge must appear first on the left; got: {:?}",
        visible
    );
    // Single left slot: BYPASS does NOT also render.
    assert!(
        !visible.contains("BYPASS"),
        "bypass must not render when a mode indicator is present; got: {:?}",
        visible
    );
}

/// The left mode badge (Plan / accept edits) is coloured with the dedicated
/// `Role::Mode` purple (`AnsiValue(104)`), NOT the global `Role::Brand`
/// magenta. This keeps the recolour scoped to the mode indicator — tool
/// markers, the spinner, and the prompt glyph stay Brand.
#[test]
fn build_status_row_mode_indicator_uses_mode_purple() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "PLAN".into(),
            colour: BadgeColour::Mode,
        }),
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    let idx = row
        .iter()
        .position(|c| c.ch == 'P')
        .expect("PLAN badge must be present");
    let badge: String = row[idx..idx + 4].iter().map(|c| c.ch).collect();
    assert_eq!(badge, "PLAN", "expected the PLAN mode badge at the left");
    let mode_fg = role(r.caps, Role::Mode);
    assert!(
        row[idx..idx + 4].iter().all(|c| c.style.fg == mode_fg),
        "PLAN mode badge must use the mode purple role; got: {:?}",
        row[idx..idx + 4]
            .iter()
            .map(|c| c.style.fg)
            .collect::<Vec<_>>()
    );
}

/// `mode_indicator` with `BadgeColour::Plan` takes the left badge slot
/// with the dedicated plan colour (orange `Role::Plan`), distinct from
/// the AcceptEdits `Role::Mode` periwinkle. Verifies both the glyph
/// content and the colour choice.
#[test]
fn build_status_row_plan_indicator_uses_plan_colour() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let plan_fg = role(r.caps, Role::Plan);
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "\u{23f8} plan".into(),
            colour: BadgeColour::Plan,
        }),
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    assert!(
        visible.trim_start().starts_with("\u{23f8} plan"),
        "plan_indicator badge must appear first on the left; got: {:?}",
        visible
    );
    // The badge glyphs are painted with the Plan colour (AnsiValue(208)).
    let badge_cells: Vec<_> = row
        .iter()
        .skip_while(|c| c.ch == ' ')
        .take("\u{23f8} plan".chars().count())
        .collect();
    assert!(
        badge_cells.iter().all(|c| c.style.fg == plan_fg),
        "plan badge must use Role::Plan colour (AnsiValue(208)); got: {:?}",
        badge_cells.iter().map(|c| c.style.fg).collect::<Vec<_>>()
    );
}

/// `mode_indicator` with `BadgeColour::Secondary` (Build mode, faint
/// secondary style) takes the left badge slot when set. Guards the new
/// field is actually wired into the rendering pipeline and not silently
/// dropped.
#[test]
fn build_status_row_build_indicator_renders_badge() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: Some(ModeBadge {
            label: "\u{23f8} build".into(),
            colour: BadgeColour::Secondary,
        }),
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    assert!(
        visible.trim_start().starts_with("\u{23f8} build"),
        "build_indicator badge must appear first on the left; got: {:?}",
        visible
    );
}

/// Bypass indicator without a mode indicator (Build + BYPASS) — the
/// badge still appears on the right, and no PLAN badge leaks.
#[test]
fn build_status_row_bypass_without_mode_indicator() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: "glm-5".into(),
        cwd: "~/proj".into(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: None,
        bypass_indicator: Some("\u{26a0} BYPASS".into()),
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    let row = r.build_status_row(&status, 60, false);
    let visible: String = row.iter().map(|c| c.ch).collect();
    assert!(
        visible.contains("BYPASS"),
        "BYPASS badge must appear; got: {:?}",
        visible
    );
    assert!(
        !visible.contains("PLAN"),
        "no mode_indicator should produce no PLAN badge; got: {:?}",
        visible
    );
}

/// Session-name pill: the top rule must overlay ` {name} ` in
/// reverse-cyan cells on the right side. Mirrors CC's per-
/// conversation badge so the user sees which session they're
/// typing into without opening the picker.
#[test]
fn build_top_rule_with_badge_renders_session_name_in_reverse_cyan() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let row = r.build_top_rule_with_context(60, Some("jeikcode加解密"), None, None, false);
    // Skip continuation cells (width 0 placeholders that follow a
    // wide glyph) — they carry `ch = ' '` and would break a naive
    // substring check on a CJK name.
    let visible: String = row.iter().filter(|c| c.width > 0).map(|c| c.ch).collect();
    assert!(
        visible.contains("jeikcode加解密"),
        "session name must appear in the top rule cells. got: {:?}",
        visible
    );
    let any_reverse = row.iter().any(|c| c.style.reverse);
    assert!(
        any_reverse,
        "at least one cell of the pill must carry reverse-video style"
    );
}

#[test]
fn build_top_rule_shows_history_position_on_left() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let row = r.build_top_rule_with_context(
        80,
        None,
        Some(crate::render::HistoryPosition {
            current: 100,
            total: 100,
        }),
        None,
        false,
    );
    let visible: String = row
        .iter()
        .filter(|cell| cell.width > 0)
        .map(|cell| cell.ch)
        .collect();
    assert!(
        visible.contains("History 100/100"),
        "history position must appear on the top rule: {visible:?}"
    );
}

#[test]
fn history_position_and_session_badge_coexist() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let row = r.build_top_rule_with_context(
        80,
        Some("release/v5.0.5"),
        Some(crate::render::HistoryPosition {
            current: 999,
            total: 1000,
        }),
        None,
        false,
    );
    let visible: String = row
        .iter()
        .filter(|cell| cell.width > 0)
        .map(|cell| cell.ch)
        .collect();
    assert!(visible.contains("History 999/1000"), "{visible:?}");
    assert!(visible.contains("release/v5.0.5"), "{visible:?}");
}

#[test]
fn build_top_rule_search_indicator_replaces_history_position() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    // While Ctrl+R search is active, the badge shows the query +
    // match position instead of "History N/N" — even though the
    // buffer also carries a history_idx during search.
    let row = r.build_top_rule_with_context(
        80,
        None,
        Some(crate::render::HistoryPosition {
            current: 2,
            total: 100,
        }),
        Some(&crate::render::SearchState {
            query: "git".into(),
            current: 2,
            total: 5,
            matched: true,
        }),
        false,
    );
    let visible: String = row
        .iter()
        .filter(|cell| cell.width > 0)
        .map(|cell| cell.ch)
        .collect();
    assert!(
        visible.contains("Search 'git' 2/5"),
        "search indicator must appear on the top rule: {visible:?}"
    );
    assert!(
        !visible.contains("History"),
        "history position must be hidden while searching: {visible:?}"
    );
}

#[test]
fn build_top_rule_search_indicator_truncates_long_query() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let long_query =
        "a very long search query that definitely overflows the badge budget".to_string();
    let row = r.build_top_rule_with_context(
        40,
        None,
        None,
        Some(&crate::render::SearchState {
            query: long_query,
            current: 1,
            total: 1,
            matched: true,
        }),
        false,
    );
    let visible: String = row
        .iter()
        .filter(|cell| cell.width > 0)
        .map(|cell| cell.ch)
        .collect();
    assert!(
        visible.contains("Search"),
        "search badge must still render: {visible:?}"
    );
    assert!(
        visible.contains('…'),
        "long query must be truncated with ellipsis: {visible:?}"
    );
}

#[test]
fn session_item_height_first_two_rest_three() {
    // The first session (menu index HEADER_ROWS) is 2 rows; every later
    // session is 3 (leading blank spacer). All three height accountings —
    // the two paginator fit-loops and the footer `menu_rows` reservation —
    // share this helper, so they can never disagree with the render loop.
    let h0 = crate::modals::session_picker::HEADER_ROWS;
    assert_eq!(RetainedRenderer::<CountingSink>::session_item_height(h0), 2);
    assert_eq!(
        RetainedRenderer::<CountingSink>::session_item_height(h0 + 1),
        3
    );
    assert_eq!(
        RetainedRenderer::<CountingSink>::session_item_height(h0 + 5),
        3
    );
}

#[test]
fn directory_menu_row_places_current_label_after_path_in_hint_colour() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, _c) = new_counting(80, 24);
    r.caps.colors = true;
    let row = r.build_menu_row(
        "~/proj",
        "current",
        false,
        70,
        crate::render::MenuKind::DirectoryList,
    );
    let cells: Vec<(char, Option<Color>)> = row
        .iter()
        .filter(|c| c.width > 0)
        .map(|c| (c.ch, c.style.fg))
        .collect();
    let s: String = cells.iter().map(|(c, _)| *c).collect();
    // The "current" label sits right after the path (2-space gap), not right-aligned
    // to the far edge.
    assert!(
        s.contains("~/proj  current"),
        "label adjacent to path: {s:?}"
    );
    let idx = s.find("current").expect("current label present");
    let hint_fg = role(r.caps, Role::Hint);
    assert!(
        hint_fg.is_some(),
        "colors-on Hint role must resolve a concrete fg"
    );
    for (ch, fg) in &cells[idx..idx + "current".len()] {
        assert_eq!(
            *fg, hint_fg,
            "label char {ch:?} must use the high-contrast Hint colour"
        );
    }
    let pidx = s.find("~/proj").unwrap();
    assert_eq!(cells[pidx].1, None, "path keeps the terminal default fg");
}

#[test]
fn session_menu_row_aligns_marker_col2_title_col4() {
    let (r, _counter) = new_counting(80, 24);
    // Selected row: PAD_COL spaces, then `▸ `, then the title. So col 2 is
    // the marker and col 4 is the first title glyph — flush with the search
    // box's `│` border (col 2) and its text (col 4).
    let rows = r.build_session_menu_rows("Xtitle", "9 msgs", true, 70);
    let title = &rows[0];
    assert_eq!(title[0].ch, ' ');
    assert_eq!(title[1].ch, ' ');
    assert_eq!(title[2].ch, '▸', "marker sits under the search box border");
    assert_eq!(title[4].ch, 'X', "title starts at col 4 (search box text)");
    // Metadata row is indented 4 spaces → also col 4, aligned with the title.
    let meta = &rows[1];
    assert_eq!(meta[4].ch, '9', "metadata aligns with the title at col 4");
    // Unselected row: no marker, but the title still lands at col 4.
    let rows_u = r.build_session_menu_rows("Xtitle", "9 msgs", false, 70);
    assert_eq!(rows_u[0][2].ch, ' ', "no marker when unselected");
    assert_eq!(rows_u[0][4].ch, 'X', "unselected title also at col 4");
}

/// `None` session_name keeps the top rule pristine — no reverse
/// cells, no text overlay. Guards against the badge leaking onto
/// auto-named or default sessions.
#[test]
fn build_top_rule_with_badge_none_emits_plain_rule() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let row = r.build_top_rule_with_context(60, None, None, None, false);
    assert_eq!(row.len(), 60, "rule width must be preserved");
    assert!(
        row.iter().all(|c| c.ch == '─'),
        "without a session name every cell must be a bare ─"
    );
    assert!(
        row.iter().all(|c| !c.style.reverse),
        "no reverse-video cells allowed when session_name is None"
    );
}

/// Overlong names get truncated with `…` so the rule width is
/// preserved and at least a minimum stretch of ─ stays visible on
/// the left as a visual anchor for the input box border.
#[test]
fn build_top_rule_with_badge_truncates_long_name() {
    let (mut r, _counter) = new_counting(40, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let long = "这是一个非常非常非常非常长的会话名字应当被截断省略";
    let row = r.build_top_rule_with_context(40, Some(long), None, None, false);
    // Same continuation-cell filter rationale as the badge-render
    // test above: width-0 cells carry ' ' and would obscure the
    // substring assertions on CJK names.
    let visible: String = row.iter().filter(|c| c.width > 0).map(|c| c.ch).collect();
    assert!(
        visible.contains('…'),
        "overlong name must be ellipsised. got: {:?}",
        visible
    );
    assert!(
        !visible.contains(long),
        "full overlong name must NOT appear verbatim. got: {:?}",
        visible
    );
}

/// Keystroke steady-state: only the middle row's last cell
/// changes between frames. AnsiRenderer hit 26 B; retained
/// should be in the same ballpark. Budget: < 60 B.
#[test]
fn retained_keystroke_byte_cost_steady_state() {
    let (mut r, counter) = new_counting(80, 24);
    let status = status_basic();
    // Warm: render one frame so prev_cells matches terminal.
    r.render(UiLine::InputPrompt {
        buf: "h".into(),
        cursor_byte: 1,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let before = sample(&counter);
    for i in 1..=10 {
        let s = "h".repeat(i + 1);
        r.render(UiLine::InputPrompt {
            buf: s.clone(),
            cursor_byte: s.len(),
            menu: None,
            status: status.clone(),
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();
    let avg = (sample(&counter) - before) / 10;
    eprintln!("[RETAINED BYTE] keystroke avg = {} B", avg);
    assert!(
        avg < 250,
        "retained keystroke regressed: avg={} B (budget < 250)",
        avg
    );
}

/// Menu open/close: footer height changes 5↔9 → cell-diff must
/// emit only changed positions. AnsiRenderer hit 880 B at 80
/// col; retained should match. Budget: < 1000 B.
#[test]
fn retained_menu_toggle_byte_cost() {
    let (mut r, counter) = new_counting(80, 24);
    let status = status_basic();
    let items: Vec<(String, String)> = vec![
        ("model".into(), "Switch model".into()),
        ("provider".into(), "Add provider".into()),
        ("session".into(), "New session".into()),
        ("resume".into(), "Resume session".into()),
    ];
    r.render(UiLine::InputPrompt {
        buf: "".into(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    let before_open = sample(&counter);
    r.render(UiLine::InputPrompt {
        buf: "/".into(),
        cursor_byte: 1,
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let open_cost = sample(&counter) - before_open;

    let before_close = sample(&counter);
    r.render(UiLine::InputPrompt {
        buf: "".into(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let close_cost = sample(&counter) - before_close;

    // Nav: 3 Up/Down changes.
    r.render(UiLine::InputPrompt {
        buf: "/".into(),
        cursor_byte: 1,
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let before_nav = sample(&counter);
    for sel in 1..=3 {
        r.render(UiLine::InputPrompt {
            buf: "/".into(),
            cursor_byte: 1,
            menu: Some(MenuPayload {
                items: items.clone(),
                selected: sel,
                kind: crate::render::MenuKind::SlashCommand,
            }),
            status: status.clone(),
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();
    let nav_avg = (sample(&counter) - before_nav) / 3;

    eprintln!(
        "[RETAINED BYTE] menu open={} B, close={} B, nav avg={} B",
        open_cost, close_cost, nav_avg
    );
    // The footer is bottom-docked, so growing/shrinking the menu also shifts
    // the 4-row composer vertically by 4 rows (~100 extra bytes of cleared +
    // repainted cells in the diff). Still far below a full-frame repaint.
    assert!(open_cost < 2600, "retained open: {} B", open_cost);
    assert!(close_cost < 2600, "retained close: {} B", close_cost);
    assert!(nav_avg < 800, "retained nav: {} B", nav_avg);
}

#[test]
fn provider_endpoints_footer_height_tracks_visible_row_count() {
    let (mut r, _buf) = new_counting(80, 40);
    let status = status_basic();
    let render = |r: &mut RetainedRenderer<CountingSink>, endpoint_count: usize| {
        let mut items = vec![
            ("Accounts   Models   Endpoints".into(), String::new()),
            (String::new(), String::new()),
        ];
        items.extend((0..endpoint_count).map(|index| {
            (
                format!("https://relay-{index}.example.test/v1"),
                "acc · chat-completions".into(),
            )
        }));
        items.push(("+ Add endpoint".into(), String::new()));
        items.push(("— Enter set default · Ctrl+E edit —".into(), String::new()));
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: Some(MenuPayload {
                items,
                selected: 1,
                kind: crate::render::MenuKind::ProviderEndpoints,
            }),
            status: status.clone(),
            attachments: Vec::new(),
        });
        r.flush_deferred();
        r.current_footer_rows()
    };

    let empty_height = render(&mut r, 0);
    let one_height = render(&mut r, 1);
    let four_height = render(&mut r, 4);
    assert_eq!(one_height, empty_height + 1);
    assert_eq!(four_height, one_height + 3);
    assert_eq!(r.current_footer_rows(), r.last_painted_footer_rows);
}

#[test]
fn directory_picker_uses_resume_chrome_with_half_screen_pagination() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let mut items = vec![
        ("Change working directory (11/20)".into(), String::new()),
        (String::new(), String::new()),
        ("project-10".into(), String::new()),
        (String::new(), String::new()),
    ];
    items.extend((0..20).map(|n| (format!("~/projects/project-{n}"), String::new())));
    items.push((
        "— ↑↓ move · Tab complete · Enter open · Esc cancel —".into(),
        String::new(),
    ));
    r.render(UiLine::InputPrompt {
        buf: "project-10".into(),
        cursor_byte: "project-10".len(),
        menu: Some(MenuPayload {
            items,
            selected: 4 + 10,
            kind: crate::render::MenuKind::DirectoryList,
        }),
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    assert!(dump.contains("Change working directory (11/20)"));
    assert!(dump.contains("project-10"));
    assert!(dump.contains("~/projects/project-10"));
    assert!(dump.contains("Tab complete"));
    assert!(
        r.current_footer_rows() <= 12,
        "directory modal should stay near half of a 24-row terminal: {}\n{dump}",
        r.current_footer_rows()
    );
}

/// Streaming delta byte cost: scenario mirrors agent_events
/// emitting `AssistantText` + `StreamingBox` repeatedly. Each
/// iteration appends a short line to the body + re-paints the
/// footer spinner. Budget: < 300 B/iteration.
///
/// History: 200 → 250 when the retained renderer added an extra
/// full-frame cost for the trailing StreamingBox re-paint.
/// 250 → 300 when `invalidate_rows_from` switched from
/// `Cell::blank` to `Cell::sentinel` so every cell in the
/// invalidated region — including the trailing spaces inside the
/// footer's input box and status row — re-patches every frame.
/// That sentinel change kills the win10+pwsh7+zh_CN char-doubling
/// class of bugs (see `Cell::sentinel` doc); ~14 B/iter is the
/// shipping cost.
#[test]
fn retained_streaming_delta_byte_cost() {
    let (mut r, counter) = new_counting(80, 24);
    let status = status_basic();
    // Initial spinner footer.
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Thinking".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let before_burst = sample(&counter);
    for i in 0..20 {
        r.render(UiLine::AssistantText(format!("line {}\n", i)));
        r.render(UiLine::StreamingBox {
            buf: String::new(),
            cursor_byte: 0,
            frame: "⠹",
            label: "Thinking".into(),
            status: status.clone(),
            menu: None,
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();
    let avg_per_delta = (sample(&counter) - before_burst) / 20;
    eprintln!(
        "[RETAINED BYTE] streaming avg per (delta + box redraw) = {} B",
        avg_per_delta
    );
    assert!(
        avg_per_delta < 300,
        "retained streaming regressed: {} B/iter (budget < 300)",
        avg_per_delta
    );
}

/// Phase 5 coalesce contract: N render() calls followed by a
/// single flush_deferred() must produce exactly ONE emit (or
/// zero, if nothing visibly changed since the last frame).
/// Without coalesce, Phase 4 would emit N times. Regression
/// target: IME burst of 40 chars = 1 terminal repaint, not 40.
#[test]
fn retained_coalesce_many_renders_one_emit() {
    let (mut r, counter) = new_counting(80, 24);
    let status = status_basic();
    // Establish initial frame so subsequent diffs are small.
    r.render(UiLine::InputPrompt {
        buf: "".into(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    let before_burst = sample(&counter);
    // Simulate IME burst: 40 keystrokes in zero time.
    let mut buf = String::new();
    for ch in
        "你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁你是谁".chars()
    {
        buf.push(ch);
        r.render(UiLine::InputPrompt {
            buf: buf.clone(),
            cursor_byte: buf.len(),
            menu: None,
            status: status.clone(),
            attachments: Vec::new(),
        });
    }
    // Zero byte count so far — coalesce should hold every
    // render() as dirty-flag updates only.
    assert_eq!(
        sample(&counter) - before_burst,
        0,
        "render() must not emit bytes before flush_deferred fires"
    );

    // The tick fires → ONE paint+emit covering all 40 state
    // changes at once.
    r.flush_deferred();
    let burst_bytes = sample(&counter) - before_burst;
    eprintln!(
        "[RETAINED BYTE] coalesce: 40 renders + 1 tick = {} B total",
        burst_bytes
    );
    // Upper bound: cold start (first paint after session init) re-emits
    // every non-blank cell + UTF-8 CJK + rule + cursor moves. The 13×"你是谁"
    // burst is 39 CJK × 2 = 78 cols = EXACTLY text_budget (80 − 2), so the
    // final coalesced frame also soft-wraps the end-of-buffer caret onto a
    // fresh row (the Windows-caret fix in wrap_with_cursor) — which grows
    // the input box by a row and shifts the bottom rule + status down,
    // adding a one-time re-emit of those rows. Still ONE emit (the pre-flush
    // zero-byte assertion above proves coalescing held); budget 3500 B,
    // observed ~3072 B — far below the ~6 KB a broken per-frame re-emit
    // (40 frames) or double-emit would cost.
    assert!(
        burst_bytes > 0 && burst_bytes < 3500,
        "coalesce should produce exactly one modest emit: {} B",
        burst_bytes
    );

    // Second tick with no state change → truly zero emit.
    let before_idle = sample(&counter);
    r.flush_deferred();
    let idle_bytes = sample(&counter) - before_idle;
    assert_eq!(idle_bytes, 0, "idle tick should emit 0 bytes");
}

/// Regression: user reported that after resizing the terminal
/// smaller, scrolling up in the terminal revealed many blank rows
/// above the current page. Root cause: `on_resize` repainted the
/// body tail via `emit_body_line_inner`, which uses `\n` inside
/// the DECSTBM `[1, bottom]` region to place each row. Since the
/// just-cleared top-row of that region gets pushed to scrollback
/// on every `\n`, a full tail-repaint injected `tail.len() - 1`
/// blank rows into scrollback for every resize event.
///
/// `on_resize` is a no-op when geometry is unchanged. Some
/// terminals fire spurious `Resize` events on tab/focus/pane
/// shuffles where the cell grid doesn't actually change; the
/// per-row CUP+EL wipe inside `on_resize` is a visible flash even
/// when the outcome would be byte-identical. Pairs with the
/// burst-coalesce in `event_loop::handle_input` to collapse a
/// window-drag's same-size tail into a single paint.
#[test]
fn retained_resize_same_size_emits_nothing() {
    let (mut r, buf) = new_capturing(80, 24);
    let status = status_basic();
    r.render(UiLine::User("hi".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let bytes_before = buf.lock().unwrap().len();
    r.on_resize(80, 24);
    let bytes_after = buf.lock().unwrap().len();
    assert_eq!(
        bytes_before, bytes_after,
        "same-size on_resize must not emit any bytes (flicker source)"
    );
}

/// Fix: position each tail row with absolute CUP + EL instead of
/// LF-scrolling, so scrollback is never touched during resize.
#[test]
fn retained_resize_does_not_pollute_scrollback_with_blanks() {
    let (mut r, buf) = new_capturing(80, 24);
    let status = status_basic();

    // Seed some body content so there's a tail to re-emit.
    r.render(UiLine::User("first".into()));
    r.render(UiLine::User("second".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Baseline: feed everything so far into the vterm and record
    // how many rows have scrolled off the top.
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    let baseline_scrollback = vterm.scrollback_len();

    // Now trigger resize-smaller. All bytes emitted by the resize
    // path go to `buf`; feed them alone into the vterm to measure
    // the resize's contribution to scrollback in isolation.
    r.on_resize(60, 16);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut vterm_after = crate::test_term::VirtualTerminal::new(60, 16);
    drain_into_vterm(&buf, &mut vterm_after);

    // Scrollback from the RESIZE alone (vterm_after starts fresh).
    // Before the fix, on_resize emitted `tail.len() - 1` blank
    // rows into scrollback; after the fix it must emit zero.
    assert_eq!(
        vterm_after.scrollback_len(),
        0,
        "resize pushed {} rows into scrollback; expected 0 \
             (baseline before resize: {})",
        vterm_after.scrollback_len(),
        baseline_scrollback
    );
}

/// Footer-jitter fix invariant: a body overflow scrolls the whole
/// viewport (footer included) up one row, so it must flag a pending
/// scroll-flush — that's the signal the render worker uses to repaint the
/// footer the same tick instead of waiting ~5ms for the deferred tick.
/// `take_pending_scroll_flush` returns it once, then clears.
#[test]
fn body_overflow_flags_pending_scroll_flush_and_take_clears() {
    // Short viewport so a handful of body rows overflow the visible cap.
    let (mut r, _c) = new_counting(80, 10);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    assert!(
        !r.take_pending_scroll_flush(),
        "no body scroll has happened yet"
    );

    // Push well past the visible cap so the overflow LF fires.
    for i in 0..20 {
        r.render(UiLine::User(format!("line-{i}")));
    }
    assert!(
        r.take_pending_scroll_flush(),
        "overflow must flag a pending scroll-flush for the worker"
    );
    assert!(
        !r.take_pending_scroll_flush(),
        "take must clear the flag (one repaint per drained burst)"
    );
}

/// Coalescing guard: InputPrompt / IME bursts never push body rows, so
/// they must NEVER set the scroll-flush flag — otherwise the worker would
/// eager-paint per keystroke and defeat the deferred-tick coalescing that
/// `retained_coalesce_many_renders_one_emit` pins.
#[test]
fn input_prompt_burst_never_flags_scroll_flush() {
    let (mut r, _c) = new_counting(80, 24);
    let status = status_basic();
    r.flush_deferred();
    let mut buf = String::new();
    for ch in "你是谁你是谁你是谁你是谁你是谁你是谁你是谁".chars() {
        buf.push(ch);
        r.render(UiLine::InputPrompt {
            buf: buf.clone(),
            cursor_byte: buf.len(),
            menu: None,
            status: status.clone(),
            attachments: Vec::new(),
        });
    }
    assert!(
        !r.take_pending_scroll_flush(),
        "InputPrompt never scrolls the body, so it must not trigger the eager scroll-flush"
    );
}

/// Overflow fix: a long paste / typed text used to grow the input box (and
/// the footer) past the screen height. The footer must now stay within the
/// screen, with the input box capped to a scrolling window (full text still
/// lives in input_buf — display-only cap).
#[test]
fn long_input_does_not_overflow_footer() {
    let (mut r, _c) = new_counting(80, 24);
    let big = (0..60)
        .map(|i| format!("line-{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    r.input_buf = big.clone();
    r.input_cursor_byte = big.len();
    let footer = r.current_footer_rows();
    assert!(
        footer < 24,
        "footer ({footer}) must not exceed screen height for a 60-line input"
    );
    // top rule + <=MAX_INPUT_ROWS input rows + bot rule (no menu/status here).
    assert!(
        footer <= 1 + MAX_INPUT_ROWS + 1,
        "input box must be capped near MAX_INPUT_ROWS, got footer={footer}"
    );
    // A short input is unaffected.
    r.input_buf = "hi".into();
    r.input_cursor_byte = 2;
    assert!(
        r.current_footer_rows() < footer,
        "short input should be smaller"
    );
}

/// Regression: after a `/skills` menu containing CJK skill names/descs
/// closes, no glyph fragments may linger on screen. The user saw stray
/// `式` / `致` characters at column 0 below the input box after browsing
/// the installed-skills list and then clearing the buffer.
#[test]
fn closing_cjk_skill_menu_leaves_no_residual_glyphs() {
    // Small screen so body + the menu-grown footer compete for rows and
    // the body must scroll when the menu opens (and back when it closes).
    let (mut r, buf) = new_capturing(80, 12);
    let status = status_basic();

    // Some ASCII body content (welcome-banner stand-in).
    for i in 0..6 {
        r.render(UiLine::User(format!("line-{i}")));
    }

    // A skills menu with CJK content, larger than the visible window so
    // it paginates (mirrors "scroll down through installed skills").
    let items: Vec<(String, String)> = (0..12)
        .map(|i| (format!("技能{i}"), "代码格式化导致的问题".to_string()))
        .collect();
    r.render(UiLine::InputPrompt {
        buf: "/skills ".into(),
        cursor_byte: "/skills ".len(),
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 8, // scrolled down past the first page
            kind: crate::render::MenuKind::Skill,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Close the menu (user cleared the buffer).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    let mut vterm = crate::test_term::VirtualTerminal::new(80, 12);
    drain_into_vterm(&buf, &mut vterm);

    for row in 0..12 {
        let text = vterm.row_text(row);
        assert!(
            !text.contains('式')
                && !text.contains('致')
                && !text.contains('技')
                && !text.contains('能'),
            "residual menu glyph lingered on row {}: {:?}",
            row,
            text
        );
    }
}

/// Regression: user showed a 5-column CJK table with long cells
/// overflowing past the terminal's right edge — `flush_aligned_table`
/// was ignoring terminal width. This test verifies the full pipeline
/// (streamed assistant text → `render_line_with_width` → body_lines)
/// keeps every rendered body row within screen width.
// Regression for the `/sync` blank-assistant-reply bug: a streamed
// assistant reply with NO trailing newline (e.g. "在的！") only reaches
// scrollback once an AssistantLineBreak flushes the partial buffer.
// `flush_assistant_lines` commits only `\n`-terminated lines, so without
// the line break the reply stays parked in `assistant_line_buf` forever.
// In sync mode the PeerBusy(false) handler now emits that line break on
// the peer's turn completion (the forwarder never sends TurnComplete).
#[test]
fn assistant_partial_line_commits_only_after_line_break() {
    let (mut r, _c) = new_counting(80, 24);
    r.render(UiLine::User("123".into()));
    r.render(UiLine::AssistantText("在的！".into())); // no trailing '\n'

    // Wide CJK glyphs occupy 2 cells, so cell-by-cell extraction inserts a
    // padding space after each — strip spaces before substring-matching.
    let body = |r: &RetainedRenderer<CountingSink>| -> String {
        r.body_lines
            .iter()
            .map(|row| row.iter().map(|c| c.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
            .replace(' ', "")
    };
    // Buffered, not yet in scrollback (the exact state the bug got stuck in).
    assert!(
        !body(&r).contains("在的！"),
        "partial line must stay buffered until a line break; body:\n{}",
        body(&r)
    );
    // Turn completion (AssistantLineBreak) flushes it to scrollback.
    r.render(UiLine::AssistantLineBreak);
    assert!(
        body(&r).contains("在的！"),
        "assistant reply must be committed after AssistantLineBreak; body:\n{}",
        body(&r)
    );
}

#[test]
fn retained_wide_table_truncated_to_screen_width() {
    let term_w: u16 = 100;
    let (mut r, _buf) = new_capturing(term_w, 30);
    let status = status_basic();

    let table = "\
| 特性 | 免费版 | 专业版 | 企业版 | 旗舰版 |
|------|--------|--------|--------|--------|
| 价格 | 完全免费，适合个人开发者和学生群体使用 | 每月 $9.9，适合小型团队和独立开发者 | 每月 $49，适合中型企业和专业团队 | 每月 $199，适合大型企业和需要高级功能的用户 |
| 支持语言 | 支持 Python、JavaScript、TypeScript 三种主流编程语言 | 支持所有主流编程语言，包括但不限于 Python、JavaScript、TypeScript、Java、Kotlin、Swift、Rust、Go 等 20+ 种语言 | 支持所有编程语言，无任何限制 | 支持所有已知编程语言 |

尾部文本触发表格 flush。
";
    for line in table.lines() {
        r.render(UiLine::AssistantText(format!("{}\n", line)));
    }
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Body rows carry styling + 2-col PAD_COL indent. Strip ANSI and
    // check the display width of each cached body row.
    for (i, row) in r.body_lines.iter().enumerate() {
        let w: usize = row.iter().map(|c| c.width as usize).sum();
        assert!(
            w <= term_w as usize,
            "body row {} has display width {} > terminal {}; \
                 table rendered without width-aware truncation",
            i,
            w,
            term_w
        );
    }
}

/// Regression (datalog symptom: the screen filled with ~35 rows of
/// `<spinner-glyph> Bash(cd /Users/.../cargo metadata...|python3 -c …`
/// stacking up). Root cause: a wide tool name+detail row, repainted
/// every spinner tick, would auto-wrap on the bottom row of the
/// DECSTBM region and the upper portion would scroll up into body
/// history — accumulating residue.
///
/// Fix (post-merge): `render_inflight_tool` wraps the body via
/// `push_body_prefixed` so each pushed row fits the terminal width,
/// AND tracks `inflight_tool_rows` so the next call removes the
/// previously rendered rows before re-rendering — body_lines no
/// longer accumulates across ticks.
#[test]
fn retained_inflight_tool_row_wraps_and_replaces_in_place() {
    let term_w: u16 = 80;
    let (mut r, _buf) = new_capturing(term_w, 24);
    // A real bash command from the failure datalog — well over 80
    // columns — drives the regression.
    let detail = "cd /Users/yubangxu/project/atomgr && cargo metadata --format-version 1 \
                      2>/dev/null | python3 -c \"import sys,json; d=json.load(sys.stdin); \
                      print([p['name'] for p in d['packages']])\"";
    r.render_inflight_tool("⠋", "bash", detail, "");
    // Every wrapped row must fit the terminal — otherwise DECSTBM
    // auto-wrap on subsequent repaints turns into scroll residue.
    for (i, row) in r.body_lines.iter().enumerate() {
        let w: usize = row.iter().map(|c| c.width as usize).sum();
        assert!(
            w <= term_w as usize,
            "body_lines[{}] width {} exceeds terminal {}",
            i,
            w,
            term_w
        );
    }
    // Simulated spinner ticks: body_lines must not grow — each tick
    // removes the prior inflight rows before re-rendering.
    let after_first = r.body_lines.len();
    for _ in 0..10 {
        r.render_inflight_tool("⠙", "bash", detail, "");
    }
    assert_eq!(
        r.body_lines.len(),
        after_first,
        "body_lines grew across spinner ticks — render_inflight_tool \
             must remove previous inflight rows before re-rendering"
    );
}

#[test]
fn retained_inflight_subagent_fanout_uses_brand_activity_style() {
    let (mut r, _buf) = new_capturing(100, 24);
    r.render_inflight_tool(
        "⠋",
        "Task",
        "3 subtasks",
        " · thinking… (57s · ↑ 715 tokens)",
    );

    let row = r
        .body_lines
        .iter()
        .find(|row| {
            row.iter()
                .map(|cell| cell.ch)
                .collect::<String>()
                .contains("Task")
        })
        .expect("live Task row");
    let brand = r.style_for(Role::Brand).fg;
    assert!(
        brand.is_some(),
        "capturing terminal should enable brand color"
    );
    assert!(
        row.iter()
            .filter(|cell| !cell.ch.is_whitespace())
            .all(|cell| cell.style.fg == brand),
        "live Task activity, including detail and spinner metadata, must use brand color"
    );

    r.render_inflight_tool("⠙", "Read", "src/lib.rs", " (2s)");
    let ordinary = r
        .body_lines
        .iter()
        .find(|row| {
            row.iter()
                .map(|cell| cell.ch)
                .collect::<String>()
                .contains("Read")
        })
        .expect("ordinary live tool row");
    assert!(
        ordinary
            .iter()
            .any(|cell| !cell.ch.is_whitespace() && cell.style.fg != brand),
        "ordinary live tools must retain their existing tool palette"
    );
}

#[test]
fn retained_streaming_body_under_inflight_strip_does_not_trail() {
    // Regression: the `task` fan-out streams `↻`/`✓` progress lines as body rows WHILE its
    // `● Task(N subtasks)` inflight strip is the live tail. Before `push_body_row` learned to
    // lift the strip, each streamed line buried + orphaned a frozen `●Task…` snapshot — the
    // reported time-lapse trail (`Task(5 subtasks) · thinking… · 18.9s / 19.0s / …`). The
    // strip must be lifted on each body push and re-emitted ONCE at the new tail.
    let (mut r, _buf) = new_capturing(80, 24);
    let text = |row: &Vec<Cell>| row.iter().map(|c| c.ch).collect::<String>();

    r.render_inflight_tool("●", "Task", "5 subtasks", "");
    assert_eq!(r.inflight_tool_rows, 1, "strip established as one live row");

    for i in 0..6 {
        r.push_body_text(&format!("start explore{i}"), &CellStyle::default());
        assert_eq!(
            r.inflight_tool_rows, 0,
            "a body push must LIFT the live strip"
        );
        // Next spinner tick re-emits the strip at the new tail.
        r.render_inflight_tool("●", "Task", "5 subtasks", "");
    }

    let strip_rows = r
        .body_lines
        .iter()
        .filter(|row| text(row).contains("Task"))
        .count();
    assert_eq!(
        strip_rows, 1,
        "exactly ONE live Task strip — no trail; got {strip_rows}"
    );
    let streamed = r
        .body_lines
        .iter()
        .filter(|row| text(row).contains("start explore"))
        .count();
    assert_eq!(
        streamed, 6,
        "all six streamed lines present above the strip"
    );
}

/// The retained `InputPrompt` handler treats reaching the idle prompt as
/// "the turn is over": it `commit_inflight_tool()`s any running tool and
/// clears the live spinner. That is correct at idle, but destructive
/// mid-turn — committing a still-running tool and then re-establishing the
/// strip on the next `draw_spinner_now` is exactly what flashed a garbled
/// spinner/thinking row when Tab cycled the agent mode during streaming
/// ("tab 切换时思考过程被覆盖，过一会儿恢复"). This pins the hazard so the
/// `set_agent_mode` guard that skips the idle repaint while streaming can't
/// be dropped as "unnecessary".
#[test]
fn retained_input_prompt_commits_inflight_tool_hazard() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.render(UiLine::ToolCallInFlight {
        id: "t1".into(),
        name: "Bash".into(),
        detail: "cargo test".into(),
        hint: None,
    });
    assert!(r.inflight_tool.is_some(), "tool is in flight");
    assert!(r.inflight_tool_rows > 0, "inflight strip established");

    // Idle repaint mid-stream — what `set_agent_mode` → `redraw_idle_plain`
    // used to do unconditionally on a Tab mode-cycle.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    assert!(
        r.inflight_tool.is_none(),
        "InputPrompt committed the in-flight tool — set_agent_mode must skip \
             this idle repaint while streaming"
    );
}

/// TUI-local long-running commands (`/init`) stay in Idle with an editable
/// composer: idle `InputPrompt` repaints (every keystroke) must NOT commit
/// the `LOCAL_RUN_CALL_ID` inflight strip, and the composer caret stays
/// visible while the command runs.
#[test]
fn retained_local_run_inflight_survives_idle_input_prompt_with_caret() {
    let (mut r, buf) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: crate::render::LOCAL_RUN_CALL_ID.into(),
        name: "RunCommand".into(),
        detail: "jeikcode init --force".into(),
        hint: None,
    });
    r.render(UiLine::InputPrompt {
        buf: "hi".into(),
        cursor_byte: 2,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    assert!(
        r.inflight_tool.is_some(),
        "local-run inflight strip must survive idle input repaints"
    );
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.cursor_visible(),
        "composer caret stays visible while a TUI-local command runs"
    );
}

/// A TUI-local command (`/init`) finishes with `expanded: true`: the live tail
/// is discarded, the committed RunCommand header appears once, and every
/// captured output line is kept in the transcript instead of being collapsed
/// to the first 3 lines.
#[test]
fn retained_local_run_finished_renders_full_expanded_output() {
    let (mut r, _buf) = new_capturing(80, 30);
    let full = "Indexing code graph for E:\\code\\jeikcode ...\n  (--force: full re-parse)\nline 3\nline 4\nline 5\nline 6 complete";
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: crate::render::LOCAL_RUN_CALL_ID.into(),
        name: "RunCommand".into(),
        detail: "jeikcode init --force".into(),
        hint: None,
    });
    r.render(UiLine::ToolCallLiveTail {
        call_id: crate::render::LOCAL_RUN_CALL_ID.into(),
        chunk: "line 4\nline 5\nline 6 complete\n".into(),
    });
    r.discard_local_run_output();
    r.render(UiLine::ToolResult {
        success: true,
        summary: full.into(),
        diff_stats: None,
        expanded: true,
    });
    r.flush_deferred();

    let rows: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().filter(|c| c.width != 0).map(|c| c.ch).collect())
        .collect();
    let joined = rows.join("\n");
    assert_eq!(
        rows.iter().filter(|row| row.contains("RunCommand")).count(),
        1,
        "the inflight strip must commit into exactly one RunCommand header:\n{joined}"
    );
    for line in full.split('\n') {
        assert!(
            joined.contains(line),
            "missing output line {line:?}:\n{joined}"
        );
    }
    assert_eq!(
        joined.matches("line 6 complete").count(),
        1,
        "live tail must not duplicate the full result:\n{joined}"
    );
    assert!(
        !joined.contains("Click / Enter to expand"),
        "expanded local-run result must not show the collapse hint:\n{joined}"
    );
    assert!(
        !joined.contains('▼'),
        "expanded local-run result must not show the overflow marker:\n{joined}"
    );
}

#[test]
fn retained_tool_result_collapses_long_output_by_default() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.render(UiLine::ToolResult {
        success: true,
        summary: "one\ntwo\nthree\nfour\nfive\nsix".into(),
        diff_stats: None,
        expanded: false,
    });
    let joined: String = r
        .body_lines
        .iter()
        .map(|row| {
            row.iter()
                .filter(|c| c.width != 0)
                .map(|c| c.ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("one") && joined.contains("three"),
        "{joined}"
    );
    assert!(
        !joined.contains("four"),
        "4th line must stay hidden in the default collapsed preview:\n{joined}"
    );
    assert!(joined.contains('▼'), "overflow marker missing:\n{joined}");
}

#[test]
fn retained_inflight_fallback_rowcount_change_does_not_pop_real_content() {
    // Regression for the `lift_inflight_strip` re-entrancy: `render_inflight_tool`'s
    // FALLBACK branch truncates the old strip manually then re-pushes via `push_body_row`.
    // If `inflight_tool_rows` isn't zeroed before that loop, push_body_row's new
    // `lift_inflight_strip` sees the stale count and pops that many rows of REAL content.
    let (mut r, _buf) = new_capturing(80, 24);
    let text = |row: &Vec<Cell>| row.iter().map(|c| c.ch).collect::<String>();
    r.push_body_text("real line A", &CellStyle::default());
    r.push_body_text("real line B", &CellStyle::default());
    assert_eq!(
        r.body_lines
            .iter()
            .filter(|row| text(row).contains("real line"))
            .count(),
        2
    );

    // First render → fallback with prev_rows == 0. Bash renders one command
    // row, one spacer, and its `Running` spinner row = 3 rows.
    r.render_inflight_tool("\u{25cf}", "Bash", "short", "");
    assert_eq!(r.inflight_tool_rows, 3);

    // A detail that WRAPS to more rows ⇒ prev_rows(3) != n(>3) ⇒ fallback re-push.
    // Bash wraps at shell boundaries (format_shell_command breaks at each `&&`),
    // so use a multi-segment command rather than one long unbreakable token.
    let long = "cd /tmp && echo one && echo two && echo three && echo four";
    r.render_inflight_tool("\u{25cf}", "Bash", long, "");
    assert!(
        r.inflight_tool_rows > 3,
        "wrapped strip should grow past 3 rows: {}",
        r.inflight_tool_rows
    );

    // Both real lines must survive — the fallback re-push must not have popped them.
    assert_eq!(
        r.body_lines
            .iter()
            .filter(|row| text(row).contains("real line"))
            .count(),
        2,
        "fallback re-push popped real content via a stale inflight_tool_rows"
    );
}

/// Regression (datalog 2026-05-08_02-39-44 + screenshots 40.png/41.jpeg):
/// the model emitted ONE `cargo build 2>&1 | tail -5` call that ran
/// for 39.6s, but the user's terminal ended up with 30+ identical
/// `▸ Bash(...)` rows stacked in scrollback. Root cause was
/// `render_inflight_tool` calling `push_body_row` →
/// `emit_body_line_inner` whose default branch issues a `\n` to
/// scroll new content into the DECSTBM body region. Each spinner
/// tick (~80ms) emitted a fresh copy of the inflight row, scrolling
/// the previous tick's row up — those rows STAY in the terminal's
/// scrollback even after the renderer truncates them out of
/// `body_lines`. The pre-existing `retained_inflight_tool_row_*`
/// test only checked `body_lines.len()`; the actual leak was on
/// the terminal output stream.
///
/// Fix: when re-rendering on top of a prior inflight render with
/// matching row count, write each row in-place via cursor-position +
/// erase-line (no `\n`, no scroll), so the terminal's scrollback
/// stays clean across ticks. This test captures the output bytes
/// and asserts their length doesn't blow up — a stream of N ticks
/// must produce at most O(N) bytes of update sequences, not O(N)
/// full row scrolls of accumulated content.
#[test]
fn retained_inflight_tool_does_not_grow_terminal_output_across_ticks() {
    let term_w: u16 = 80;
    let (mut r, buf) = new_capturing(term_w, 24);
    let detail = "cd /Users/theo/Documents/workspace/jeikcode && cargo build 2>&1 | tail -5";

    // First render: pushes scroll-style (prev_rows=0 → fallback path).
    r.render_inflight_tool("⠋", "bash", detail, "");
    let body_rows_after_first = r.body_lines.len();
    let bytes_after_first = buf.lock().unwrap().len();
    assert!(bytes_after_first > 0, "first render must emit some bytes");

    // Drain so subsequent measurements are tick-only.
    buf.lock().unwrap().clear();

    // Simulate 50 spinner ticks (~4 seconds at 80ms cadence). Each
    // must take the in-place branch — no `\n`, no scroll, no
    // accumulation. We bound the total bytes by the per-tick budget
    // (~80 bytes for cursor-pos + erase + serialised row) times
    // tick count + headroom for SGR resets and wrapped continuation
    // rows. A scroll-leak would emit hundreds of bytes per tick
    // (full row content + SGR + position) and blow this bound by
    // an order of magnitude.
    for i in 0..50 {
        // Cycle through the standard braille spinner glyphs so the
        // icon arg actually changes each call. Same display width,
        // so prev_rows == new_rows and the in-place branch fires.
        let icon = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][i % 10];
        r.render_inflight_tool(icon, "bash", detail, "");
    }
    let bytes_per_tick = buf.lock().unwrap().len() / 50;
    // ~150 bytes/tick is a comfortable upper bound for the in-place
    // path (CUP + EL + serialised row + SGR resets, per wrapped row).
    // The pre-fix scroll path emitted ~600+ bytes/tick on this input
    // because each push_body_row scrolled and re-styled a fresh full
    // row at body_bottom, plus DECSTBM scroll + cursor reposition.
    assert!(
        bytes_per_tick < 300,
        "per-tick byte budget exceeded ({} bytes/tick, 50 ticks total \
             {} bytes) — render_inflight_tool is scrolling fresh rows in \
             instead of overwriting the existing ones",
        bytes_per_tick,
        buf.lock().unwrap().len()
    );

    // body_lines stays bounded too (existing invariant).
    assert_eq!(
        r.body_lines.len(),
        body_rows_after_first,
        "body_lines grew from {} to {} rows across 50 ticks — should stay \
             at the first render's row count for the in-place path",
        body_rows_after_first,
        r.body_lines.len(),
    );
}

/// Regression: user reports that during Ctrl+O verbose streaming with a
/// slash menu open mid-flight, the row that PREVIOUSLY held the inflight
/// tool icon leaks chars through the new menu/status content drawn on
/// top of it.
///
/// Root cause: `render_inflight_tool`'s in-place path uses `\x1b[2K`
/// (EL2) to clear ONLY the rows it's about to write, and
/// `invalidate_rows_from(first_0idx)` to blank `prev_cells` from the
/// new first row downward. When the footer subsequently grows (menu
/// opens → footer +4 rows → body shrinks by 4), the OLD inflight rows
/// are now BELOW the new body_bottom — but the prior in-place write
/// left their physical-terminal chars in place. `cell-diff` then
/// compares the NEW frame (footer rows with leading blanks like
/// `"  PLAN ..."`) against the BLANKED prev_cells and emits patches
/// only for cells that are non-blank in the new frame. Blank-vs-blank
/// columns get no patch — the terminal physical content (stale OLD
/// inflight chars) survives and shows through wherever the new content
/// has a space.
///
/// Fix: at the end of `render_inflight_tool`'s in-place path, clear
/// the physical terminal below the new inflight rows (`ED 0` at row
/// bottom+1) so the next paint's blank cells overlay a known-blank
/// physical row instead of stale chars.
#[test]
fn retained_inflight_ghost_clears_when_footer_grows_around_it() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Baseline: empty input, no menu, no body.
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋".into(),
        label: "Pondering".into(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Fill body to JUST FILL the cap. Footer_rows=4 (top+mid+bot+status),
    // cap=20. After 20 body lines, body_lines.len()==20, visible_len==20.
    for i in 0..20 {
        r.render(UiLine::CommandOutput(format!("filler-{:02}\n", i)));
    }
    r.flush_deferred();

    // Now seed an inflight tool. The detail string carries a unique
    // ASCII marker so we can spot leakage after the menu opens. The
    // marker is positioned in `Bash(LEAKMARKER...)` so when the menu
    // row "  /status..." overlays it, the columns past col 8 (the
    // end of "/status") receive no patches (blank-in-new == blank-
    // in-blanked-prev) and the marker chars survive on the physical
    // terminal — visible in `row_text` via the vterm.
    r.render(UiLine::ToolCallInFlight {
        id: "call-leak".into(),
        name: "Grep".into(),
        detail: "LEAKMARKER_PLACEHOLDER_AAAA".into(),
        hint: None,
    });
    // Drive an in-place tick so the icon updates via the in-place
    // path (prev_rows>0). This is what the user's session looks
    // like every 80ms while the tool runs.
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running Bash".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Sanity: the marker should be at the body's last visible row
    // (1-indexed row 20 = vterm row index 19). If this assertion
    // fails, the test setup is wrong (geometry assumption broken)
    // — not the bug under test.
    let inflight_row_idx = 19;
    let pre_open = vterm.row_text(inflight_row_idx);
    assert!(
        pre_open.contains("LEAKMARKER"),
        "test setup broken: expected inflight row at vterm row {} \
             to carry the marker before menu opens; got: {:?}\n{}",
        inflight_row_idx + 1,
        pre_open,
        vterm.dump()
    );

    // OPEN THE SLASH MENU — footer_rows grows 4 → 8. body_height
    // shrinks 20 → 16. body_bottom moves up from row 20 to row 16.
    // The OLD inflight row 20 is now part of the FOOTER strip (the
    // first menu item). The new render_inflight_tool's in-place
    // write goes to row 16; row 20's stale physical chars are NOT
    // touched by render_inflight_tool, and the next paint's cell-
    // diff vs blanked prev_cells can't erase them at columns where
    // the new menu row has spaces.
    let items: Vec<(String, String)> = vec![
        ("status".into(), "Show status".into()),
        ("session".into(), "New session".into()),
        ("skills".into(), "Show skills".into()),
        ("settings".into(), "Show settings".into()),
    ];
    r.render(UiLine::StreamingBox {
        buf: "/s".into(),
        cursor_byte: 2,
        frame: "⠹".into(),
        label: "Running Bash".into(),
        menu: Some(MenuPayload {
            // Selected=1 → /session selected → first menu row
            // (/status) is NOT selected, so its col 0 is blank
            // (the bug-revealing case). A selected first row would
            // start with '▸' at col 0 and mask the leak there.
            items,
            selected: 1,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The row that used to carry the inflight marker must now hold
    // ONLY the new menu row content. Any survival of "MARKER" or
    // "LEAK" chars proves the in-place direct-write didn't clean up
    // its old physical-terminal position when the footer grew under
    // it.
    let post_open = vterm.row_text(inflight_row_idx);
    assert!(
        !post_open.contains("MARKER"),
        "inflight chars leaked through to row {} after menu opened: {:?}\n{}",
        inflight_row_idx + 1,
        post_open,
        vterm.dump()
    );
    assert!(
        !post_open.contains("LEAK"),
        "inflight 'LEAK' substring survived menu opening at row {}: {:?}\n{}",
        inflight_row_idx + 1,
        post_open,
        vterm.dump()
    );
    // Positive check: the new content (menu row '/status') should be
    // visible at that row — guards against an over-broad fix that
    // wipes legitimate footer content along with the leak.
    assert!(
        post_open.contains("/status"),
        "menu row '/status' content missing at row {}: {:?}\n{}",
        inflight_row_idx + 1,
        post_open,
        vterm.dump()
    );
}

/// v5.0.3 regression (rendering overlap / ghost tool-call block):
/// the mirror of `retained_inflight_ghost_clears_when_footer_grows_around_it`,
/// but the footer SHRINKS mid-run instead of growing. The new
/// `pending_messages` panel (steer messages queued during a turn) is a
/// variable-height footer element; when it collapses (a queued message is
/// consumed, or cosmetic spacing is dropped to fit), `current_footer_rows()`
/// drops, `body_bottom_row()` grows, and the in-place inflight strip moves
/// DOWN a row. `render_inflight_tool` only sentinels prev_cells from the NEW
/// (lower) strip top downward (`invalidate_rows_from(first_0idx)`), so the
/// strip's PREVIOUS, higher physical rows are never repainted and survive as
/// a ghost duplicate ABOVE the live strip — exactly the reported overlap.
#[test]
fn retained_inflight_ghost_clears_when_footer_shrinks_under_it() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Baseline paint (mirrors the footer-GROWS sibling test).
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋".into(),
        label: "Pondering".into(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Fill body past the cap so `body_bottom_row()` pins to the footer edge
    // and tracks footer-height changes.
    for i in 0..20 {
        r.render(UiLine::CommandOutput(format!("filler-{:02}\n", i)));
    }
    r.flush_deferred();

    // Seed + tick the inflight tool with a SMALL footer (no pending panel).
    r.render(UiLine::ToolCallInFlight {
        id: "call-leak".into(),
        name: "Grep".into(),
        detail: "LEAKMARKER_PLACEHOLDER_AAAA".into(),
        hint: None,
    });
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running Bash".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // GROW the footer: queue steer messages (the v5.0.3 pending-messages
    // panel). The in-place strip moves UP to make room.
    let with_pending = {
        let mut s = status.clone();
        s.pending_messages = vec![
            "queued steer one".into(),
            "queued steer two".into(),
            "queued steer three".into(),
        ];
        s
    };
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠹".into(),
        label: "Running Bash".into(),
        menu: None,
        status: with_pending,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let high_row = (0..24)
        .find(|&row| vterm.row_text(row).contains("LEAKMARKER"))
        .unwrap_or_else(|| panic!("test setup broken: marker not painted\n{}", vterm.dump()));

    // SHRINK the footer back: the steers are consumed at the tool boundary,
    // the pending panel collapses, and the in-place strip moves DOWN.
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠸".into(),
        label: "Running Bash".into(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let low_row = (0..24)
        .find(|&row| vterm.row_text(row).contains("LEAKMARKER"))
        .unwrap_or_else(|| panic!("marker vanished entirely after shrink\n{}", vterm.dump()));

    // The strip must have moved DOWN and left NO ghost at its old row.
    assert!(
        low_row > high_row,
        "expected strip to move down when footer shrank (high={high_row}, low={low_row})\n{}",
        vterm.dump()
    );
    assert!(
        !vterm.row_text(high_row).contains("LEAKMARKER"),
        "ghost inflight strip survived at old row {high_row} after footer shrank:\n{}",
        vterm.dump()
    );
}

/// Guards the fix that counts the in-flight tool strip in `transient_rows`
/// (`paint_body_into_cells`). A MULTI-row strip (Bash: command + blank +
/// `Running` row) overlaid on an OVERFLOWING body, with permanent rows
/// streaming under it (the `task`/bash-output case), must not corrupt native
/// scrollback: the compaction path pins physical row 0 to
/// `body_lines[scrolled_off]`, so each overflow-LF promotes exactly the right
/// row. Every filler row must survive across scrollback+viewport exactly once
/// (no duplication, no loss).
#[test]
fn retained_multirow_inflight_strip_overflow_preserves_scrollback() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋".into(),
        label: "Pondering".into(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    for i in 0..25 {
        r.render(UiLine::CommandOutput(format!("FILL{:02}\n", i)));
    }
    r.flush_deferred();
    // Multi-row Bash inflight strip (command + blank + Running row).
    r.render(UiLine::ToolCallInFlight {
        id: "c1".into(),
        name: "Bash".into(),
        detail: "echo hi".into(),
        hint: None,
    });
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running · 1s".into(),
    });
    r.flush_deferred();
    assert!(
        r.inflight_tool_rows >= 3,
        "expected multi-row strip, got {}",
        r.inflight_tool_rows
    );
    drain_into_vterm(&buf, &mut vterm);
    // Stream permanent rows while overflowing, re-ticking the strip each time.
    for i in 0..6 {
        r.render(UiLine::CommandOutput(format!("STREAM{:02}\n", i)));
        r.render(UiLine::Spinner {
            frame: "⠹".into(),
            label: format!("Running · {i}s"),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
    }
    // Every FILL row must appear exactly once across scrollback+viewport (no dup/loss).
    let all: Vec<String> = vterm
        .scrollback_texts()
        .into_iter()
        .chain((0..24).map(|row| vterm.row_text(row).trim_end().to_string()))
        .collect();
    for i in 0..25 {
        let tag = format!("FILL{:02}", i);
        let n = all.iter().filter(|l| l.contains(&tag)).count();
        assert_eq!(
            n,
            1,
            "{tag} appeared {n} times (dup/loss)\nSCROLLBACK:\n{}\nSCREEN:\n{}",
            vterm.scrollback_texts().join("\n"),
            vterm.dump()
        );
    }
}

/// User report (long `cargo install` looked stuck): the inflight
/// tool row is `<spinner> Bash(cmd)` with no elapsed indicator,
/// while the regular thinking spinner shows `Pondering… · 12s`.
/// After ~30s of waiting the user can't tell whether bash is
/// running or hung. Fix: forward the spinner-label metadata
/// (` · 12s · N queued`) into `render_inflight_tool` so the same
/// time anchor appears next to the tool row.
#[test]
fn retained_inflight_tool_renders_elapsed_meta_suffix() {
    let (mut r, _buf) = new_capturing(80, 24);
    // Seed an inflight tool so the Spinner branch routes through
    // render_inflight_tool (mirrors the real call path).
    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "cargo install cargo-udeps --locked".into(),
        hint: None,
    });
    r.render(UiLine::Spinner {
        frame: "⠋".into(),
        label: "Running Bash… · 12s".into(),
    });
    // Bash renders the command as a static block; the elapsed meta now
    // rides the `Running · <t>` spinner row appended below it.
    let rows: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().map(|c| c.ch).collect())
        .collect();
    assert!(
        rows.iter().any(|t| t.contains("Bash(cargo install")),
        "command block row missing command detail; got: {:?}",
        rows
    );
    let last = r.body_lines.last().expect("Running spinner row expected");
    let last_text: String = last.iter().map(|c| c.ch).collect();
    assert!(
        last_text.contains("Running") && last_text.contains("· 12s"),
        "Running spinner row missing elapsed meta suffix; got: {:?}",
        last_text
    );
}

#[test]
fn spinner_meta_suffix_extracts_after_first_separator() {
    assert_eq!(spinner_meta_suffix("Running Bash… · 12s"), " · 12s");
    // Effort now leads the metadata run and elapsed trails it; queue (when
    // present) sits between. The effort hint must NOT ride onto a tool row.
    assert_eq!(
        spinner_meta_suffix("Running Bash… · 2 queued · 12s"),
        " · 2 queued · 12s"
    );
    // No metadata yet (no phase clock tick) → empty suffix.
    assert_eq!(spinner_meta_suffix("Pondering…"), "");
    assert_eq!(spinner_meta_suffix(""), "");
    // Effort first, elapsed last → only the trailing elapsed forwards.
    assert_eq!(
        spinner_meta_suffix("Running Bash… · thinking with high effort · 12s"),
        " · 12s"
    );
    assert_eq!(
        spinner_meta_suffix("Running Bash… · thinking with max effort · 2 queued · 12s"),
        " · 2 queued · 12s"
    );
    // Effort with no time/queue after it → nothing forwards.
    assert_eq!(
        spinner_meta_suffix("Running Bash… · thinking with high effort"),
        ""
    );
}

#[test]
fn spinner_meta_suffix_keeps_parenthesized_elapsed_group_intact() {
    // `format_spinner_label` now wraps the phase clock + live token counter
    // in ONE parenthesized group: `Pondering… (3s · ↑ 1.93K tokens)`. The
    // forwarded suffix must include the opening `(` so a bash row reads
    // `Running (3s · ↑ 1.93K tokens)`. Keying off the ` · ` INSIDE the
    // parens dropped `(3s` and left a dangling `)` (reported bug:
    // `Running · ↑ 1.93K tokens)`).
    assert_eq!(
        spinner_meta_suffix("Pondering… (3s · ↑ 1.93K tokens)"),
        " (3s · ↑ 1.93K tokens)"
    );
    // tokens == 0 → elapsed-only parens, still balanced.
    assert_eq!(spinner_meta_suffix("Pondering… (3s)"), " (3s)");
    // Queue segment precedes the parenthesized group — forward both.
    assert_eq!(
        spinner_meta_suffix("Pondering… · 2 queued (3s · ↑ 1.93K tokens)"),
        " · 2 queued (3s · ↑ 1.93K tokens)"
    );
    // Effort leads (a tool "isn't thinking") → spliced out, parens kept whole.
    assert_eq!(
        spinner_meta_suffix("Cogitating… · thinking with high effort (3s · ↑ 1.93K tokens)"),
        " (3s · ↑ 1.93K tokens)"
    );
    // Effort + queue before the parens → keep queue and the whole group.
    assert_eq!(
        spinner_meta_suffix(
            "Cogitating… · thinking with max effort · 2 queued (3s · ↑ 1.93K tokens)"
        ),
        " · 2 queued (3s · ↑ 1.93K tokens)"
    );
}

/// Regression (screenshot 42.png): user reported a stray blinking
/// caret at the right edge of the active `▸ Bash(...)` row, sitting
/// alongside the legitimate input-box caret. Root cause: the
/// in-place path in `render_inflight_tool` writes raw cursor-position
/// bytes via `self.out.write_all` to overwrite each row, leaving the
/// terminal cursor at end-of-row. `paint_footer` repositions the
/// cell-model cursor to the input box but `set_cursor_visible(true)`
/// keeps the terminal blinking — so for every 5ms paint window
/// before the next CUP lands, the user saw two carets.
///
/// Fix: hide the cursor whenever an inflight tool is active.
/// `inflight_tool.is_none()` flips back at commit time, so the
/// cursor reappears at the input box on the next paint without a
/// leftover blink. (The live spinner was removed from this gate —
/// see `retained_spinner_keeps_input_cursor_visible`.)
#[test]
fn retained_inflight_tool_hides_terminal_cursor() {
    let term_w: u16 = 80;
    let (mut r, buf) = new_capturing(term_w, 24);
    let detail = "cd /Users/theo/Documents/workspace/jeikcode && cargo check 2>&1 | tail -80";

    // Seed input prompt + ToolCallInFlight so paint_footer has a
    // sensible cursor position to consult.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: "call_1".into(),
        name: "Bash".into(),
        detail: detail.into(),
        hint: None,
    });
    // A spinner tick to exercise the in-place branch.
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running Bash".into(),
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        !vterm.cursor_visible(),
        "terminal cursor must be hidden while a tool call is in flight \
             (otherwise it blinks at end-of-row alongside the input caret)"
    );

    // Commit the inflight tool — cursor must come back at the next
    // paint so the user sees their input-box caret again.
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call_1".into()),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.cursor_visible(),
        "terminal cursor must be visible again after the inflight tool \
             commits — `inflight_tool.is_none()` flips the gate back"
    );
}

/// Regression: live bash output CUPed to the inflight strip and
/// left the hardware cursor there (or at `\x1b[H` home after a
/// later invalidate). VS Code showed the caret on the 终端 tab
/// and keys appeared dead. In-place live-tail must re-park at the
/// input cell immediately and must NOT emit DECSET 2026 / home.
#[test]
fn retained_inflight_live_tail_parks_cursor_at_input_not_home() {
    let (mut r, buf) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: "call_1".into(),
        name: "Bash".into(),
        detail: "jeikclaw doctor --repair".into(),
        hint: None,
    });
    r.flush_deferred();
    // First live-tail chunk grows the strip (fallback push). Second
    // chunk of the SAME line count takes the in-place path under test.
    r.render(UiLine::ToolCallLiveTail {
        call_id: "call_1".into(),
        chunk: "Gateway service config".into(),
    });
    r.flush_deferred();
    let parked = r
        .screen
        .peek_cursor()
        .expect("input caret after first paint");
    buf.lock().unwrap().clear();

    r.render(UiLine::ToolCallLiveTail {
        call_id: "call_1".into(),
        chunk: " — still running".into(),
    });
    let bytes = buf.lock().unwrap().clone();
    let out = String::from_utf8_lossy(&bytes);
    let park = format!("\x1b[{};{}H", parked.0, parked.1);
    assert!(
        out.contains(&park),
        "live-tail inplace must CUP back to the input cell {park:?}: {out:?}"
    );
    assert!(
        !out.contains("\x1b[H"),
        "live-tail inplace must not home the caret: {out:?}"
    );
    assert!(
        !out.contains("\x1b[?2026h"),
        "live-tail inplace must not wrap DECSET 2026 (wedges stdin): {out:?}"
    );

    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    let (row, col) = vterm.cursor();
    assert_eq!(
        (row + 1, col + 1),
        parked,
        "physical caret must sit on the input cell after live-tail, not row 1"
    );
}

/// Regression: live-tail cap used a byte offset that landed inside
/// the 3-byte UTF-8 scalar `本` (bytes 2047..2050). `buf[2048..]`
/// panicked, panic-hook restored the terminal to home, and the TUI
/// died with the caret at the top of the tab.
fn inflight_tail_straddling_ben(cap: usize, suffix: &str) -> String {
    // 本 = U+672C, UTF-8 e6 9c ac. Prefix 2047 ASCII bytes so
    // `len - cap == 2048` lands on its middle byte — the panic
    // from the report (`start byte index 2048 is not a char boundary`).
    assert_eq!("本".len(), 3);
    let mut buf = "a".repeat(2047);
    buf.push_str("本");
    buf.push_str(suffix);
    let need = (cap + 2048).saturating_sub(buf.len());
    buf.push_str(&"b".repeat(need));
    assert_eq!(buf.len(), cap + 2048);
    assert!(
        !buf.is_char_boundary(buf.len() - cap),
        "fixture must straddle the cap so a naive slice would panic"
    );
    buf
}

#[test]
fn append_inflight_output_snaps_cut_to_char_boundary() {
    let cap = RetainedRenderer::<StdoutTap>::LIVE_TAIL_MAX_CHARS;
    let mut buf = inflight_tail_straddling_ben(cap, "");
    RetainedRenderer::<StdoutTap>::append_inflight_output(&mut buf, "");
    assert!(
        buf.len() <= cap,
        "trimmed buffer must stay at/under the cap, got {}",
        buf.len()
    );
    assert!(
        std::str::from_utf8(buf.as_bytes()).is_ok(),
        "trimmed buffer must remain valid UTF-8"
    );
    assert!(
        !buf.contains('本'),
        "the straddling scalar sits before the retained tail"
    );
}

#[test]
fn append_inflight_output_prefers_newline_after_multibyte_cut() {
    let cap = RetainedRenderer::<StdoutTap>::LIVE_TAIL_MAX_CHARS;
    let mut buf = inflight_tail_straddling_ben(cap, "keep-head\nkept-tail\n");
    RetainedRenderer::<StdoutTap>::append_inflight_output(&mut buf, "");
    assert!(
        buf.starts_with("kept-tail\n"),
        "drain should snap forward to the first newline after the cut: {buf:?}"
    );
    assert!(!buf.contains('本'));
}

#[test]
fn append_inflight_output_does_not_wipe_when_only_newline_is_at_end() {
    let cap = RetainedRenderer::<StdoutTap>::LIVE_TAIL_MAX_CHARS;
    let mut buf = "x".repeat(cap);
    RetainedRenderer::<StdoutTap>::append_inflight_output(&mut buf, "还在跑\n");
    assert!(
        !buf.is_empty(),
        "a trailing newline on an otherwise newline-less cap window must not drain everything"
    );
    assert!(
        buf.contains("还在跑"),
        "newest chunk must remain in the live tail: {buf:?}"
    );
}

/// Full render path: CJK live-tail that overflows the byte cap must
/// not panic, must keep the newest chunk, and must not emit bare home.
#[test]
fn retained_inflight_live_tail_cjk_overflow_does_not_panic() {
    let (mut r, buf) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: "call_1".into(),
        name: "Bash".into(),
        detail: "Get-ChildItem -Recurse".into(),
        hint: None,
    });
    r.flush_deferred();

    let cap = RetainedRenderer::<StdoutTap>::LIVE_TAIL_MAX_CHARS;
    let chunk = format!("{}本\n{}", "前".repeat(800), "后".repeat(cap / 3));
    r.render(UiLine::ToolCallLiveTail {
        call_id: "call_1".into(),
        chunk,
    });
    r.flush_deferred();

    buf.lock().unwrap().clear();
    r.render(UiLine::ToolCallLiveTail {
        call_id: "call_1".into(),
        chunk: "还在跑\n".into(),
    });
    let bytes = buf.lock().unwrap().clone();
    let out = String::from_utf8_lossy(&bytes);
    assert!(
        r.inflight_output.contains("还在跑"),
        "newest CJK chunk must survive the byte cap: {:?}",
        r.inflight_output.chars().rev().take(32).collect::<String>()
    );
    assert!(
        !out.contains("\x1b[H"),
        "must not home the caret after CJK live-tail: {out:?}"
    );
    let parked = r.screen.peek_cursor().expect("input caret stays parked");
    assert!(
        parked.0 > 1,
        "input caret must not sit on row 1 after CJK live-tail, got {parked:?}"
    );
}

/// Regression: user reported the input caret vanishing "after running
/// a while" (can still type; `/clear` fixes it). Root cause: a turn that
/// ERRORS while a tool is in flight never committed `inflight_tool`
/// (`UiLine::Error` didn't, unlike TurnComplete/TurnCancelled), so
/// `paint_footer`'s `suppress_cursor` kept the caret hidden on every
/// repaint. Fix: the Error arm now commits the inflight tool.
#[test]
fn retained_error_after_inflight_tool_restores_cursor() {
    let (mut r, buf) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: "call_1".into(),
        name: "Bash".into(),
        detail: "cargo test".into(),
        hint: None,
    });
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running Bash".into(),
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(!vterm.cursor_visible(), "hidden while tool in flight");

    // Turn errors mid-tool (no ToolCallCommit / TurnComplete arrives).
    r.render(UiLine::Error("gateway 5xx".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.cursor_visible(),
        "caret must return after an error commits the orphaned inflight tool"
    );
}

/// Safety net: any termination path that returns to the idle input prompt
/// without committing the inflight tool (silent non-Stopped stops, goal
/// timeouts) must not leave the caret suppressed — the idle `InputPrompt`
/// redraw commits any orphan.
#[test]
fn retained_idle_redraw_commits_orphan_inflight_tool() {
    let (mut r, buf) = new_capturing(80, 24);
    // A committed body line ABOVE the inflight strip — the orphan commit
    // must remove only the strip rows, never the real body above them.
    r.render(UiLine::AssistantText("SENTINEL_KEEP_ME".into()));
    r.render(UiLine::AssistantLineBreak);
    // Long detail so the inflight strip wraps to >1 row.
    r.render(UiLine::ToolCallInFlight {
            id: "call_1".into(),
            name: "Bash".into(),
            detail: "cd /Users/theo/Documents/workspace/jeikcode && cargo test -p jeikcode-tuix --lib -- --nocapture 2>&1 | tail -200".into(),
            hint: None,
        });
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Running Bash".into(),
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(!vterm.cursor_visible(), "hidden while tool in flight");

    // Return to idle WITHOUT a commit/complete/error (silent stop).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.cursor_visible(),
        "idle redraw must commit the orphan inflight tool and restore the caret"
    );
    // Assert on the body MODEL (not scrollback — the sentinel was already
    // emitted there on first render, so it survives there even when the
    // model is corrupted). The double-remove truncates the sentinel out of
    // `body_lines`; a correct commit removes only the strip rows.
    let body_has_sentinel = r.body_lines.iter().any(|row| {
        row.iter()
            .map(|c| c.ch)
            .collect::<String>()
            .contains("SENTINEL_KEEP_ME")
    });
    assert!(
        body_has_sentinel,
        "committing the orphan strip must not eat the real body row above it"
    );
}

/// Regression: user reported "no cursor" (没有光标) while typing
/// into the input box DURING a reply — the caret disappears as soon
/// as the streaming spinner starts animating. Root cause: the live
/// spinner used to live in the FOOTER and `paint_footer` hid the
/// terminal cursor while `live_spinner_active` was true. But the
/// spinner moved to the BODY (see `push_or_update_live_spinner`)
/// and the input box stayed editable during streaming (type-ahead
/// message queue), so hiding the caret left the user typing blind.
///
/// Fix: only `inflight_tool.is_some()` suppresses the cursor now —
/// the spinner is in the body and the input caret must stay visible
/// so the user sees where they're typing while queuing the next
/// message.
#[test]
fn retained_spinner_keeps_input_cursor_visible() {
    let term_w: u16 = 80;
    let (mut r, buf) = new_capturing(term_w, 24);

    // Seed input prompt so the footer has a cursor position.
    r.render(UiLine::InputPrompt {
        buf: "meiyouguangbiao".into(),
        cursor_byte: 16,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    // Spinner ticks (simulating streaming) — the caret must NOT
    // disappear.
    for frame in ["⠋", "⠙", "⠹", "⠸"] {
        r.render(UiLine::Spinner {
            frame: frame.into(),
            label: "thinking".into(),
        });
    }
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.cursor_visible(),
        "input cursor must stay visible during spinner activity — \
             the input box is editable during streaming (type-ahead), \
             hiding it leaves the user typing blind"
    );
}

/// Test that when input box is hidden (e.g. MenuKind::Plugin or
/// MenuKind::PluginInfo), the terminal cursor is suppressed (hidden),
/// EXCEPT when MenuKind::Marketplace has "Add Marketplace" as item 2 (which is
/// Screen::AddUrl).
#[test]
fn retained_plugin_modal_hides_stray_cursor() {
    let term_w: u16 = 80;
    let (mut r, buf) = new_capturing(term_w, 24);

    // 1. MenuKind::Plugin (e.g., browse/installed list) -> cursor must be hidden
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: Some(crate::render::MenuPayload {
            items: vec![("Browse".into(), "Desc".into())],
            selected: 0,
            kind: crate::render::MenuKind::Plugin,
        }),
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        !vterm.cursor_visible(),
        "cursor must be hidden in plugin modal when not entering text"
    );

    // 2. MenuKind::Marketplace WITH Add Marketplace -> cursor must be visible
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: Some(crate::render::MenuPayload {
            items: vec![
                ("Browse".into(), "Desc".into()),
                ("".into(), "".into()),
                ("Add Marketplace".into(), "".into()),
            ],
            selected: 0,
            kind: crate::render::MenuKind::Marketplace,
        }),
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut vterm2 = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm2);
    assert!(
        vterm2.cursor_visible(),
        "cursor must be visible on the Add Marketplace screen"
    );
}

/// Regression: user reported that after a terminal resize two
/// footers appeared stacked on screen — old footer at pre-resize
/// absolute rows kept its chars, new footer painted at new rows,
/// both visible. Root cause: `Screen::resize` rebuilds both
/// frames blank, so the next diff vs all-blank prev has nothing
/// to erase — but the terminal still holds pre-resize glyphs at
/// the old absolute positions.
///
/// Fix: `on_resize` emits per-row CUP+EL for every row of the new
/// viewport before repainting, so the terminal's own display
/// clears and the new frame owns every visible column. (Uses EL
/// instead of `\x1b[2J` because iTerm2 3.5+ has been observed to
/// ignore ED under certain states — see `reset()` rationale.)
#[test]
fn retained_resize_clears_old_footer_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Frame 1: paint initial footer at 80x24 with distinctive
    // string "originaltag". After drain, the sink is empty.
    r.render(UiLine::InputPrompt {
        buf: "originaltag".into(),
        cursor_byte: 11,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Footer is bottom-docked: with an empty body, the middle row holding
    // "originaltag" sits one row below `height - current_footer_rows()`.
    let footer_top = 24usize.saturating_sub(r.current_footer_rows());
    assert!(vterm.row_text(footer_top + 1).contains("originaltag"));

    // Resize + then push a frame with EMPTY input so the new
    // layout has no legitimate reason to contain "originaltag".
    // Any occurrence post-resize is ghost content from before.
    r.on_resize(60, 16);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // New vterm matching post-resize dimensions, feed only the
    // bytes emitted AFTER the resize (drain was called above
    // at line "assert row_text 21").
    let mut vterm = crate::test_term::VirtualTerminal::new(60, 16);
    drain_into_vterm(&buf, &mut vterm);

    for r_idx in 0..16 {
        let row = vterm.row_text(r_idx);
        assert!(
            !row.contains("originaltag"),
            "stale pre-resize content leaked to row {}: {:?}\n\
                 dump:\n{}",
            r_idx,
            row,
            vterm.dump()
        );
    }
}

/// Phase 7 exemplar: end-to-end render through VirtualTerminal.
/// Verifies the same bot_rule invariant as the sibling test
/// below — but asserts on the grid the terminal would actually
/// paint (derived from our ANSI byte stream), not on the cell
/// buffer we emitted from. This is the shape of test that
/// catches "cells right, screen wrong" bugs like the Mac
/// Terminal byte-drop issue.
#[test]
fn retained_bot_rule_full_width_after_wrap_via_vterm() {
    let (mut r, buf) = new_capturing(40, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(40, 24);
    let status = status_basic();

    // Frame 1: short input → 1-row middle.
    r.render(UiLine::InputPrompt {
        buf: "hi".into(),
        cursor_byte: 2,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Frame 2: long input → 2-row middle. Footer grows from 5
    // to 6, bot_rule moves from row H-2 to row H-2 (same), but
    // top_rule's emit path passes through rows that previously
    // held body content.
    let long: String = std::iter::repeat('中').take(40).collect();
    r.render(UiLine::InputPrompt {
        buf: long.clone(),
        cursor_byte: long.len(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Append-only layout: footer follows body (empty here) from
    // the top. We don't pin bot_rule to H-2 anymore — find the
    // LAST full-width '─' row dynamically (top_rule is the same
    // glyph but earlier; bot_rule is the one followed by status).
    // Input box is flush-left/right (no PAD_COL) — every col
    // 0..w should be '─' on whichever row holds the bot_rule.
    let bot_rule_row = (0..24usize)
        .rev()
        .find(|&r| (0..40usize).all(|c| vterm.cell_at(r, c).ch == '─'))
        .unwrap_or_else(|| panic!("no full-width rule row found; dump:\n{}", vterm.dump()));
    for col in 0..40usize {
        let cell = vterm.cell_at(bot_rule_row, col);
        assert_eq!(
            cell.ch,
            '─',
            "bot_rule col {} (expected '─') shows {:?}\n\
                 full grid dump:\n{}",
            col,
            cell,
            vterm.dump()
        );
    }
}

/// Wide CJK input via vterm: render "你是谁" from empty, then
/// walk the grid and confirm all three wide glyphs landed on
/// their expected absolute columns. This is the bug class
/// where the cell model and the byte stream disagree — here
/// we assert the terminal's view (post-parse grid) is right.
#[test]
fn retained_wide_char_lands_on_screen_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    // Start with empty input (frame baseline).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Type "你是谁" in one shot.
    r.render(UiLine::InputPrompt {
        buf: "你是谁".into(),
        cursor_byte: 9,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Footer is bottom-docked; with an empty body the 4-row footer starts at
    // `height - footer_rows` (top_rule, middle, bot_rule, status).
    // "你是谁" in the middle row (col 0-indexed, flush-left now):
    //   col 0 '❯', col 1 ' ',
    //   col 2 '你' (cols 2-3, right half blank), col 4 '是',
    //   col 6 '谁'.
    //   (caps_with_color has unicode_symbols=true so prompt_chevron() is "❯ ".)
    let middle_row = 24usize.saturating_sub(r.current_footer_rows()) + 1;
    assert_eq!(vterm.cell_at(middle_row, 0).ch, '\u{276f}');
    assert_eq!(vterm.cell_at(middle_row, 1).ch, ' ');
    assert_eq!(
        vterm.cell_at(middle_row, 2).ch,
        '你',
        "dump:\n{}",
        vterm.dump()
    );
    assert_eq!(vterm.cell_at(middle_row, 4).ch, '是');
    assert_eq!(vterm.cell_at(middle_row, 6).ch, '谁');
}

/// Menu open via vterm: the slash-command palette (4 rows)
/// must appear on its own rows with the selected item visibly
/// distinct (reverse video). This catches "menu item didn't
/// paint" / "selected highlight is on wrong row" bugs on the
/// actual screen, not just in our cell buffer.
#[test]
fn retained_menu_open_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    let items: Vec<(String, String)> = vec![
        ("model".into(), "Switch model".into()),
        ("provider".into(), "Add provider".into()),
        ("session".into(), "New session".into()),
        ("resume".into(), "Resume session".into()),
    ];

    // Baseline: no menu.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Open menu with selection on row 0 ('/model').
    r.render(UiLine::InputPrompt {
        buf: "/".into(),
        cursor_byte: 1,
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Footer is bottom-docked. Find the middle row dynamically, then the
    // first menu row sits right after the bottom rule (middle + 2).
    let middle_row = (0..24usize)
        .find(|&row| vterm.row_text(row).contains("❯ /"))
        .unwrap_or_else(|| panic!("input middle row missing:\n{}", vterm.dump()));
    let menu0_row = middle_row + 2;
    let row_text = vterm.row_text(menu0_row);
    assert!(
        row_text.contains("▸"),
        "selected marker missing on menu row 0: {:?}\ndump:\n{}",
        row_text,
        vterm.dump()
    );
    assert!(
        row_text.contains("/model"),
        "menu entry text missing: {:?}",
        row_text
    );
    // The marker cell itself should carry reverse-video.
    let arrow_col = row_text.find('▸').unwrap();
    let cell = vterm.cell_at(menu0_row, arrow_col);
    assert!(
        cell.reverse,
        "selected menu row should be reverse-video at col {} (cell={:?})",
        arrow_col, cell
    );

    // Non-selected row (menu row 1) must NOT be reverse-video.
    let row1_text = vterm.row_text(menu0_row + 1);
    assert!(
        row1_text.contains("/provider"),
        "menu row 1 missing: {:?}",
        row1_text
    );
    let provider_col = row1_text.find('/').unwrap();
    assert!(
        !vterm.cell_at(menu0_row + 1, provider_col).reverse,
        "non-selected menu row should not be reverse-video"
    );
}

/// Welcome via vterm: after receiving UiLine::Welcome, all expected
/// welcome pieces (brand / cwd / model / tips heading / /provider) must
/// appear on the screen above the footer.
#[test]
fn retained_welcome_lines_render_via_vterm() {
    let (mut r, buf) = new_capturing(80, 30);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 30);
    let status = status_basic();

    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/p/a".into(),
    });
    // Empty input prompt so the footer has something to paint.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Two-column layout: brand + blank + (mascot | tips) rows + cwd/model +
    // trailing blank. All pieces should be somewhere in the visible body.
    let found_brand = (0..30).any(|r| vterm.row_text(r).contains("JeikCode"));
    let found_cwd = (0..30).any(|r| vterm.row_text(r).contains("~/p/a"));
    let found_model = (0..30).any(|r| vterm.row_text(r).contains("glm-5"));
    // New layout shows tips (/provider always pinned) instead of idle hint text.
    let found_hint = (0..30).any(|r| vterm.row_text(r).contains("/provider"));
    assert!(
        found_brand && found_cwd && found_model && found_hint,
        "welcome rows missing (brand={} cwd={} model={} hint={})\ndump:\n{}",
        found_brand,
        found_cwd,
        found_model,
        found_hint,
        vterm.dump()
    );
}

/// Regression for user report: "Mac resize 后欢迎页的内容丢了".
/// Before this fix, on_resize cleared body_lines so the welcome
/// transcript disappeared. Now body is preserved — resizing
/// smaller may clip content on the right (draw_row truncates
/// at screen.width), but "JeikCode" / cwd / model lines still
/// read. User keeps their chat history across resize.
///
/// Same issue applies on Windows identically (same code path),
/// so the fix covers both platforms.
#[test]
fn retained_resize_preserves_welcome_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/p/a".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Sanity: welcome is visible pre-resize (above footer).
    let pre_has = (0..24).any(|r| vterm.row_text(r).contains("JeikCode"));
    assert!(
        pre_has,
        "welcome missing before resize\ndump:\n{}",
        vterm.dump()
    );

    // Resize narrower — welcome (now with the 6-row blue J mascot) must
    // still be on the new grid. Keep enough height for the stacked narrow
    // banner + pinned footer to fit in one viewport.
    r.on_resize(50, 24);
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(50, 24);
    drain_into_vterm(&buf, &mut vterm);

    let post_has = (0..24).any(|r| vterm.row_text(r).contains("JeikCode"));
    assert!(
        post_has,
        "welcome disappeared after resize (regression of pre-fix behaviour)\n\
             dump:\n{}",
        vterm.dump()
    );
}

/// Regression for issue #709 ("resize 历史布局乱了"): on a width
/// change the WHOLE transcript must re-wrap, not just the welcome
/// banner. The pre-fix path rebuilt the welcome and `clip`ped every
/// other history row to the new width — so on a shrink the right
/// portion of any over-wide row was silently dropped. Here a long
/// assistant line fits one row at width 80 (both `ALPHATOKEN` and
/// `OMEGATOKEN` visible) but must wrap to ≥2 rows at width 40. The
/// clip path would have truncated the row, losing `OMEGATOKEN`
/// entirely; the reflow path re-wraps so BOTH tokens survive, on
/// different rows.
#[test]
fn retained_resize_reflows_history_body_not_just_welcome() {
    let (mut r, buf) = new_capturing(80, 24);
    let status = status_basic();

    // ~60 visible cols: one row at 80, must wrap at 40.
    let line = "ALPHATOKEN aa bb cc dd ee ff gg hh ii jj kk ll mm nn OMEGATOKEN";
    r.render(UiLine::AssistantText(line.into()));
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Resize narrower. Feed ONLY the post-resize bytes into a fresh
    // 40-wide vterm so we assert on the reflowed result in isolation.
    let buf_before: Vec<u8> = buf.lock().unwrap().clone();
    let _ = buf_before;
    buf.lock().unwrap().clear();
    r.on_resize(40, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(40, 24);
    drain_into_vterm(&buf, &mut vterm);

    let alpha_row = (0..24).find(|r| vterm.row_text(*r).contains("ALPHATOKEN"));
    let omega_row = (0..24).find(|r| vterm.row_text(*r).contains("OMEGATOKEN"));
    assert!(
        alpha_row.is_some(),
        "ALPHATOKEN missing after narrow resize\ndump:\n{}",
        vterm.dump()
    );
    assert!(
        omega_row.is_some(),
        "OMEGATOKEN was dropped on narrow resize — history was clipped, \
             not reflowed (issue #709)\ndump:\n{}",
        vterm.dump()
    );
    assert_ne!(
        alpha_row,
        omega_row,
        "tokens landed on the same row at width 40 — line did not wrap, \
             so this test no longer exercises reflow\ndump:\n{}",
        vterm.dump()
    );
}

#[test]
fn retained_resize_reflows_welcome_brand_row_when_expanding() {
    let (mut r, buf) = new_capturing(40, 18);

    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/p/a".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut pre = crate::test_term::VirtualTerminal::new(40, 18);
    drain_into_vterm(&buf, &mut pre);

    r.on_resize(80, 18);
    r.flush_deferred();
    let mut post = crate::test_term::VirtualTerminal::new(80, 18);
    drain_into_vterm(&buf, &mut post);

    let brand_row = (0..18)
        .map(|row| post.row_text(row))
        .find(|row| row.contains("JeikCode"))
        .expect("brand row should remain visible after widening");
    let brand_idx = brand_row.find("JeikCode").unwrap();
    let ver_idx = brand_row
        .find(concat!("v", env!("CARGO_PKG_VERSION")))
        .unwrap();

    assert!(
        ver_idx > brand_idx + 20,
        "version should move right after widening, row={:?}",
        brand_row
    );
    assert!(
        !brand_row.contains("MIT"),
        "welcome header must keep only the version, row={:?}",
        brand_row
    );
}

#[test]
fn retained_resize_reflows_welcome_brand_row_when_shrinking() {
    // Height 30: the two-column layout produces more rows when stacked on
    // a narrow terminal (brand×1-2 + blank + mascot×6 + cwd + model +
    // tips×5 + blank ≈ 17 body rows). We need enough height so the brand
    // row stays in the visible viewport after the banner expands on shrink.
    let (mut r, buf) = new_capturing(80, 30);

    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/p/a".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let mut pre = crate::test_term::VirtualTerminal::new(80, 30);
    drain_into_vterm(&buf, &mut pre);

    r.on_resize(24, 30);
    r.flush_deferred();
    let mut post = crate::test_term::VirtualTerminal::new(24, 30);
    drain_into_vterm(&buf, &mut post);

    let brand_row = (0..30)
        .map(|row| post.row_text(row))
        .find(|row| row.contains("JeikCode"))
        .expect("brand row should remain visible after shrinking");
    let version_row = (0..30)
        .map(|row| post.row_text(row))
        .find(|row| row.contains(concat!("v", env!("CARGO_PKG_VERSION"))))
        .expect("version row should remain visible after shrinking");
    assert!(
        version_row.contains(concat!("v", env!("CARGO_PKG_VERSION"))),
        "version should remain visible after shrinking, brand_row={:?}, version_row={:?}",
        brand_row,
        version_row
    );
    assert!(
        !version_row.contains("MIT"),
        "welcome header must not show a license after shrinking, brand_row={:?}, version_row={:?}",
        brand_row,
        version_row
    );
}

/// Regression: after a resize-smaller drag, cached `body_lines` rows
/// built against the OLD terminal width were re-emitted verbatim. Rows
/// wider than the new width triggered the real terminal's auto-wrap;
/// the wrapped tail spilled into footer / scroll-region rows, producing
/// the visible "everything shifted and the footer has garbage in it"
/// glitch users reported after dragging the window narrower.
///
/// `VirtualTerminal::put_char` silently drops cells past the grid's
/// right edge (no auto-wrap modelled), so we can't observe the bug
/// at the grid level. Assert on the emitted byte stream instead:
/// between any two cursor-positioning CSIs, the printable payload
/// must fit within the new `screen.width()`.
#[test]
fn retained_resize_clips_wide_body_rows_to_new_width() {
    let (mut r, buf) = new_capturing(120, 24);

    // Seed body with a long tool call: a `● Name(payload)` row whose
    // display width far exceeds any sane "shrink-to" target.
    // Use "EditFile" (not "Bash") so the generic inline render path is
    // exercised — bash now wraps at shell boundaries (format_shell_command),
    // and a 100-char single-token command intentionally stays one line even
    // at narrow widths (never splits mid-token by design).
    r.render(UiLine::ToolCall {
        name: "EditFile".into(),
        detail: "X".repeat(100),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    // Discard pre-resize bytes — this test only asserts on what
    // `on_resize` emits at the narrower width.
    buf.lock().unwrap().clear();

    let new_w: u16 = 40;
    r.on_resize(new_w, 16);

    // Parse the emitted stream: CSI sequences delimit "runs" of
    // printable bytes. Every run must fit within the new width.
    // `\n` also delimits (emit_body_line_inner uses raw LF to scroll
    // the DECSTBM region).
    let bytes = buf.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&bytes);
    let mut runs: Vec<String> = vec![String::new()];
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI / ESC dispatch — eat until the final byte. The
            // final byte delimits the current run from the next.
            runs.push(String::new());
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&p) = chars.peek() {
                    chars.next();
                    if p.is_ascii_alphabetic() || p == '~' {
                        break;
                    }
                }
            } else if chars.peek() == Some(&']') {
                // OSC — eat until ST (BEL or ESC\)
                while let Some(&p) = chars.peek() {
                    chars.next();
                    if p == '\x07' {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\n' || c == '\r' {
            runs.push(String::new());
            continue;
        }
        runs.last_mut().unwrap().push(c);
    }

    for run in &runs {
        let w = crate::width::display_width(run);
        assert!(
            w <= new_w as usize,
            "body re-emit produced a {}-col run on a {}-col terminal: {:?}\n\
                 (clip_cells_to_width should have trimmed this before emit)",
            w,
            new_w,
            run,
        );
    }
}

#[test]
fn retained_welcome_reflows_path_model_and_hints_on_narrow_terminal() {
    let _locale = crate::i18n::test_lock();
    crate::i18n::set_locale(crate::i18n::Locale::En);
    // 22-col WIDTH is the test's actual subject (column reflow).
    // Use 30-row HEIGHT — large enough that the reflowed banner
    // (title × 2 + blank + mascot × 6 + path × 4 + model × 2 +
    //  heading + tips × 4 + blank ≈ 21 body rows, plus 4 footer rows)
    // fits entirely in the viewport with headroom.
    let (mut r, buf) = new_capturing(22, 30);
    let mut vterm = crate::test_term::VirtualTerminal::new(22, 30);

    r.render(UiLine::Welcome {
        model: "MiniMax-M2.7-long".into(),
        working_dir: "~/workspace/gitcode_project/jeikcode_family/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        (0..30).any(|row| vterm.row_text(row).contains("JeikCode")),
        "brand missing on narrow terminal\n{}",
        vterm.dump()
    );
    assert!(
        (0..30).any(|row| vterm.row_text(row).contains("workspace")),
        "path should wrap instead of disappearing on narrow terminal\n{}",
        vterm.dump()
    );
    assert!(
        (0..30).any(|row| vterm.row_text(row).contains("MiniMax")),
        "model should wrap instead of disappearing on narrow terminal\n{}",
        vterm.dump()
    );
    // New layout: tips replace old idle hint text. /provider is always
    // pinned; tips heading is always present.
    assert!(
        (0..30).any(|row| vterm.row_text(row).contains("/provider")),
        "pinned /provider tip should be visible on narrow terminal\n{}",
        vterm.dump()
    );
    assert!(
        (0..30).any(|row| {
            let t = vterm.row_text(row);
            t.contains("Tips") || t.contains("提示")
        }),
        "tips heading should be visible on narrow terminal\n{}",
        vterm.dump()
    );
}

/// User echo: `UiLine::User("hi")` produces a body row with
/// `> hi` accent prefix + a blank spacer. Grid-verified at
/// absolute rows right above the footer (body bottom-anchored).
#[test]
fn retained_user_echo_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::User("你好 world".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // User line + blank spacer = 2 body rows somewhere in the
    // body area (scrollback-push layout is stack-like, exact
    // row depends on how many rows have been pushed).
    // Prompt glyph depends on caps.unicode_symbols; caps_with_color
    // is UTF-8 + non-dumb so `prompt_chevron()` returns `❯ `.
    let found = vterm.any_row(|row| {
        row.contains('\u{276f}')
            && row.contains('你')
            && row.contains('好')
            && row.contains("world")
    });
    assert!(found, "user echo missing\ndump:\n{}", vterm.dump());
}

/// User-echo chevron must sit at col 0 — the same column as the
/// input-box chevron below — so history symbols align with the
/// live prompt.
#[test]
fn retained_user_echo_chevron_at_col_0() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::User("hello".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let row_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains('\u{276f}') && vterm.row_text(i).contains("hello"))
        .unwrap_or_else(|| panic!("user echo row missing\ndump:\n{}", vterm.dump()));
    assert_eq!(
        vterm.cell_at(row_idx, 0).ch,
        '\u{276f}',
        "user-echo chevron must land at col 0, got row: {:?}\ndump:\n{}",
        vterm.row_text(row_idx),
        vterm.dump()
    );
}

/// ToolCall bash: renders `● bash` header + `ls -la` command row
/// (new two-part shape instead of old inline `● bash(ls -la)`).
#[test]
fn retained_tool_call_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolCall {
        name: "bash".into(),
        detail: "ls -la".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Header row: `● bash(ls -la)` — command inline in parens, matching
    // other tools (`● Read(arg)`).
    assert!(
        vterm.any_row(|row| row.contains("●") && row.contains("bash(") && row.contains("ls -la")),
        "bash header row missing\ndump:\n{}",
        vterm.dump()
    );
}

/// ToolCall glyph `●` must sit at col 0, same baseline as user
/// echo and input chevron. With bash two-part rendering, the header
/// row (`● bash`) carries the glyph.
#[test]
fn retained_tool_call_arrow_at_col_0() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolCall {
        name: "bash".into(),
        detail: "ls -la".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The header row is `● bash` (no inline command) — glyph at col 0.
    let row_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("●") && vterm.row_text(i).contains("bash"))
        .unwrap_or_else(|| panic!("tool call header row missing\ndump:\n{}", vterm.dump()));
    assert_eq!(
        vterm.cell_at(row_idx, 0).ch,
        '●',
        "tool-call glyph must land at col 0, got row: {:?}\ndump:\n{}",
        vterm.row_text(row_idx),
        vterm.dump()
    );
}

#[test]
fn retained_committed_inflight_tool_uses_static_tool_call_styles() {
    let (mut static_r, _static_buf) = new_capturing(80, 24);
    static_r.render(UiLine::ToolCall {
        name: "EditFile".into(),
        detail: "test.txt ← \"10\"".into(),
    });
    let static_row = static_r.body_lines.last().expect("static tool row");

    let (mut inflight_r, _inflight_buf) = new_capturing(80, 24);
    inflight_r.render(UiLine::ToolCallInFlight {
        id: "call-edit-1".into(),
        name: "EditFile".into(),
        detail: "test.txt ← \"10\"".into(),
        hint: None,
    });
    inflight_r.render(UiLine::ToolCallCommit {
        call_id: Some("call-edit-1".into()),
    });
    let committed_row = inflight_r.body_lines.last().expect("committed tool row");

    let static_bullet = static_row
        .iter()
        .find(|c| c.ch == '●')
        .expect("static bullet");
    let committed_bullet = committed_row
        .iter()
        .find(|c| c.ch == '●')
        .expect("committed bullet");
    assert_eq!(
        committed_bullet.style, static_bullet.style,
        "committed inflight bullet must match static ToolCall bullet style"
    );
    assert!(
        static_bullet.style.bold,
        "tool-call bullet must be highlighted"
    );

    let static_detail = static_row
        .iter()
        .find(|c| c.ch == '(')
        .expect("static detail opener");
    let committed_detail = committed_row
        .iter()
        .find(|c| c.ch == '(')
        .expect("committed detail opener");
    assert_eq!(
        committed_detail.style, static_detail.style,
        "committed inflight detail must match static ToolCall detail style"
    );
    assert!(
        !static_detail.style.bold,
        "tool-call detail must use normal foreground, not highlighted text"
    );
}

/// Bash ToolCall renders `● Bash(<cmd>)` — command inline in parens on the
/// header line (matching other tools) — while still wrapping along shell
/// boundaries (not mid-token), with no truncation and no NBSP sentinel.
#[test]
fn bash_command_wraps_on_shell_boundaries_not_mid_token() {
    let (mut r, buf) = new_capturing(60, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(60, 24);
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "cd /tmp && sed -i '' \\ -e 's/mb-2.5/mb-[10px]/g' \\ -e 's/mb-3.5/mb-[14px]/g'"
            .into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Header row carries `● Bash(` plus the first command segment inline.
    assert!(
        vterm.any_row(|row| row.contains("● Bash(") && row.contains("cd /tmp")),
        "header is `● Bash(cd /tmp …` with inline paren command\ndump:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains("-e 's/mb-2.5/mb-[10px]/g'")),
        "the -e segment stays intact on one row\ndump:\n{}",
        vterm.dump()
    );
    // Wrapping still breaks at `&&` (the second segment lands on its own row).
    assert!(
        vterm.any_row(|row| row.trim_start().starts_with("&& sed")),
        "shell boundary wrap at `&&` preserved\ndump:\n{}",
        vterm.dump()
    );
    // Closing paren terminates the command block.
    assert!(
        vterm.any_row(|row| row.trim_end().ends_with(')')),
        "command block closed with `)`\ndump:\n{}",
        vterm.dump()
    );
    assert!(
        !vterm.any_row(|row| row.contains("truncated")),
        "no truncation\ndump:\n{}",
        vterm.dump()
    );
    // No NBSP sentinel should appear anywhere.
    assert!(
        !vterm.any_row(|row| row.contains('\u{00A0}')),
        "no NBSP sentinel expected in new layout\ndump:\n{}",
        vterm.dump()
    );
    // The command follows `● Bash(`, never flush at col 0.
    assert!(
        !vterm.any_row(|row| row.starts_with("cd /tmp")),
        "command must sit after the `● Bash(` prefix (not col 0)\ndump:\n{}",
        vterm.dump()
    );
}

/// Live bash committed via ToolCallInFlight → ToolCallCommit must produce
/// the same `● Bash(<cmd>)` inline-paren block as the static
/// `UiLine::ToolCall` arm, still wrapping at shell boundaries.
#[test]
fn live_bash_commits_to_inline_paren_command() {
    let (mut r, buf) = new_capturing(60, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(60, 24);
    // Live inflight strip (as ToolCallStarted would push):
    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "cd /tmp && sed -i '' \\ -e 's/aa/bb/g' \\ -e 's/cc/dd/g'".into(),
        hint: None,
    });
    r.flush_deferred();
    // Commit (as ToolCallCommit would):
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-1".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Committed form is `● Bash(cmd)` inline, matching the static arm:
    assert!(
        vterm.any_row(|row| row.contains("● Bash(") && row.contains("cd /tmp")),
        "committed header is `● Bash(cd /tmp …`\ndump:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains("-e 's/cc/dd/g'")),
        "wrapped segment survives\ndump:\n{}",
        vterm.dump()
    );
    assert!(
        !vterm.any_row(|row| row.contains("truncated")),
        "no (truncated)\ndump:\n{}",
        vterm.dump()
    );
    // No ghost/duplicate strip row lingering:
    let bash_headers = (0..vterm.height() as usize)
        .filter(|&i| vterm.row_text(i).contains("● Bash("))
        .count();
    assert_eq!(
        bash_headers,
        1,
        "exactly one ● Bash( header (no ghost)\ndump:\n{}",
        vterm.dump()
    );
}

/// ToolResult success: `⎿ summary` + blank spacer; failure
/// prepends `✗ `. We test success path here; the error styling
/// (Role::Error red) is a cell-style detail not asserted in
/// this grid check.
#[test]
fn retained_tool_result_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolResult {
        success: true,
        summary: "3 files changed".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let found = vterm.any_row(|row| row.contains("└") && row.contains("3 files changed"));
    assert!(found, "tool result missing\ndump:\n{}", vterm.dump());
}

/// Dark-theme color hierarchy: the `└` result line (leaf glyph +
/// summary metadata) renders FAINT so it reads as subordinate to
/// the bold tool-call header above it. On dark themes `Role::Muted`
/// resolves to SGR 37 (near-white) which is visually indistinct
/// from the header's default-fg; faint dims it to a gray, restoring
/// the same two-tier hierarchy light theme gets for free from
/// `MUTED_LIGHT` (DarkGrey). The header itself must stay bold and
/// NOT faint — it's the prominent tier.
#[test]
fn retained_tool_result_summary_is_faint_in_dark_theme() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false); // dark
    let (mut r, buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolCall {
        name: "Read".into(),
        detail: ".".into(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "3 files changed".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let expected_muted = crate::render::theme::Palette::MUTED_DARK;
    assert!(
        r.body_lines.iter().flatten().any(|cell| {
            cell.ch == '└' && cell.style.fg == Some(expected_muted) && !cell.style.faint
        }),
        "renderer model must use the slate muted role for the result marker"
    );
    drain_into_vterm(&buf, &mut vterm);

    // Result line: the `└` glyph and the summary text must be faint.
    let res_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("└") && vterm.row_text(i).contains("3 files"))
        .unwrap_or_else(|| panic!("result row missing\ndump:\n{}", vterm.dump()));
    let arrow_cell = vterm.cell_at(res_idx, 2);
    assert_eq!(arrow_cell.ch, '└');
    assert_eq!(
        arrow_cell.fg,
        Some(expected_muted),
        "`└` glyph must use the slate muted role, got {:?}",
        arrow_cell,
    );
    let summary_col = vterm
        .row_text(res_idx)
        .chars()
        .position(|ch| ch == '3')
        .unwrap();
    let summary_cell = vterm.cell_at(res_idx, summary_col);
    assert_eq!(
        summary_cell.fg,
        Some(expected_muted),
        "summary metadata must use the slate muted role, got {:?}",
        summary_cell,
    );

    // Header line: the `●` anchor is bold and NOT faint — it shares the tool
    // name's prominent tier (`tool_bullet_style` = `style_bold(Role::ToolName)`),
    // anchoring the tool-call row as a single bold glyph + name.
    let hdr_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("Read"))
        .unwrap_or_else(|| panic!("header row missing\ndump:\n{}", vterm.dump()));
    let bullet_col = vterm.row_text(hdr_idx).find('●').unwrap();
    let bullet_cell = vterm.cell_at(hdr_idx, bullet_col);
    assert!(
        bullet_cell.bold && !bullet_cell.faint,
        "`●` bullet must be bold (prominent tier) in dark theme, got {:?}",
        bullet_cell,
    );
    let name_col = vterm.row_text(hdr_idx).find("Read").unwrap();
    let name_cell = vterm.cell_at(hdr_idx, name_col);
    assert!(
        name_cell.bold,
        "tool name must be bold, got {:?}",
        name_cell
    );
    assert!(
        !name_cell.faint,
        "tool name must NOT be faint, got {:?}",
        name_cell,
    );
}

/// A `UiLine::Muted` line (rate-limit countdown, version notice, …) must be
/// legible on a dark terminal. Regression: the handler hardcoded DarkGrey
/// (`MUTED_LIGHT` / SGR 90 = "bright black"), which on a dark background
/// collapses into the bg and reads as unreadable — the "限流，Ns 后自动继续…"
/// countdown was invisible. It must use the theme-aware muted role, which
/// is `Color::Grey` (SGR 37) on dark and DarkGrey on light.
#[test]
fn muted_line_uses_legible_theme_aware_gray_not_hardcoded_darkgrey() {
    let _theme = crate::highlight::theme::test_lock();

    // Dark theme → Color::Grey (readable light-gray), never DarkGrey.
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = true;
    r.render(UiLine::Muted("限流，3s 后自动继续…".into()));
    r.flush_deferred();
    let dark_cells: Vec<_> = r
        .body_lines
        .iter()
        .flatten()
        .filter(|c| c.ch != ' ')
        .collect();
    assert!(
        !dark_cells.is_empty(),
        "muted line rendered no visible cells"
    );
    let expected_dark = crate::render::theme::Palette::MUTED_DARK;
    assert!(
        dark_cells.iter().all(|c| c.style.fg == Some(expected_dark)),
        "dark-theme muted must use the WebUI slate fallback, got {:?}",
        dark_cells.iter().map(|c| c.style.fg).collect::<Vec<_>>(),
    );
    assert!(
        dark_cells
            .iter()
            .all(|c| c.style.fg != Some(Color::DarkGrey)),
        "dark-theme muted must NOT be DarkGrey (SGR 90 collapses into the bg)",
    );

    // Light theme keeps DarkGrey (a readable gray on white) — unchanged.
    crate::highlight::theme::set_theme_mode(true);
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = true;
    r.render(UiLine::Muted("限流，3s 后自动继续…".into()));
    r.flush_deferred();
    assert!(
        r.body_lines
            .iter()
            .flatten()
            .filter(|c| c.ch != ' ')
            .all(|c| c.style.fg == Some(crate::render::theme::Palette::MUTED_LIGHT)),
        "light-theme muted uses the light slate fallback",
    );
}

/// ToolResult `⎿` glyph sits at col 2 — directly under the tool
/// name's leading character (a `▸ Bash(...)` row puts `▸` at col 0
/// and `B` at col 2, so the result body's `⎿` aligns vertically
/// with the `B`). Matches Claude Code's tool-result layout
/// (screenshot 46) and reads tighter than the previous 4-space
/// indent which left `⎿` floating two columns past the tool name.
#[test]
fn retained_tool_result_arrow_at_col_2() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolResult {
        success: true,
        summary: "3 files changed".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let row_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("└") && vterm.row_text(i).contains("3 files"))
        .unwrap_or_else(|| panic!("tool result row missing\ndump:\n{}", vterm.dump()));
    assert_eq!(
        vterm.cell_at(row_idx, 2).ch,
        '└',
        "tool-result glyph must land at col 2, got row: {:?}\ndump:\n{}",
        vterm.row_text(row_idx),
        vterm.dump()
    );
    for c in 0..2 {
        assert_eq!(
            vterm.cell_at(row_idx, c).ch,
            ' ',
            "cols 0..2 before ⎿ must be blank, col {} is {:?}",
            c,
            vterm.cell_at(row_idx, c).ch,
        );
    }
}

/// End-to-end alignment pin: the `⎿` glyph of a `ToolResult` must
/// land in the same column as the first character of the tool
/// name in the `▸ Tool(...)` row directly above it. Catches future
/// drift in either the tool-call prefix (`"▸ "`) or the result
/// prefix (`"  ⎿ "`) — they have to stay coupled or the visual
/// "tool name ↔ ⎿ (its result)" anchor breaks.
///
/// Iterates over a representative cross-section of tool types
/// (Bash, Grep, Glob, ReadFile, EditFile) — the result-row prefix
/// is dispatched from a single generic `UiLine::ToolResult` arm,
/// not branched on tool name, so any drift would surface here for
/// every tool simultaneously. Test names that are NOT verified
/// here (e.g. WriteFile, SearchReplace, TraceCallers) all share
/// the same code path — covering the cross-section is enough to
/// prove universality.
#[test]
fn retained_tool_result_arrow_aligns_for_every_tool_type() {
    // Each entry: tool name + a sample summary. The first
    // character of `name` is the alignment anchor on the tool-call
    // row; the `⎿` on the result row must sit in the same column.
    let cases: &[(&str, &str)] = &[
        ("Bash", "[elapsed: 0.0s, exit: 0] (1 line)"),
        ("Grep", "203 matches in 18 files"),
        ("Glob", "12 files found:"),
        ("ReadFile", "1| use anyhow::Result;"),
        ("EditFile", "Edited /tmp/foo.rs (3 lines changed)"),
    ];

    for (tool_name, summary) in cases {
        let (mut r, buf) = new_capturing(120, 24);
        let mut vterm = crate::test_term::VirtualTerminal::new(120, 24);
        let status = status_basic();
        r.render(UiLine::ToolCall {
            name: (*tool_name).into(),
            detail: "args".into(),
        });
        r.render(UiLine::ToolResult {
            success: true,
            summary: (*summary).into(),
            diff_stats: None,
            expanded: false,
        });
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status: status.clone(),
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);

        let tool_row = (0..vterm.height() as usize)
            .find(|&i| vterm.row_text(i).contains("●") && vterm.row_text(i).contains(tool_name))
            .unwrap_or_else(|| {
                panic!(
                    "[{tool_name}] tool call row missing\ndump:\n{}",
                    vterm.dump()
                )
            });
        let result_row = (0..vterm.height() as usize)
            .find(|&i| vterm.row_text(i).contains("└"))
            .unwrap_or_else(|| {
                panic!(
                    "[{tool_name}] tool result row missing\ndump:\n{}",
                    vterm.dump()
                )
            });

        let first_char = tool_name.chars().next().unwrap();
        let name_col = (0..vterm.width() as usize)
            .find(|&c| vterm.cell_at(tool_row, c).ch == first_char)
            .unwrap_or_else(|| {
                panic!(
                    "[{tool_name}] first char {first_char:?} not found on tool row: {:?}",
                    vterm.row_text(tool_row)
                )
            });
        let arrow_col = (0..vterm.width() as usize)
            .find(|&c| vterm.cell_at(result_row, c).ch == '└')
            .unwrap_or_else(|| {
                panic!(
                    "[{tool_name}] '└' not found on result row: {:?}",
                    vterm.row_text(result_row)
                )
            });
        assert_eq!(
            arrow_col,
            name_col,
            "[{tool_name}] result '└' col {} must match tool name {:?} col {} \
                 (tool row: {:?}, result row: {:?})",
            arrow_col,
            first_char,
            name_col,
            vterm.row_text(tool_row),
            vterm.row_text(result_row),
        );
    }
}

/// Failure ToolResult: header line is bold red (so users still get
/// the "this is bad" signal) but continuation lines fall back to
/// default fg (so quoted code in error messages — common with
/// edit's "old_string not found" path — doesn't blend visually
/// with diff-remove blocks. See retained.rs UiLine::ToolResult arm.
#[test]
fn retained_tool_result_failure_header_red_body_default() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, buf) = new_capturing(120, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(120, 24);
    let status = status_basic();
    // Multi-line failure body: header + quoted-code detail.
    r.render(UiLine::ToolResult {
        success: false,
        summary: "old_string not found in foo.rs\n759| line content\n760| more code".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Header row: contains the ✗ glyph, cells must be bold + red.
    let header_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("✗") && vterm.row_text(i).contains("not found"))
        .unwrap_or_else(|| panic!("header row missing\ndump:\n{}", vterm.dump()));
    let header_text = vterm.row_text(header_idx);
    let glyph_col = header_text.chars().position(|ch| ch == '✗').unwrap();
    let header_cell = vterm.cell_at(header_idx, glyph_col);
    assert_eq!(
        header_cell.fg,
        Some(crate::render::theme::Palette::ERROR),
        "header `✗` must be red, got {:?}",
        header_cell,
    );
    assert!(
        header_cell.bold,
        "header `✗` must be bold, got {:?}",
        header_cell,
    );

    // Continuation row: contains the quoted code "759|"; must NOT
    // be red (so it stops looking like a diff-remove block).
    let cont_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("759|"))
        .unwrap_or_else(|| panic!("continuation row missing\ndump:\n{}", vterm.dump()));
    let cont_text = vterm.row_text(cont_idx);
    let digit_col = cont_text.find("759|").unwrap();
    let cont_cell = vterm.cell_at(cont_idx, digit_col);
    assert_ne!(
        cont_cell.fg,
        Some(crossterm::style::Color::Red),
        "continuation row must NOT be red (would alias visually with diff-remove): {:?}",
        cont_cell,
    );
}

/// `└` is a leaf marker for the whole tool-result block, not a
/// per-line bullet. When the body wraps to multiple visual rows
/// (narrow terminal, long summary, or `\n`-separated lines) only
/// the FIRST visual row carries `└`; continuation rows align under
/// the text via 4 spaces. Without this, every wrapped chunk shows
/// a redundant `└` at col 2 — the bug fixed alongside this test.
#[test]
fn retained_tool_result_wrap_continuation_has_no_arrow() {
    // 40-col width → row_w = 40 - PAD_COL(2) - prefix(4) = 34.
    // Summary is > 34 cols so it must wrap to at least 2 visual rows.
    let (mut r, buf) = new_capturing(40, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(40, 24);
    let status = status_basic();
    let long_summary = "Created new file /tmp/jeikcode-smoke-temp-check.txt (15 bytes, 1 line)";
    r.render(UiLine::ToolResult {
        success: true,
        summary: long_summary.into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let arrow_rows: Vec<usize> = (0..vterm.height() as usize)
        .filter(|&i| vterm.row_text(i).contains('└'))
        .collect();
    assert_eq!(
        arrow_rows.len(),
        1,
        "`└` must appear on exactly one row (the first), found {} rows. dump:\n{}",
        arrow_rows.len(),
        vterm.dump()
    );
    let first_row = arrow_rows[0];
    // The text just after `└ ` should appear on the first row.
    assert!(
        vterm.row_text(first_row).contains("Created new file"),
        "first row must carry the head of the body, got: {:?}",
        vterm.row_text(first_row)
    );

    // A continuation row exists (the body wrapped) and it must
    // start with 4 spaces (cols 0..4) — same width as `"  └ "` —
    // so the text aligns under the head text, not under the `└`.
    let cont_row = first_row + 1;
    assert!(
        (cont_row as u16) < vterm.height(),
        "expected at least one continuation row, vterm height = {}",
        vterm.height()
    );
    for c in 0..4 {
        assert_eq!(
            vterm.cell_at(cont_row, c).ch,
            ' ',
            "continuation row col {} must be blank, got {:?} (row text: {:?})",
            c,
            vterm.cell_at(cont_row, c).ch,
            vterm.row_text(cont_row),
        );
    }
}

/// DiffBlock: multiple added/removed lines, each with its own
/// marker. Grid-verifies `+` and `-` both appear in the
/// respective rows at the correct indent (7-space prefix).
#[test]
fn retained_diff_block_renders_via_vterm() {
    use crate::render::{DiffEntry, DiffKind};
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::DiffBlock(vec![
        DiffEntry {
            kind: DiffKind::Add,
            old_lineno: None,
            new_lineno: Some(1),
            text: "new line".into(),
        },
        DiffEntry {
            kind: DiffKind::Del,
            old_lineno: Some(1),
            new_lineno: None,
            text: "old line".into(),
        },
    ]));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let has_added = vterm.any_row(|r| r.contains("+") && r.contains("new line"));
    let has_removed = vterm.any_row(|r| r.contains("-") && r.contains("old line"));
    assert!(has_added, "added row missing\ndump:\n{}", vterm.dump());
    assert!(has_removed, "removed row missing\ndump:\n{}", vterm.dump());
}

#[test]
fn edit_result_renders_colored_stats_inline_without_summary_row() {
    use crate::render::{DiffEntry, DiffKind};
    let (mut r, buf) = new_capturing(100, 24);
    r.caps.colors = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    r.render(UiLine::ToolResult {
        success: true,
        summary: "Edited crates/example.rs".into(),
        diff_stats: Some((2, 1)),
        expanded: false,
    });
    r.render(UiLine::EditDiffBlock(vec![
        DiffEntry {
            kind: DiffKind::Add,
            old_lineno: None,
            new_lineno: Some(1),
            text: "new".into(),
        },
        DiffEntry {
            kind: DiffKind::Del,
            old_lineno: Some(1),
            new_lineno: None,
            text: "old".into(),
        },
    ]));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let header_row = (0..vterm.height() as usize)
        .find(|&row| {
            vterm
                .row_text(row)
                .contains("Edited crates/example.rs (+2 -1)")
        })
        .unwrap_or_else(|| panic!("inline edit stats missing\n{}", vterm.dump()));
    let header = vterm.row_text(header_row);
    let add_col = header
        .chars()
        .position(|ch| ch == '+')
        .expect("addition count");
    let remove_col = header
        .chars()
        .position(|ch| ch == '-')
        .expect("removal count");
    assert_eq!(
        vterm.cell_at(header_row, add_col).fg,
        Some(crate::render::theme::diff_add_for_current_theme())
    );
    assert_eq!(
        vterm.cell_at(header_row, remove_col).fg,
        Some(crate::render::theme::diff_remove_for_current_theme())
    );
    assert!(
        !(0..vterm.height() as usize).any(|row| vterm.row_text(row).trim() == "+2 -1"),
        "edit diff must not render a second statistics row\n{}",
        vterm.dump()
    );
}

#[test]
fn diff_block_renders_line_number_gutter() {
    use crate::render::{DiffEntry, DiffKind};
    let (mut r, buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::DiffBlock(vec![
        DiffEntry {
            kind: DiffKind::Context,
            old_lineno: Some(9),
            new_lineno: Some(9),
            text: "keep".into(),
        },
        DiffEntry {
            kind: DiffKind::Del,
            old_lineno: Some(10),
            new_lineno: None,
            text: "old line".into(),
        },
        DiffEntry {
            kind: DiffKind::Add,
            old_lineno: None,
            new_lineno: Some(10),
            text: "new line".into(),
        },
    ]));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.any_row(|row| row.contains("10 - old line")),
        "removed row w/ gutter\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains("10 + new line")),
        "added row w/ gutter\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains("9   keep")),
        "context row w/ gutter\n{}",
        vterm.dump()
    );
}

/// TurnSeparator: blank + `──── Label ────` + blank. The rule
/// spans the full content width with the label centred.
#[test]
fn retained_turn_separator_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::TurnSeparator {
        label: "Sealed · 1 turn".into(),
        duration: None,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let found =
        vterm.any_row(|row| row.contains("─") && row.contains("Sealed") && row.contains("1 turn"));
    assert!(found, "separator missing\ndump:\n{}", vterm.dump());
}

/// TurnSeparator rule must render dim (default fg + SGR 2) — not
/// pinned to a bright muted color. v4.23.0 broadened MUTED_DARK to
/// SGR 37 (light gray) so child rows of tool batches read on Warp
/// dark, but reusing `Role::Muted` here made the `resumed:` rule
/// blend into body text. The fix: this rule is decoration, so it
/// uses SGR-2 dim and leaves fg at terminal default.
///
/// Two complementary assertions are needed: the vterm grid only
/// tracks fg/bold/reverse (no faint/dim field), so `cell.fg.is_none()`
/// alone wouldn't catch a regression to `style_for(Role::Secondary)`
/// — that also has `fg=None` but drops the `\x1b[2m`, leaving the
/// rule at full intensity. We pin the byte stream too so the dim
/// requirement survives a future refactor.
#[test]
fn retained_turn_separator_rule_uses_default_fg() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::TurnSeparator {
        label: "resumed: mcp with plan mode".into(),
        duration: None,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Snapshot raw bytes BEFORE `drain_into_vterm` consumes the
    // buffer — we need to inspect the SGR stream that the vterm
    // grid can't represent.
    let raw_bytes = buf.lock().unwrap().clone();
    drain_into_vterm(&buf, &mut vterm);

    let row_idx = (0..vterm.height() as usize)
        .find(|&r| vterm.row_text(r).contains("─") && vterm.row_text(r).contains("resumed"))
        .unwrap_or_else(|| panic!("separator row missing\ndump:\n{}", vterm.dump()));
    let row_text = vterm.row_text(row_idx);
    let rule_col = row_text.find('─').unwrap();
    let rule_cell = vterm.cell_at(row_idx, rule_col);
    assert!(
        rule_cell.fg.is_none(),
        "separator rule should use terminal-default fg (dimmed via SGR 2), \
             not a pinned color — got fg={:?}",
        rule_cell.fg,
    );

    // Same contract on the `resumed:` label cell — rule and label
    // share one `CellStyle`; a future split that recolours only the
    // label would silently break the "quiet decoration" intent.
    let label_col = row_text.find('r').expect("`resumed` label missing");
    let label_cell = vterm.cell_at(row_idx, label_col);
    assert!(
        label_cell.fg.is_none(),
        "`resumed:` label should share the rule's default-fg style — got fg={:?}",
        label_cell.fg,
    );

    // Byte-stream guard: `\x1b[2m` MUST appear in the rendered
    // output. Catches a regression to `style_for(Role::Secondary)`
    // — same `fg=None` so vterm assertions above pass, but no dim
    // is emitted and the rule visually matches body text again.
    let bytes_str = String::from_utf8_lossy(&raw_bytes);
    assert!(
        bytes_str.contains("\x1b[2m"),
        "separator must emit SGR 2 (faint) so terminal renders the rule \
             and label dimmed against body text; got bytes (truncated): {:?}",
        &bytes_str[..bytes_str.len().min(400)],
    );
}

/// Error line: `[Error: msg]` body row with red fg — we assert
/// the text + the fg style on the '[' cell.
#[test]
fn retained_error_line_renders_via_vterm() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::Error("connection lost".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Find the row containing the error payload (layout-agnostic).
    let row_idx = (0..vterm.height() as usize)
        .find(|&r| {
            let t = vterm.row_text(r);
            t.contains("[Error:") && t.contains("connection lost")
        })
        .unwrap_or_else(|| panic!("error message missing\ndump:\n{}", vterm.dump()));
    let row_text = vterm.row_text(row_idx);
    let idx = row_text.find('[').unwrap();
    let cell = vterm.cell_at(row_idx, idx);
    assert!(
        cell.fg.is_some(),
        "error text should have a foreground color"
    );
}

/// Regression (screenshot 47.png): adjacent bash blocks with NO
/// blank line between them — the previous fix (screenshot 44)
/// over-corrected by stripping the trailing `\n` from the Ctrl+O
/// hint, removing the breathing-row separator. The `\n` IS
/// load-bearing: callers append it to mean "give me one blank row
/// after this for visual separation." Internal `\n`s split into
/// multiple rows; a trailing `\n` adds a single blank tail row.
#[test]
fn retained_command_output_trailing_newline_pushes_blank_separator() {
    let (mut r, _buf) = new_capturing(80, 24);
    let before = r.body_lines.len();
    r.render(UiLine::CommandOutput(
        "  ○ Press Ctrl+o to show real-time output\n".into(),
    ));
    let pushed = r.body_lines.len() - before;
    assert_eq!(
        pushed, 2,
        "trailing \\n must push 1 content row + 1 blank separator — \
             expected 2 rows, got {}. Adjacent bash blocks rely on this \
             blank to visually break apart in scrollback.",
        pushed
    );

    // Confirm the second row is actually blank (whitespace only),
    // so future drift in `wrap_line_to_width` for `""` would still
    // be caught here.
    let last = r.body_lines.last().unwrap();
    assert!(
        last.iter().all(|c| c.ch == ' '),
        "second row must be whitespace-only, got: {:?}",
        last.iter().map(|c| c.ch).collect::<String>()
    );
}

/// Internal `\n`s split into rows (existing invariant — separate
/// from the trailing-`\n` behavior above): `"a\nb\nc"` is three
/// content rows, `"a\nb\nc\n"` is three content rows + one blank
/// tail row.
#[test]
fn retained_command_output_internal_newlines_split_into_rows() {
    let (mut r, _buf) = new_capturing(80, 24);
    let before = r.body_lines.len();
    r.render(UiLine::CommandOutput(
        "line one\nline two\nline three".into(),
    ));
    let pushed = r.body_lines.len() - before;
    assert_eq!(
        pushed, 3,
        "three internal lines, no trailing \\n → 3 rows, got {}",
        pushed
    );

    // Trailing `\n` adds one blank to the existing three lines.
    let before = r.body_lines.len();
    r.render(UiLine::CommandOutput("a\nb\nc\n".into()));
    let pushed = r.body_lines.len() - before;
    assert_eq!(
        pushed, 4,
        "three internal lines + trailing \\n → 4 rows (3 content + 1 blank), got {}",
        pushed
    );
}

/// CommandOutput: `/command` return string rendered as body.
/// Used by /model, /login, /provider etc. to echo status lines.
#[test]
fn retained_command_output_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::CommandOutput(
        "Switched to glm5 · Pro/zai-org/GLM-5".into(),
    ));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let found = vterm.any_row(|row| row.contains("Switched to glm5"));
    assert!(found, "command output missing\ndump:\n{}", vterm.dump());
}

/// StreamingBox / Spinner: the `frame + label` pair now lives in
/// the BODY (not the footer) as an animated "live" row at
/// body_bottom. The emoji/frame is flush-left at col 0 — same
/// gutter as `▸` tool calls and `❯` user echoes — because the
/// previous footer position (col 2, inside PAD_COL margin) left
/// it visually misaligned with surrounding body paragraphs.
#[test]
fn retained_spinner_renders_as_body_row_flush_left() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Thinking".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Top-anchored before any scrollback: the spinner is the only body row,
    // so it sits at the top of the body area rather than leaving a blank gap.
    let spinner_row_idx = 0usize;
    let spinner_row = vterm.row_text(spinner_row_idx);
    assert!(
        spinner_row.contains("⠋") && spinner_row.contains("Thinking"),
        "spinner not found on top body row (got {:?}):\n{}",
        spinner_row,
        vterm.dump()
    );
    // Frame glyph at absolute col 0 — flush-left with body paragraphs.
    assert_eq!(
        vterm.cell_at(spinner_row_idx, 0).ch,
        '⠋',
        "expected frame at col 0, found {:?}:\n{}",
        vterm.cell_at(spinner_row_idx, 0).ch,
        vterm.dump()
    );

    // Footer no longer hosts the spinner — the top_rule row
    // (which USED to share a slot with the spinner) must be empty
    // of any spinner glyphs.
    let top_rule_row = vterm.row_text(24usize.saturating_sub(r.current_footer_rows()));
    assert!(
        !top_rule_row.contains("Thinking"),
        "footer row still carries spinner label: {:?}:\n{}",
        top_rule_row,
        vterm.dump()
    );
}

/// Consecutive Spinner ticks must UPDATE the same body row
/// in-place (animation), not push a new row each tick — otherwise
/// 100ms of animation at 80ms/frame would accumulate 1 row per
/// frame and scroll the user's actual history off-screen in
/// seconds.
#[test]
fn retained_consecutive_spinner_ticks_update_same_body_row() {
    let (mut r, _buf) = new_capturing(80, 24);
    let status = status_basic();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Thinking".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    let after_first = r.body_lines.len();
    assert!(
        after_first >= 1,
        "spinner event must push at least 1 body row (got {})",
        after_first
    );

    // 9 more spinner frames — the usual Braille cycle.
    for frame in ["⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"] {
        r.render(UiLine::StreamingBox {
            buf: String::new(),
            cursor_byte: 0,
            frame,
            label: "Thinking".into(),
            status: status.clone(),
            menu: None,
            attachments: Vec::new(),
        });
    }
    assert_eq!(
        r.body_lines.len(),
        after_first,
        "spinner ticks grew body_lines from {} to {} — each tick \
            must update the same row, not append",
        after_first,
        r.body_lines.len()
    );
}

/// A live spinner is transient even on its first frame. When the body
/// already fills the viewport, creating it must not use the permanent
/// row path's LF and promote history into native scrollback. Tool updates
/// can clear/recreate this row many times during one turn.
#[test]
fn retained_first_spinner_frame_does_not_advance_scrollback() {
    let (mut r, buf) = new_capturing(80, 8);
    r.status = status_basic();
    let body_capacity = 8usize.saturating_sub(r.current_footer_rows());
    r.body_lines = vec![Vec::new(); body_capacity];

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Brewing · 10s · ↑ 762 tokens".into(),
        status: status_basic(),
        menu: None,
        attachments: Vec::new(),
    });

    assert_eq!(
        r.scrolled_off, 0,
        "transient spinner creation must not promote a body row into scrollback"
    );
    assert!(
        !buf.lock().unwrap().contains(&b'\n'),
        "first spinner frame must not emit the permanent body path's eager LF"
    );
    assert!(r.live_spinner_active);
    assert_eq!(r.body_lines.len(), body_capacity + 1);
}

#[test]
fn retained_full_body_clears_spinner_strip_without_touching_footer() {
    let height = 8u16;
    let (mut r, buf) = new_capturing(80, height);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let body_capacity = (height as usize).saturating_sub(r.current_footer_rows());
    for i in 0..body_capacity {
        r.render(UiLine::AssistantText(format!("body-{i}\n")));
    }
    r.flush_deferred();

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Brewing".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    assert!(r.live_spinner_spacer_active);
    let bottom = r.body_bottom_row();
    assert_eq!(bottom as usize, body_capacity);

    buf.lock().unwrap().clear();
    assert!(r.clear_live_spinner());
    let emitted = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    let spacer_row = bottom - 1;
    assert!(
        emitted.contains(&format!("\x1b[{spacer_row};1H\x1b[K"))
            && emitted.contains(&format!("\x1b[{bottom};1H\x1b[K")),
        "clear must erase the spacer and spinner rows: {emitted:?}"
    );
    assert!(
        !emitted.contains(&format!("\x1b[{};1H\x1b[K", bottom + 1)),
        "clear must not erase the footer top row: {emitted:?}"
    );
}

#[test]
fn retained_tool_group_then_spinner_has_one_stable_blank_row() {
    use crate::render::ToolGroupChild;

    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::ToolGroupRender {
        batch_id: "batch-spacing".into(),
        header: "● Running 2 bash calls".into(),
        children: vec![
            ToolGroupChild {
                call_id: "call-1".into(),
                text: "└ Bash(first)".into(),
            },
            ToolGroupChild {
                call_id: "call-2".into(),
                text: "└ Bash(second)".into(),
            },
        ],
    });
    let before_spinner = r.body_lines.len();

    for frame in ["⠋", "⠙", "⠹"] {
        r.render(UiLine::StreamingBox {
            buf: String::new(),
            cursor_byte: 0,
            frame,
            label: "Percolating · 1m2s · ↑ 552 tokens".into(),
            status: status.clone(),
            menu: None,
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let child_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Bash(second)"))
        .unwrap_or_else(|| panic!("last tool child missing:\n{}", vterm.dump()));
    let spinner_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Percolating"))
        .unwrap_or_else(|| panic!("spinner missing:\n{}", vterm.dump()));
    assert_eq!(
        spinner_row - child_row,
        2,
        "tool output and spinner must have exactly one blank row between them:\n{}",
        vterm.dump()
    );
    assert_eq!(
        r.body_lines.len(),
        before_spinner + 2,
        "spinner ticks must reuse one transient spacer plus one live row"
    );

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    assert_eq!(
        r.body_lines.len(),
        before_spinner,
        "clearing the spinner must also remove its transient spacer"
    );
}

/// AssistantText arriving after a live spinner COVERS the
/// spinner row (it's a transient indicator, not a historical
/// paragraph header). Answer text appears exactly where
/// `⠋ Pondering…` was, no stacked ghost, no scrollback pollution.
#[test]
fn retained_assistant_text_covers_spinner_row() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("Hello world\n".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Spinner must be GONE from the visible grid — assistant
    // text has overwritten its row.
    let has_spinner = vterm.any_row(|row| row.contains("⠋") && row.contains("Pondering"));
    let has_text = vterm.any_row(|row| row.contains("Hello world"));
    assert!(
        !has_spinner,
        "spinner still visible after AssistantText — it must be \
             covered, not frozen:\n{}",
        vterm.dump()
    );
    assert!(has_text, "assistant text missing:\n{}", vterm.dump());

    // And removed from history: body_lines should not carry a
    // lingering spinner entry that would re-surface on
    // repaint or resize.
    let spinner_in_history = r.body_lines.iter().any(|row| {
        let text: String = row.iter().map(|c| c.ch).collect();
        text.contains("Pondering")
    });
    assert!(
        !spinner_in_history,
        "spinner row still in body_lines — it must be popped when \
             covered"
    );
}

/// Tool-call streaming paints a transient "Preparing Tool(...)" live spinner.
/// When the real in-flight tool row arrives, that spinner must be removed
/// rather than becoming a second visible `WriteFile(test.txt)` row.
#[test]
fn retained_tool_call_inflight_covers_streaming_spinner_row() {
    let (mut r, _buf) = new_capturing(80, 24);
    let status = status_basic();

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "●",
        label: "Preparing WriteFile(test.txt)".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCallInFlight {
        id: "call-write-1".into(),
        name: "WriteFile".into(),
        detail: "test.txt".into(),
        hint: None,
    });

    let row_texts: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().map(|c| c.ch).collect::<String>())
        .collect();
    let write_rows = row_texts
        .iter()
        .filter(|t| t.contains("WriteFile(test.txt)"))
        .count();

    assert_eq!(
        write_rows, 1,
        "streaming spinner plus in-flight tool must leave exactly one WriteFile row: {:?}",
        row_texts
    );
    assert!(
        !row_texts.iter().any(|t| t.contains("Preparing WriteFile")),
        "transient Preparing row leaked into history: {:?}",
        row_texts
    );
    assert!(
        !r.live_spinner_active,
        "live spinner state must be cleared once the tool row owns the slot"
    );
}

/// Same as the in-flight path, but for approval/replay paths that render a
/// static ToolCall row directly.
#[test]
fn retained_static_tool_call_covers_streaming_spinner_row() {
    let (mut r, _buf) = new_capturing(80, 24);
    let status = status_basic();

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "●",
        label: "Preparing WriteFile(test.txt)".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.render(UiLine::ToolCall {
        name: "WriteFile".into(),
        detail: "test.txt".into(),
    });

    let row_texts: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().map(|c| c.ch).collect::<String>())
        .collect();
    let write_rows = row_texts
        .iter()
        .filter(|t| t.contains("WriteFile(test.txt)"))
        .count();

    assert_eq!(
        write_rows, 1,
        "streaming spinner plus static tool call must leave exactly one WriteFile row: {:?}",
        row_texts
    );
    assert!(
        !row_texts.iter().any(|t| t.contains("Preparing WriteFile")),
        "transient Preparing row leaked into history: {:?}",
        row_texts
    );
}

/// Models commonly emit a leading `\n` (or several) before
/// actual reply text — a warm-up that prior code treated as a
/// paragraph-boundary blank because the tail was the live
/// spinner (non-blank cells, fails `tail_blank` check). Result
/// was a ghost blank row between the user message spacer and
/// the first real content. Fix: treat "tail is live spinner"
/// the same as "tail is blank" — the spinner is transient, not
/// a paragraph we need to visually separate from.
#[test]
fn retained_leading_blank_assistant_text_does_not_add_ghost_row() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    r.render(UiLine::User("hi-from-user".into()));
    r.flush_deferred();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    // Leading `\n` warm-up from the model — this is the case
    // that produces the ghost blank before the fix.
    r.render(UiLine::AssistantText("\n".into()));
    // Then the real content.
    r.render(UiLine::AssistantText("Hello world\n".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let user_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("hi-from-user"))
        .unwrap_or_else(|| panic!("user echo missing:\n{}", vterm.dump()));
    let hello_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("Hello world"))
        .unwrap_or_else(|| panic!("Hello world missing:\n{}", vterm.dump()));

    // The background hugs the user content, leaving one paragraph blank
    // before assistant text. A leading '\n' from the model must not add a
    // second ghost spacer.
    assert_eq!(
        hello_row - user_row,
        2,
        "expected 1 blank row between user and assistant, got {} \
             blank row(s) — leading `\\n` from model created a ghost \
             spacer:\n{}",
        hello_row.saturating_sub(user_row).saturating_sub(1),
        vterm.dump()
    );
}

/// Realistic flow: user sends a message → spinner shows →
/// assistant text streams in. The assistant text must land on
/// EXACTLY the spinner's row (no empty row between spinner's
/// former slot and the new text). User-message blank spacer is
/// still there (it lives above the spinner's slot), but no
/// additional blank gets introduced by clear_live_spinner.
#[test]
fn retained_spinner_replacement_leaves_no_extra_blank() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    r.render(UiLine::User("hi-from-user".into()));
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("Hello world\n".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Find the rows that carry our 3 markers.
    let user_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("hi-from-user"))
        .unwrap_or_else(|| panic!("user echo row missing:\n{}", vterm.dump()));
    let hello_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("Hello world"))
        .unwrap_or_else(|| panic!("assistant text row missing:\n{}", vterm.dump()));

    // Expected layout (bottom-anchored):
    //   <user_row>:     "❯ hi-from-user"
    //   <user_row + 1>: blank (UiLine::User's paragraph spacer)
    //   <user_row + 2>: "Hello world"  ← replaced spinner in-place
    //
    // No extra gap may be introduced by spinner replacement.
    assert_eq!(
        hello_row - user_row,
        2,
        "expected 1 spacer row between user and assistant, got {} \
             rows gap:\n{}",
        hello_row.saturating_sub(user_row).saturating_sub(1),
        vterm.dump()
    );
}

/// Diagnostic: realistic flow — User → idle InputPrompt (sent
/// BEFORE the first spinner tick to mirror the on_submit
/// transition) → multiple spinner ticks → assertion on grid
/// layout. User reported TWO blanks between `> 你好` and
/// `● Pondering` — spec says there should be exactly ONE.
#[test]
fn retained_user_then_spinner_has_exactly_one_blank_between() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    r.render(UiLine::User("hi-from-user".into()));
    // on_submit in the real app triggers a render pass before
    // the first spinner tick lands — simulate that here.
    r.flush_deferred();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    // Several animation ticks, then a final flush.
    for frame in ["⠙", "⠹", "⠸", "⠼"] {
        r.render(UiLine::StreamingBox {
            buf: String::new(),
            cursor_byte: 0,
            frame,
            label: "Pondering".into(),
            status: status.clone(),
            menu: None,
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let user_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("hi-from-user"))
        .unwrap_or_else(|| panic!("user echo missing:\n{}", vterm.dump()));
    let spin_row = (0..24)
        .find(|r| vterm.row_text(*r).contains("Pondering"))
        .unwrap_or_else(|| panic!("spinner missing:\n{}", vterm.dump()));

    assert_eq!(
        spin_row - user_row,
        2,
        "expected exactly 1 paragraph blank between user message and \
            spinner, got {} blank row(s):\n{}",
        spin_row.saturating_sub(user_row).saturating_sub(1),
        vterm.dump()
    );
}

#[test]
fn retained_user_after_local_command_output_has_one_leading_blank() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // A resumed/long-running session has a full body viewport. The
    // screenshot regression only appears once new rows advance that
    // viewport, not in a nearly empty transcript.
    for i in 0..30 {
        r.render(UiLine::CommandOutput(format!("older-{i:02}")));
    }
    // Match the real `/model` success path: the event loop removes the
    // translated payload's line ending, then the idle prompt is painted
    // before the next submission clears the composer and emits the echo.
    r.render(UiLine::CommandOutput(
        "Switched to provider · model; default for new sessions".into(),
    ));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    r.render(UiLine::ClearTransient);
    r.render(UiLine::User("now?".into()));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let output_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Switched to provider"))
        .unwrap_or_else(|| panic!("model output missing:\n{}", vterm.dump()));
    let user_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("now?"))
        .unwrap_or_else(|| panic!("user echo missing:\n{}", vterm.dump()));

    assert_eq!(
        user_row - output_row,
        2,
        "local command output and the next user message need one paragraph blank"
    );
    assert!(
        vterm.row_text(output_row + 1).trim().is_empty(),
        "the intervening physical terminal row must be blank:\n{}",
        vterm.dump()
    );
}

#[test]
fn retained_user_reuses_existing_leading_blank() {
    let (mut r, _buf) = new_capturing(80, 24);

    r.render(UiLine::User("first".into()));
    let rows_after_first = r.body_lines.len();
    r.render(UiLine::User("second".into()));

    // The first user event already supplied its trailing spacer. The
    // second event must reuse it rather than introducing another blank.
    // Each user block is content + paragraph blank. The second message
    // reuses the first block's trailing blank as its leading boundary.
    assert_eq!(r.body_lines.len(), rows_after_first + 2);
    assert!(r.body_lines[rows_after_first - 1].is_empty());
    assert!(r.body_lines[rows_after_first]
        .iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .contains("second"));
}

#[test]
fn retained_full_viewport_keeps_user_spinner_blank_and_logical_top() {
    let width = 80u16;
    let height = 12u16;
    let (mut r, buf) = new_capturing(width, height);
    let mut vterm = crate::test_term::VirtualTerminal::new(width, height);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let body_capacity = (height as usize).saturating_sub(r.current_footer_rows());

    for i in 0..body_capacity.saturating_sub(2) {
        r.render(UiLine::AssistantText(format!("older-{i:02}\n")));
    }
    r.render(UiLine::User("latest-user".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert_eq!(
        r.body_lines.len().saturating_sub(r.scrolled_off),
        body_capacity,
        "setup must exactly fill the permanent body viewport"
    );
    let expected_top: String = r.body_lines[r.scrolled_off]
        .iter()
        .map(|cell| cell.ch)
        .collect();

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Noodling".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let user_row = (0..body_capacity)
        .find(|row| vterm.row_text(*row).contains("latest-user"))
        .unwrap_or_else(|| panic!("user echo missing:\n{}", vterm.dump()));
    let spinner_row = (0..body_capacity)
        .find(|row| vterm.row_text(*row).contains("Noodling"))
        .unwrap_or_else(|| panic!("spinner missing:\n{}", vterm.dump()));

    assert_eq!(
        spinner_row - user_row,
        2,
        "full viewport must retain exactly one paragraph blank between user and spinner:\n{}",
        vterm.dump()
    );
    assert_eq!(
        vterm.row_text(0).trim_end(),
        expected_top.trim_end(),
        "transient tail preservation must not move the logical scrollback top"
    );
}

#[test]
fn retained_full_viewport_spinner_to_tool_restores_continuous_body() {
    let width = 80u16;
    let height = 12u16;
    let (mut r, buf) = new_capturing(width, height);
    let mut vterm = crate::test_term::VirtualTerminal::new(width, height);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let body_capacity = (height as usize).saturating_sub(r.current_footer_rows());

    for i in 0..body_capacity.saturating_sub(2) {
        r.render(UiLine::AssistantText(format!("tool-seed-{i:02}\n")));
    }
    r.render(UiLine::User("tool-request".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Noodling".into(),
        status,
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        r.live_spinner_tail_compacted,
        "setup must paint the full-viewport compacted spinner layout"
    );

    r.render(UiLine::ToolCall {
        name: "Read".into(),
        detail: "src/lib.rs".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(!r.live_spinner_tail_compacted);
    let expected_top: String = r.body_lines[r.scrolled_off]
        .iter()
        .map(|cell| cell.ch)
        .collect();
    assert_eq!(
        vterm.row_text(0).trim_end(),
        expected_top.trim_end(),
        "spinner-to-tool transition left physical rows out of sync with scrolled_off:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains("Read") && row.contains("src/lib.rs")),
        "tool row missing after spinner transition:\n{}",
        vterm.dump()
    );
}

/// If the turn ends with NO text output (just an empty input
/// prompt arrives after the spinner), the spinner must also
/// disappear. User's view: the in-progress indicator was
/// transient; once the render state moves on, no residue remains.
#[test]
fn retained_input_prompt_clears_live_spinner() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    // Directly back to input with no assistant output between.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let has_spinner = vterm.any_row(|row| row.contains("⠋") && row.contains("Pondering"));
    assert!(
        !has_spinner,
        "spinner still visible after returning to input prompt:\n{}",
        vterm.dump()
    );
}

/// Markdown inline: `**bold**` + `` `code` `` rendered in
/// the assistant-text stream. Grid inspects specific cells to
/// confirm bold and bright-white fg survived the markdown → cells →
/// serialize → vte parse round-trip.
#[test]
fn retained_markdown_inline_styles_via_vterm() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::AssistantText(
        "Hello **bold** and `code` here\n".into(),
    ));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let row_idx = (0..vterm.height() as usize)
        .find(|&r| vterm.row_text(r).contains("Hello bold and code here"))
        .unwrap_or_else(|| panic!("inline markdown text missing\ndump:\n{}", vterm.dump()));
    let row_text = vterm.row_text(row_idx);
    // 'b' of "bold" — the '*' markers are consumed. With
    // `  Hello **bold** and`, after markdown render it becomes
    // `  Hello bold and …`. Locate 'b' of "bold" and assert
    // its cell is bold.
    let bold_pos = row_text
        .find("bold")
        .expect("expected 'bold' in rendered text");
    let cell = vterm.cell_at(row_idx, bold_pos);
    assert!(
        cell.bold,
        "bold cell at col {} should be bold: {:?}\ndump:\n{}",
        bold_pos,
        cell,
        vterm.dump()
    );
    // Inline code: bright cyan (SGR 96) but NOT bold (bold made it flare in
    // dense prose — weight is reserved for **bold**). The 16-colour SGR lets
    // the terminal theme remap the shade; in CellStyle this arrives as
    // `Color::Cyan` (crossterm's name for SGR 96 / bright cyan).
    let code_pos = row_text
        .find("code")
        .expect("expected 'code' in rendered text");
    let code_cell = vterm.cell_at(row_idx, code_pos);
    assert!(
        !code_cell.bold,
        "inline code cell must NOT be bold (de-flare): {:?}",
        code_cell
    );
    assert_eq!(
        code_cell.fg,
        Some(Color::AnsiValue(115)),
        "inline code cell must carry the jade-teal fallback fg: {:?}",
        code_cell
    );
}

/// Plain assistant paragraphs must retain their 2-col indent even
/// after symbol-bearing rows move to col 0. Regression guard for
/// the hierarchy: symbols at col 0, prose at col 2.
#[test]
fn retained_assistant_paragraph_indent_preserved() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::AssistantText("hello world\n".into()));
    r.render(UiLine::TurnComplete);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let row_idx = (0..vterm.height() as usize)
        .find(|&i| vterm.row_text(i).contains("hello world"))
        .unwrap_or_else(|| panic!("assistant text row missing\ndump:\n{}", vterm.dump()));
    assert_eq!(vterm.cell_at(row_idx, 0).ch, ' ', "col 0 must be blank");
    assert_eq!(vterm.cell_at(row_idx, 1).ch, ' ', "col 1 must be blank");
    assert_eq!(
        vterm.cell_at(row_idx, 2).ch,
        'h',
        "assistant text must start at col 2, got row: {:?}",
        vterm.row_text(row_idx)
    );
}

/// Regression: user reports bot_rule row visibly shortens when
/// the input wraps from 1 line to 2 lines. Hypothesis: diff
/// spurious-skips the bot_rule row, or paint_body/footer
/// miscomputes bot_rule_row and overwrites it.
///
/// Direct assertion: after wrapping, inspect Screen.prev_cells
/// (which is "what we just emitted") — every column in the
/// bot_rule row must contain either a PAD_COL blank or a '─'.
#[test]
fn retained_bot_rule_full_width_after_wrap() {
    let (mut r, _buf) = new_capturing(40, 24);
    let status = status_basic();
    // Short input → 1-row middle.
    r.render(UiLine::InputPrompt {
        buf: "hi".into(),
        cursor_byte: 2,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Long input → 2-row middle.
    let long: String = std::iter::repeat('中').take(40).collect();
    r.render(UiLine::InputPrompt {
        buf: long.clone(),
        cursor_byte: long.len(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Inspect the newly-emitted frame (prev_cells after swap).
    let h = r.screen.height() as usize;
    let footer_rows = r.current_footer_rows();
    // Footer is bottom-docked (`footer_top = h - footer_rows`) even with an
    // empty body. Layout: top_rule + middle×N + bot_rule + status.
    // With 2-row middle: bot_rule at footer_top + 1 + 2.
    // text_budget = w - 2 ("> " prefix) = 38 for w=40.
    let footer_top = h.saturating_sub(footer_rows);
    let (lines, _, _) = crate::width::wrap_with_cursor(&long, 40 - 2, long.len());
    assert!(lines.len() >= 2, "test setup: expected wrap");
    let bot_rule_row = footer_top + 1 + lines.len();
    let prev_cells = r.screen.prev_cells_for_test();
    let row_cells = &prev_cells[bot_rule_row];

    // Rule is flush-left/right now — every col 0..w is '─'.
    for (col, cell) in row_cells.iter().enumerate() {
        assert_eq!(
            cell.ch, '─',
            "col {} expected '─', got {:?} (rule short!)",
            col, cell
        );
    }
}

/// Regression for "login 后 输入内容过长不自动换行" report.
/// User observed a single long-line input not wrapping — turned
/// out the buffer was 202 display cols vs the 203-col budget, so
/// legit 1-row. This test pins down that an input CLEARLY past
/// the budget produces a multi-row footer, and the cursor
/// lives in the LAST middle row (not the first).
#[test]
fn retained_long_input_wraps_to_multi_row_footer() {
    // Small screen so wrap happens without massive test data.
    // text_budget = width - 6 = 34, so any input > 34 cols wraps.
    let (mut r, _buf) = new_capturing(40, 24);
    // 40 CJK characters = 80 display cols → wraps to 3 rows (cols
    // 0..33, 34..67, 68..79). Each row has ~17 Chinese chars.
    let long: String = std::iter::repeat('中').take(40).collect();
    // cursor_byte = full UTF-8 length of the input (3 bytes per char × 40).
    r.render(UiLine::InputPrompt {
        buf: long.clone(),
        cursor_byte: long.len(),
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Directly query wrap result to verify wrap happened.
    let (lines, cursor_row, _cursor_col) =
        crate::width::wrap_with_cursor(&long, 40 - 6, long.len());
    assert!(
        lines.len() >= 2,
        "expected 2+ wrapped rows, got {} line(s): {:?}",
        lines.len(),
        lines
    );
    // Cursor should be in the LAST wrapped row (end of buffer).
    assert_eq!(
        cursor_row,
        lines.len() - 1,
        "cursor should be in last middle row"
    );

    // Now the integration check: the internal footer-rows count
    // must match wrap output. If paint_footer miscomputes, the
    // body area overlaps the multi-row middle.
    assert_eq!(
        r.current_footer_rows(),
        // 1 top rule + lines.len() + 1 bot rule + 0 menu + status(1)
        // (spinner moved to body — no longer reserves a footer row)
        1 + lines.len() + 1 + 1,
        "footer_rows must account for wrapped middle row count"
    );
}

/// Wide CJK input end-to-end: render "你是谁" from empty, assert
/// all three glyphs reach the terminal. Earlier revisions pinned
/// CONSECUTIVE emission (no CUP between wide chars) to validate
/// the run-packing optimization. That optimization turned out to
/// be the root cause of a Windows bug: `unicode-width`'s default
/// narrow interpretation of East Asian Ambiguous characters
/// disagreed with legacy conhost / xterm.js (which render them at
/// 2 cols in CJK locale), so the model-predicted cursor drifted
/// from the real cursor and subsequent patches landed at wrong
/// columns. `serialize_patches` now forces a CUP before each
/// patch following a non-ASCII cell (codepoint >= U+0080), so
/// any width-prediction error self-corrects immediately. This
/// test only asserts all three glyphs reach the stream — CUP
/// interleaving between them is the desired new shape.
#[test]
fn retained_wide_char_input_keeps_all() {
    let (mut r, buf) = new_capturing(80, 24);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: "".into(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    buf.lock().unwrap().clear();

    r.render(UiLine::InputPrompt {
        buf: "你是谁".into(),
        cursor_byte: 9,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let stream_bytes = std::mem::take(&mut *buf.lock().unwrap());
    let stream = String::from_utf8_lossy(&stream_bytes).to_string();
    for ch in ['你', '是', '谁'] {
        assert!(
            stream.contains(ch),
            "wide char {:?} missing from retained emit stream:\n{}",
            ch,
            stream
        );
    }
}

/// Mac Terminal.app drops bytes mid-sequence when a single
/// `write_all` carries ~1KB+ of mixed CSI/SGR/UTF-8 — observed as
/// "bot_rule row shortens" after a big cold-start paint. The
/// workaround in `flush_deferred` splits emits into 512 B chunks.
/// Regression: a cold-start full frame (welcome + footer +
/// menu open) must produce > 1 write call, with every chunk
/// except the last sized exactly 512 bytes.
#[test]
fn retained_large_frame_splits_into_512b_chunks() {
    let (mut r, chunks) = new_chunk_counting(80, 24);
    let status = status_basic();

    // Build up a painted frame with welcome + open menu so the
    // cold-start emit is comfortably over 512 B. Welcome rows are
    // emitted via the body scrollback path (one write_all each),
    // so we reset the chunk tally after that stage and measure
    // only the footer paint — that's the one `flush_deferred`
    // splits into 512 B chunks.
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    chunks.lock().unwrap().clear();
    let items: Vec<(String, String)> = vec![
        ("model".into(), "Switch model".into()),
        ("provider".into(), "Add provider".into()),
        ("session".into(), "New session".into()),
        ("resume".into(), "Resume session".into()),
    ];
    r.render(UiLine::InputPrompt {
        buf: "/".into(),
        cursor_byte: 1,
        menu: Some(MenuPayload {
            items,
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();

    let sizes = chunks.lock().unwrap().clone();
    let total: usize = sizes.iter().sum();
    assert!(
        total > 512,
        "test needs a > 512 B frame to exercise chunking; got {} B (sizes: {:?})",
        total,
        sizes
    );
    assert!(
        sizes.len() > 1,
        "large frame must split into >1 write ({} B in one call)\nsizes: {:?}",
        total,
        sizes
    );
    // At least one chunk must be exactly 512 B — that's the
    // signature of the chunking loop actually firing on the main
    // diff payload. Small preamble writes (DECSTBM setup, cursor
    // moves emitted via separate `write!` calls outside the loop)
    // legitimately appear as their own sub-512 chunks.
    assert!(
        sizes.iter().any(|&s| s == 512),
        "expected at least one 512 B chunk from the chunking loop; sizes: {:?}",
        sizes
    );
    assert!(
        sizes.iter().all(|&s| s <= 512),
        "no chunk may exceed 512 B (sizes: {:?})",
        sizes
    );
}

/// Small frames must NOT chunk — a steady-state keystroke stays within the paint write
/// budget. Unix emits a separate 3-byte DA1 query after painting to unstick the terminal
/// input parser; it is not part of the frame payload (pinned byte-for-byte by
/// `unstick_input_parser_emits_da1_query`), so it must not consume a frame slot.
#[test]
fn retained_small_frame_single_write() {
    let (mut r, chunks) = new_chunk_counting(80, 24);
    let status = status_basic();
    // Warm up so prev_cells matches.
    r.render(UiLine::InputPrompt {
        buf: "h".into(),
        cursor_byte: 1,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    chunks.lock().unwrap().clear();

    // Single keystroke — delta ≪ 512 B.
    r.render(UiLine::InputPrompt {
        buf: "hi".into(),
        cursor_byte: 2,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let sizes = chunks.lock().unwrap().clone();
    #[cfg(unix)]
    let frame_writes = {
        // The parser-safety query is a separate terminal write; do not count it as a
        // frame write or relax the four-write paint budget.
        assert_eq!(sizes.last().copied(), Some(3), "Unix DA1 write missing");
        &sizes[..sizes.len() - 1]
    };
    #[cfg(not(unix))]
    let frame_writes = sizes.as_slice();
    assert!(
        !frame_writes.is_empty(),
        "keystroke emitted no frame: {sizes:?}"
    );
    assert!(
        frame_writes.len() <= 4,
        "steady-state keystroke should be within expected write count (sizes: {sizes:?})"
    );
    if frame_writes.len() == 1 {
        assert!(
            frame_writes[0] < 512,
            "keystroke delta should be well under 512 B (got {} B)",
            frame_writes[0]
        );
    }
}

/// After `/clear` (renderer.clear_screen + re-render Welcome),
/// the welcome must reappear on the grid. Previous bug: the
/// immediate-mode renderer's diff cache was left intact by
/// `clear_screen`, so the next welcome paint saw prev=welcome
/// (stale), emitted no diff, and the terminal stayed blank.
/// Retained mode closes this hole by blowing away the whole
/// Screen model inside `clear_screen` — this test pins that
/// behaviour.
#[test]
fn retained_clear_screen_then_welcome_renders_via_vterm() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Initial welcome.
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        (0..24).any(|row| vterm.row_text(row).contains("JeikCode")),
        "baseline welcome missing:\n{}",
        vterm.dump()
    );

    // /clear — wipe terminal + re-render welcome. Note the
    // `clear_screen` call wipes state but doesn't repaint; the
    // next Welcome + flush does.
    r.clear_screen();
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Welcome must be back.
    let still_has = (0..24)
        .filter(|row| vterm.row_text(*row).contains("JeikCode"))
        .count();
    assert_eq!(
        still_has,
        1,
        "after /clear the welcome must appear exactly once (not 0, not 2+):\n{}",
        vterm.dump()
    );
}

/// `resume_from_external` (OAuth browser return, `/shell` exit)
/// must (1) emit `\x1b[2J\x1b[H` to clear whatever the child
/// process left on screen, and (2) invalidate the Screen cache
/// so the next paint is a cold-start full repaint — otherwise
/// the diff would skip every cell that happens to match
/// prev_cells and the terminal would stay blank with a stale
/// cache believing everything is fine.
#[test]
fn retained_resume_from_external_clears_and_forces_repaint() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Paint welcome first, drain so vterm + terminal state agree.
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        (0..24).any(|row| vterm.row_text(row).contains("JeikCode")),
        "baseline welcome missing:\n{}",
        vterm.dump()
    );

    // Simulate the child process scribbling garbage on the
    // terminal — vterm feeds bytes only from the renderer's
    // sink, so we feed the "garbage" directly to vterm to
    // mimic a post-child state where on-screen content no
    // longer matches renderer's prev_cells.
    vterm.feed(b"\x1b[1;1H*** child process noise ***\r\n");
    assert!(
        vterm.row_text(0).contains("child process noise"),
        "setup: child-noise didn't land on vterm:\n{}",
        vterm.dump()
    );

    // Clear capture buffer so we can observe ONLY the bytes
    // emitted by resume_from_external + the next flush.
    buf.lock().unwrap().clear();
    r.resume_from_external();
    let resume_bytes = buf.lock().unwrap().clone();
    let resume_str = String::from_utf8_lossy(&resume_bytes);
    // Resume now uses per-row CUP+EL instead of ED (iTerm2 3.5+
    // observed to ignore `\x1b[2J` under certain states). Assert
    // the equivalent semantics: at least one EL landed AND the
    // cursor homes. The real behavioral check (no stale child
    // noise) runs at the end of this test.
    assert!(
        resume_str.contains("\x1b[K") && resume_str.contains("\x1b[H"),
        "resume must emit per-row EL + home: {:?}",
        resume_str
    );
    drain_into_vterm(&buf, &mut vterm);

    // After resume the next render must fully repaint against
    // blank prev_cells — verify by rendering the SAME welcome
    // content as before (so a naive cache would emit zero
    // bytes) and asserting it still produces a non-trivial
    // emit that restores JeikCode on the grid.
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
            (0..24).any(|row| vterm.row_text(row).contains("JeikCode")),
            "after resume_from_external the next paint must restore welcome (full repaint, not diff-skip):\n{}",
            vterm.dump()
        );
    assert!(
        !vterm.row_text(0).contains("child process noise"),
        "resume must erase child-process garbage at row 0:\n{}",
        vterm.dump()
    );
}

/// Regression for the "/ then Esc" ghost. With menu open the
/// footer is taller so the bottom-anchored welcome paints at
/// rows A..B. When the menu closes the footer shrinks and the
/// welcome paints at rows A+k..B+k (further down). If the
/// geometry-change path invalidates prev_cells without also
/// erasing the terminal, the diff against blank-prev skips
/// blank cells in the new frame — so the old welcome at rows
/// A..A+k-1 stays on screen as a ghost underneath the fresh
/// paint.
#[test]
fn retained_menu_close_leaves_no_welcome_ghost() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Initial welcome (no menu). Footer = 4 rows (top_rule /
    // middle / bot_rule / status). Welcome 8 rows bottom-anchored
    // at rows 12..=19 (0-idx). Banner = title + path + model +
    // blank + 3 hint rows + trailing blank.
    r.render(UiLine::Welcome {
        model: "glm-5".into(),
        working_dir: "~/project/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Open menu ("/" pressed). Footer grows by 4 rows (menu) →
    // 8 rows. Welcome (8 rows) paints at 0-idx rows 8..=15.
    let items: Vec<(String, String)> = vec![
        ("model".into(), "Switch model".into()),
        ("provider".into(), "Add provider".into()),
        ("session".into(), "New session".into()),
        ("resume".into(), "Resume session".into()),
    ];
    r.render(UiLine::InputPrompt {
        buf: "/".into(),
        cursor_byte: 1,
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Close menu (Esc). Footer shrinks back to 4 — the cell-diff
    // path repaints. In append-only mode body is top-anchored so
    // welcome rows don't change row position; this just verifies
    // we don't accidentally duplicate them on the grid.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Welcome brand must appear EXACTLY once on the grid (top-
    // anchored layout makes ghost rows from the OLD bottom-anchored
    // re-paint impossible, but we keep the invariant pinned).
    let brand_rows = (0..24)
        .filter(|r| vterm.row_text(*r).contains("JeikCode"))
        .count();
    assert_eq!(
        brand_rows,
        1,
        "menu-close: welcome brand should appear exactly once \
             (got {}):\n{}",
        brand_rows,
        vterm.dump()
    );
    // Use the `∙ ` prefix unique to the welcome cwd row so we
    // don't also match the status row's `model · cwd` glue.
    let cwd_rows = (0..24)
        .filter(|r| vterm.row_text(*r).contains("∙ ~/project"))
        .count();
    assert_eq!(
        cwd_rows,
        1,
        "menu-close: welcome cwd should appear exactly once \
             (got {}):\n{}",
        cwd_rows,
        vterm.dump()
    );
}

/// Regression for user report: after `/model` switched providers,
/// scrolling up showed the welcome banner + prior messages
/// duplicated in scrollback. Root cause (historical, pre
/// append-only refactor): `/model` changes the status-line text,
/// which can change the footer height (status wraps, or
/// spinner/menu rows differ between frames). When
/// `current_footer_rows()` shifted, the DECSTBM
/// shrunk/grew branches cleared the viewport and re-emitted every
/// cached body row through `emit_body_line_inner` — which used
/// `\n` at the region bottom, scrolling the top row into
/// terminal scrollback. Any cached body row that had already
/// entered scrollback during its original emit then entered a
/// second time: a duplicate the user saw on scroll-up.
///
/// Repro: fill body past the viewport so a known welcome line
/// lives in scrollback once, then change the footer height by
/// swapping in an input long enough to wrap the middle to 2+
/// rows. The hint line must still appear exactly once in
/// scrollback afterwards — the repaint must not re-scroll it.
#[test]
fn retained_footer_growth_does_not_duplicate_scrollback() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // Welcome (7 body rows) + 20 User echoes (2 rows each =
    // 40 body rows). Total 47 rows pushed; body region bottom
    // with a 1-line-input footer is < 20, so ~27 rows are
    // already in terminal scrollback via the normal emit path.
    r.render(UiLine::Welcome {
        model: "MiniMax-M2.7".into(),
        working_dir: "~/Documents/workspace/jeikcode".into(),
    });
    for i in 0..20 {
        r.render(UiLine::User(format!("msg-{:03}", i)));
    }
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Fingerprint: welcome hint is unique. In the append-only
    // refactor scrollback isn't fed during overflow (cell-diff
    // visually shifts older rows off-screen instead of LF-scroll);
    // the invariant we still pin is "footer geometry changes
    // must not spuriously feed scrollback either".
    let hint = "to add a custom model";
    let count_hint = |vt: &crate::test_term::VirtualTerminal| {
        vt.scrollback_texts()
            .iter()
            .filter(|row| row.contains(hint))
            .count()
    };
    let baseline_hint = count_hint(&vterm);
    let sb_before = vterm.scrollback_len();

    // Footer height change: long buffer wraps the middle to 3
    // rows (text budget = 80 - 6 = 74 cols; 200 'x' → 3 rows).
    // The footer grows, body region shrinks. Cell-diff path
    // repaints — no LFs, no scrollback feed.
    let long: String = "x".repeat(200);
    r.render(UiLine::InputPrompt {
        buf: long.clone(),
        cursor_byte: long.len(),
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Hint count must not grow — anything > baseline is a
    // spurious re-feed during the footer transition.
    assert_eq!(
        count_hint(&vterm),
        baseline_hint,
        "footer growth duplicated welcome hint in scrollback \
             (was {}, now {}):\nscrollback:\n{}",
        baseline_hint,
        count_hint(&vterm),
        vterm.scrollback_texts().join("\n")
    );
    // Broader sanity: scrollback length must not grow during a
    // pure footer-geometry change.
    assert_eq!(
        vterm.scrollback_len(),
        sb_before,
        "footer growth pushed {} extra rows into scrollback; \
             repaint must use absolute positioning, not LF-scroll",
        vterm.scrollback_len() - sb_before
    );
}

/// Regression for user report: after `/quit`, the newest answer
/// rows that were still visible above the fixed footer vanished
/// from host-terminal history. They had never naturally scrolled
/// into native scrollback, and shutdown wiped the viewport.
#[test]
fn retained_shutdown_promotes_visible_body_tail_to_scrollback() {
    let (mut r, buf) = new_capturing(80, 12);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 12);
    let status = status_basic();

    r.render(UiLine::User("show config routes".into()));
    r.render(UiLine::CommandOutput(
        "GET /config\nPOST /config/reload\nvisible-bottom-answer\n".into(),
    ));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        !vterm
            .scrollback_texts()
            .iter()
            .any(|row| row.contains("visible-bottom-answer")),
        "baseline should keep the newest visible answer out of scrollback until shutdown"
    );

    r.shutdown();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        vterm
            .scrollback_texts()
            .iter()
            .any(|row| row.contains("visible-bottom-answer")),
        "shutdown must preserve the visible body tail in scrollback:\n{}",
        vterm.scrollback_texts().join("\n")
    );
}

/// Regression for user report: on first startup the welcome
/// banner rendered TWICE — once at the top of the viewport
/// (pushed into scrollback, no input box) and once at the bottom
/// above the input box. Root cause (historical, pre append-only
/// refactor): the DECSTBM resize path used `\x1b[2J` to wipe the
/// viewport before re-painting the body.
/// macOS Terminal.app and iTerm2 (and xterm with `cbScrollback`)
/// copy every non-blank visible row into scrollback when
/// processing ED — so the 6 welcome rows painted during the
/// initial body emit were promoted into scrollback the moment
/// the first InputPrompt render caused the footer to grow by
/// 1 row (status line appears → body_bottom shrinks by 1).
///
/// The repaint must never emit ED — per-row EL (`\x1b[K`) at
/// absolute positions is safe on every terminal and achieves
/// the same visible result without the scrollback side-channel.
#[test]
fn retained_first_startup_does_not_push_welcome_to_scrollback() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    // Model the terminal's ED-promotes-to-scrollback behaviour —
    // the specific mode the user's terminal is running under.
    vterm.set_ed_promotes_to_scrollback(true);

    // Minimal first-startup sequence: welcome then the first
    // InputPrompt. The InputPrompt carries a non-empty status
    // (model/cwd) so `current_footer_rows` grows from 4 (no
    // status) to 5, which trips the repaint branch.
    r.render(UiLine::Welcome {
        model: "z-ai/glm-5".into(),
        working_dir: "~/Documents/workspace/jeikcode".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Welcome fingerprint: `/provider` is unique to the welcome
    // hint row and is a single non-wrapping token, so it gives a
    // stable single-row marker even when the combined hint line
    // soft-wraps at narrower widths. Must appear exactly once in
    // the *visible* viewport and zero times in scrollback.
    let hint = "/provider";
    let visible_count = (0..24)
        .filter(|r| vterm.row_text(*r).contains(hint))
        .count();
    let sb_count = vterm
        .scrollback_texts()
        .iter()
        .filter(|row| row.contains(hint))
        .count();
    assert_eq!(
        visible_count,
        1,
        "welcome hint should be visible exactly once (got {}):\n{}",
        visible_count,
        vterm.dump()
    );
    assert_eq!(
        sb_count,
        0,
        "first-startup footer transition promoted welcome into \
             scrollback ({} copies); repaint must not emit ED:\n\
             scrollback:\n{}",
        sb_count,
        vterm.scrollback_texts().join("\n")
    );
}

/// Regression for user report: Shift+Enter in the input followed
/// by delete leaves an extra rule line on screen. Root cause:
/// Shift+Enter grows middle from 1 to 2 rows (body bottom -1);
/// delete shrinks it back (body bottom +1, a GROW transition).
/// In the new layout the OLD top-rule row lands on the new
/// spinner slot — which paint_footer writes as a blank row when
/// no spinner is active. `screen.invalidate()` zeroes prev_cells,
/// so cell diff sees blank→blank at that row and emits nothing;
/// the old rule glyphs persist on screen, stacked directly above
/// the new top rule.
///
/// Fix: repaint must explicitly erase every row in the union of
/// old and new footer regions before the cell diff runs — EL is
/// row-local so it doesn't leak content into scrollback.
#[test]
fn retained_middle_grow_then_shrink_leaves_no_ghost_rule() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();

    // State A: 1-row middle (baseline).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // State B: shift+enter — 2-row middle. Buf "\n" wraps to
    // 2 lines per `wrap_with_cursor`. Footer +1, body -1.
    r.render(UiLine::InputPrompt {
        buf: "\n".into(),
        cursor_byte: 1,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // State C: delete back to empty. Body grows 1 row. This is
    // the transition that exposes the ghost rule.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The input frame has exactly one top rule and one bot rule.
    // Each rule row is a full-width run of '─' (U+2500) with no
    // other glyphs. Count rows whose content is ONLY rule cells
    // — there must be exactly 2 after a clean grow+shrink. A
    // ghost from the old layout pushes this to 3.
    let rule_rows = (0..24)
        .filter(|r| {
            let txt = vterm.row_text(*r);
            let trimmed = txt.trim_end();
            !trimmed.is_empty() && trimmed.chars().all(|c| c == '\u{2500}')
        })
        .count();
    assert_eq!(
        rule_rows,
        2,
        "expected 2 rule rows (top + bot), got {} — grow \
             transition left a ghost:\n{}",
        rule_rows,
        vterm.dump()
    );
}

#[test]
fn batch_child_tool_names_use_tool_accent_color() {
    use crate::render::ToolGroupChild;
    let (mut r, buf) = new_capturing(100, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    r.render(UiLine::ToolGroupRender {
        batch_id: "batch-color".into(),
        header: "● Running 2 edit calls".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Edit(updateMirrors.ts) (+2 -2)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ Bash echo hi".into(),
            },
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let expected = role(r.caps, Role::ToolName);
    for (needle, name) in [("Edit(", "Edit"), ("Bash echo", "Bash")] {
        let row = (0..24)
            .find(|row| vterm.row_text(*row).contains(needle))
            .unwrap_or_else(|| panic!("missing child row {needle}:\n{}", vterm.dump()));
        let col = vterm.row_text(row).find(name).expect("name column");
        assert_eq!(
            vterm.cell_at(row, col).fg,
            expected,
            "{name} child tool name must use Role::ToolName blue: {}",
            vterm.dump()
        );
    }
    // Deferred Edit children settle through ToolGroupChildUpdate; keep the
    // accent-blue name after the in-place rewrite too.
    r.render(UiLine::ToolGroupChildUpdate {
        batch_id: "batch-color".into(),
        call_id: "c1".into(),
        new_text: "  └ Edit(updateMirrors.ts) (+3 -1)".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let row = (0..24)
        .find(|row| {
            vterm
                .row_text(*row)
                .contains("Edit(updateMirrors.ts) (+3 -1)")
        })
        .expect("updated edit child row");
    let col = vterm.row_text(row).find("Edit").expect("name column");
    assert_eq!(vterm.cell_at(row, col).fg, expected);
}

#[test]
fn tui_title_emits_active_marker_and_shutdown_clears_it() {
    let (mut r, buf) = new_capturing(80, 24);
    r.set_title("Demo session".into());
    let active = String::from_utf8_lossy(&buf.lock().unwrap().clone()).into_owned();
    assert!(
        active.contains("\x1b]0;Demo session\u{2063}\x07"),
        "active title must carry invisible TUI marker: {active:?}"
    );
    buf.lock().unwrap().clear();
    r.shutdown();
    let after = String::from_utf8_lossy(&buf.lock().unwrap().clone()).into_owned();
    assert!(
        after.contains("\x1b]0;Demo session\x07"),
        "shutdown must restore marker-free title: {after:?}"
    );
    assert!(!after.contains('\u{2063}'));
}

/// Live-group flow:
/// 1. ToolGroupRender pushes header + 3 child rows
/// 2. ToolGroupChildUpdate on the MIDDLE child rewrites that row
///    in place via CUP — peers (rows above/below) untouched.
///
/// Pinpoints CC-style "✓ trickles into existing row" behavior so
/// any future regression (e.g. accidental `push_body_row` for
/// child updates) gets caught.
#[test]
fn tool_group_render_then_child_update_in_place() {
    use crate::render::ToolGroupChild;
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "▸ Running 3 read calls in parallel".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  ↳ Read File foo.rs".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  ↳ Read File bar.rs".into(),
            },
            ToolGroupChild {
                call_id: "c3".into(),
                text: "  ↳ Read File baz.rs".into(),
            },
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump_before = vterm.dump();
    assert!(
        dump_before.contains("Running 3 read"),
        "header missing:\n{}",
        dump_before
    );
    assert!(dump_before.contains("Read File foo.rs"));
    assert!(dump_before.contains("Read File bar.rs"));
    assert!(dump_before.contains("Read File baz.rs"));
    // No ✓ yet — every child still shows its initial dispatched row.
    assert!(
        !dump_before.contains("✓"),
        "no checkmark expected pre-update:\n{}",
        dump_before
    );

    // In-place update of the middle child — CUPs to that row and
    // rewrites without pushing a new body row.
    r.render(UiLine::ToolGroupChildUpdate {
        batch_id: "b1".into(),
        call_id: "c2".into(),
        new_text: "  ↳ ✓ Read File bar.rs".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump_after = vterm.dump();
    assert!(
        dump_after.contains("✓ Read File bar.rs"),
        "✓ on bar.rs row missing after update:\n{}",
        dump_after
    );
    // Other two children untouched — exactly one ✓ in the dump.
    let check_count = dump_after.matches("✓").count();
    assert_eq!(
        check_count, 1,
        "expected exactly 1 ✓ (middle child only); got {}:\n{}",
        check_count, dump_after
    );
}

/// While a live spinner compacts the transient tail, a late child update
/// must still target its real tool row instead of overwriting the spinner.
/// The following reasoning header must keep the previous tool tail intact.
#[test]
fn tool_group_child_update_keeps_live_spinner_and_next_reasoning_layout() {
    use crate::render::ToolGroupChild;
    let width = 80u16;
    let height = 16u16;
    let (mut r, buf) = new_capturing(width, height);
    let mut vterm = crate::test_term::VirtualTerminal::new(width, height);
    let status = status_basic();

    for i in 0..20 {
        r.render(UiLine::AssistantText(format!("seed-{i:02}\n")));
    }
    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "● Running 3 tools in parallel".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Read(one.rs)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ Read(two.rs)".into(),
            },
            ToolGroupChild {
                call_id: "c3".into(),
                text: "  └ Read(three.rs)".into(),
            },
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(r.scrolled_off > 0, "setup must overflow the viewport");

    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "⠋",
        label: "Pondering".into(),
        status: status.clone(),
        menu: None,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        r.live_spinner_tail_compacted,
        "setup must paint the compacted transient spinner tail"
    );

    for (call_id, updated) in [
        ("c1", "  └ Read(one.rs) → 11 lines"),
        ("c2", "  └ Read(two.rs) → 12 lines"),
        ("c3", "  └ Read(three.rs) → 4 lines"),
    ] {
        r.render(UiLine::ToolGroupChildUpdate {
            batch_id: "b1".into(),
            call_id: call_id.into(),
            new_text: updated.into(),
        });
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let rows: Vec<String> = (0..height as usize).map(|i| vterm.row_text(i)).collect();
    assert!(
        rows.iter().any(|row| row.contains("Pondering")),
        "last child update must not overwrite the live spinner:\n{}",
        vterm.dump()
    );
    for updated in [
        "Read(one.rs) → 11 lines",
        "Read(two.rs) → 12 lines",
        "Read(three.rs) → 4 lines",
    ] {
        assert_eq!(
            rows.iter().filter(|row| row.contains(updated)).count(),
            1,
            "child result must appear exactly once (no duplicate render): {updated}\n{}",
            vterm.dump()
        );
    }

    r.render(UiLine::ReasoningHeader("next thought".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let rows: Vec<String> = (0..height as usize).map(|i| vterm.row_text(i)).collect();
    assert!(
        rows.iter()
            .any(|row| row.contains("Read(three.rs) → 4 lines")),
        "next reasoning row must not eat the previous tool tail:\n{}",
        vterm.dump()
    );
    assert!(
        rows.iter().any(|row| row.contains("next thought")),
        "new reasoning header must appear:\n{}",
        vterm.dump()
    );
    assert!(
        !rows.iter().any(|row| row.contains("Pondering")),
        "live spinner must clear before the reasoning row:\n{}",
        vterm.dump()
    );
}

/// Foreign body push between ToolGroupRender and ChildUpdate
/// freezes the group. Subsequent updates must no-op (rather than
/// CUP-rewrite some unrelated row that took the child's screen
/// position). Model still has the ToolResult — only the visual
/// ✓ light-up is dropped, which is the safe outcome.
#[test]
fn batch_edit_result_renders_stats_and_diff_block() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::ToolGroupRender {
        batch_id: "eb".into(),
        header: "● Editing 2 files in parallel".into(),
        children: Vec::new(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "Edit(one.rs)".into(),
        diff_stats: Some((7, 6)),
        expanded: false,
    });
    let diff = "@@ -1,2 +1,2 @@\n-old\n+new\n";
    r.render(UiLine::EditDiffBlock(
        crate::render::diff::parse_unified_diff(diff, 120),
    ));
    r.render(UiLine::ToolResult {
        success: true,
        summary: "Write(two.rs)".into(),
        diff_stats: Some((10, 8)),
        expanded: false,
    });
    r.render(UiLine::EditDiffBlock(
        crate::render::diff::parse_unified_diff(diff, 120),
    ));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    assert!(
        dump.contains("Edit(one.rs) (+7 -6)"),
        "edit stats row missing:\n{dump}"
    );
    assert!(
        dump.contains("Write(two.rs) (+10 -8)"),
        "write stats row missing:\n{dump}"
    );
    assert!(
        dump.contains("1 - old"),
        "diff removal row missing:\n{dump}"
    );
    assert!(
        dump.contains("1 + new"),
        "diff addition row missing:\n{dump}"
    );
}

#[test]
fn tool_group_freezes_after_unrelated_body_push() {
    use crate::render::ToolGroupChild;
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "▸ batch header".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  ↳ child one".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  ↳ child two".into(),
            },
        ],
    });
    // Foreign push — freezes the group.
    r.render(UiLine::CommandOutput("foreign output line".into()));
    // This update would have rewritten child1 in place, but the
    // group is now frozen → must be a no-op.
    r.render(UiLine::ToolGroupChildUpdate {
        batch_id: "b1".into(),
        call_id: "c1".into(),
        new_text: "  ↳ ✓ child one (should NOT appear)".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    assert!(
        dump.contains("foreign output line"),
        "foreign push should still show:\n{}",
        dump
    );
    assert!(
        !dump.contains("(should NOT appear)"),
        "frozen group must not apply child update; got:\n{}",
        dump
    );
    assert!(
        !dump.contains("✓ child one"),
        "no ✓ should appear on the child after freeze:\n{}",
        dump
    );
}

/// Parallel batch: bash children render as plain `  └ Bash <cmd>` (no `$`
/// prefix or magenta accent); non-bash children stay as `  └ Name(args)`.
#[test]
fn batch_bash_child_renders_plain() {
    use crate::render::ToolGroupChild;
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "● Running 2 tools in parallel".into(),
        children: vec![
            ToolGroupChild {
                call_id: "bash1".into(),
                // event_loop format for bash children: name + cmd (no `$`).
                text: "  \u{2514} Bash cd /tmp && ls".into(),
            },
            ToolGroupChild {
                call_id: "grep1".into(),
                text: "  \u{2514} Grep(foo)".into(),
            },
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    // Bash child shows `Bash cd /tmp` (name + cmd, no `$` prefix/accent).
    assert!(
        vterm.any_row(|row| row.contains("Bash cd /tmp")),
        "bash child must show `Bash cd /tmp`\ndump:\n{}",
        dump
    );
    assert!(
        !dump.contains('$'),
        "no `$` prefix expected\ndump:\n{}",
        dump
    );
    assert!(
        !dump.contains("Bash("),
        "bash child must NOT wrap in Bash(...):\n{}",
        dump
    );
    // Non-bash child unchanged.
    assert!(
        vterm.any_row(|row| row.contains("Grep(foo)")),
        "non-bash child must keep Name(args) format\ndump:\n{}",
        dump
    );
}

/// The todo panel is pinned at the TOP of the footer — it must render ABOVE
/// the input box (lower row index), not below it.
#[test]
fn todo_panel_renders_above_the_input_box() {
    use jeikcode_capabilities::tools::todo::TodoStatus;
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let mut status = status_basic();
    status.todo = Some(crate::render::TodoProgress {
        current: Some("wire it".into()),
        completed: 1,
        in_progress: 1,
        total: 3,
        items: vec![
            (TodoStatus::Completed, "done a".into()),
            (TodoStatus::InProgress, "wire it".into()),
            (TodoStatus::Pending, "later".into()),
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: "TYPEDHERE".into(),
        cursor_byte: 9,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let h = vterm.height() as usize;
    let row_of = |needle: &str| (0..h).find(|&i| vterm.row_text(i).contains(needle));
    let panel = row_of("Tasks").expect("panel header rendered");
    let input = row_of("TYPEDHERE").expect("input text rendered");
    assert!(
        panel < input,
        "todo panel must render ABOVE the input box (panel row {panel} vs input row {input})\n{}",
        vterm.dump()
    );
}

#[test]
fn short_transcript_starts_at_top_above_docked_composer() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::AssistantText("short reply\n".into()));
    r.render(UiLine::InputPrompt {
        buf: "hi".into(),
        cursor_byte: 2,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let grid = vterm.dump();
    let footer_top = 24usize.saturating_sub(r.current_footer_rows());
    assert!(
        vterm.row_text(0).contains("short reply"),
        "short body must start at the top of the screen:\n{grid}"
    );
    assert!(
        vterm.row_text(footer_top + 1).contains("❯ hi"),
        "composer must dock to the bottom:\n{grid}"
    );
    assert!(
        vterm.row_text(23).contains("~/project/jeikcode"),
        "status row must hug the bottom edge:\n{grid}"
    );
    for row in 1..footer_top {
        assert!(
            vterm.row_text(row).trim().is_empty(),
            "row {row} must be part of the blank space below the top-anchored body:\n{grid}"
        );
    }
}

#[test]
fn todo_and_background_tasks_render_side_by_side_when_wide() {
    use jeikcode_capabilities::tools::todo::TodoStatus;
    let _locale = crate::i18n::test_lock();
    crate::i18n::set_locale(crate::i18n::Locale::En);

    let mut status = status_basic();
    status.todo = Some(crate::render::TodoProgress {
        current: Some("wire it".into()),
        completed: 1,
        in_progress: 1,
        total: 3,
        items: vec![
            (TodoStatus::Completed, "done a".into()),
            (TodoStatus::InProgress, "wire it".into()),
            (TodoStatus::Pending, "later".into()),
        ],
    });
    status.tasks = Some(crate::render::TasksPanelView {
        promoted: 1,
        detached: 0,
        rows: vec![crate::render::TaskRowView {
            task_id: "job_a".into(),
            promoted: true,
            command: "sleep 240".into(),
            meta: "12s / 30m".into(),
            pty: false,
            input_owner: None,
            owner_epoch: 0,
        }],
    });

    fn render(w: u16, status: &StatusLine) -> (crate::test_term::VirtualTerminal, usize, usize) {
        let (mut r, buf) = new_capturing(w, 24);
        let mut vterm = crate::test_term::VirtualTerminal::new(w, 24);
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status: status.clone(),
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        (vterm, r.current_footer_rows(), r.last_painted_footer_rows)
    }

    let (wide, wide_rows, wide_painted) = render(120, &status);
    assert_eq!(wide_rows, wide_painted, "side-by-side height math mismatch");
    let grid = wide.dump();
    let header_row = (0..24usize)
        .find(|&row| {
            let text = wide.row_text(row);
            text.contains("Tasks (") && text.contains("Processes · foreground 1")
        })
        .unwrap_or_else(|| panic!("todo and processes headers must share one row:\n{grid}"));
    let header_text = wide.row_text(header_row);
    assert!(
        header_text.contains('│'),
        "side-by-side dock needs a column divider:\n{grid}"
    );
    assert!(
        header_text.find("Tasks (").unwrap() < header_text.find("Processes").unwrap(),
        "todo list must be the left column:\n{grid}"
    );

    // Narrow terminals fall back to the original stacked layout.
    let (narrow, narrow_rows, narrow_painted) = render(60, &status);
    assert_eq!(narrow_rows, narrow_painted, "stacked height math mismatch");
    let tasks_row = (0..24usize)
        .find(|&row| narrow.row_text(row).contains("Tasks ("))
        .expect("narrow todo header");
    let procs_row = (0..24usize)
        .find(|&row| narrow.row_text(row).contains("Processes · foreground 1"))
        .expect("narrow processes header");
    assert_ne!(
        tasks_row,
        procs_row,
        "narrow terminal must stack the panels:\n{}",
        narrow.dump()
    );
    assert!(
        wide_rows < narrow_rows,
        "side-by-side layout must save rows (wide={wide_rows}, narrow={narrow_rows})"
    );
}

#[test]
fn subtask_panel_renders_fixed_compact_rows_and_hides_todo_panel() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, buf) = new_capturing(100, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    let mut status = status_basic();
    status.todo = Some(crate::render::TodoProgress {
        current: Some("standing todo".into()),
        completed: 0,
        in_progress: 1,
        total: 1,
        items: vec![(
            jeikcode_capabilities::tools::todo::TodoStatus::InProgress,
            "standing todo".into(),
        )],
    });
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 1,
        total: 3,
        items: vec![
            SubtaskItem {
                label: "explore#1".into(),
                description: "inspect jeikcode".into(),
                model: "deepseek-v4-flash".into(),
                activity: "completed".into(),
                started_at: Some(std::time::Instant::now()),
                output_tokens: 900,
                status: SubtaskStatus::Completed,
            },
            SubtaskItem {
                label: "explore#2".into(),
                description: "inspect codex".into(),
                model: "deepseek-v4-flash".into(),
                activity: "reading files".into(),
                started_at: Some(std::time::Instant::now()),
                output_tokens: 420,
                status: SubtaskStatus::Running,
            },
            SubtaskItem {
                label: "explore#3".into(),
                description: "inspect opencode".into(),
                model: "deepseek-v4-flash".into(),
                activity: "thinking".into(),
                started_at: Some(std::time::Instant::now()),
                output_tokens: 210,
                status: SubtaskStatus::Running,
            },
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: vec![],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let grid = vterm.dump();
    assert!(grid.contains("Subtasks · 1/3 finished · 2 running · 0 pending"));
    assert!(grid.contains("explore#2"));
    assert!(grid.contains("\u{25cf} explore#2"));
    assert!(grid.contains("explore#2 · deepseek-v4-flash · inspect codex"));
    assert!(grid.contains("reading files"));
    assert!(grid.contains("↑ 420 tokens"));
    assert!(!grid.contains("explore#1"));
    assert!(!grid.contains("standing todo"));
    assert_eq!(
        r.current_footer_rows(),
        r.last_painted_footer_rows,
        "subtask footer height math must mirror the painted rows"
    );
    let subtask_header = (0..vterm.height() as usize)
        .find(|&row| vterm.row_text(row).contains("Subtasks"))
        .expect("subtask header rendered");
    assert!(
        subtask_header > 0 && vterm.row_text(subtask_header - 1).trim().is_empty(),
        "subtask panel must leave one blank row below the conversation:\n{}",
        vterm.dump()
    );
}

#[test]
fn subtask_progress_metadata_never_exceeds_narrow_width() {
    for width in 0..32 {
        let rendered = super::format_subtask_progress(
            "已定位命令注册入口，正在核对补全与权限机制",
            "18s",
            12_345,
            width,
        );
        assert!(
            crate::width::display_width(&rendered) <= width,
            "width={width}, rendered={rendered:?}"
        );
    }
    let full = super::format_subtask_progress("正在分析", "18s", 384, 80);
    assert!(full.contains("18s"));
    assert!(full.contains("\u{2191} 384 tokens"));
}

#[test]
fn every_subtask_panel_row_is_clamped_to_rule_width() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (r, _buf) = new_capturing(100, 24);
    let progress = SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 5,
        items: (1..=5)
            .map(|n| SubtaskItem {
                label: format!("explore#{n}"),
                description: "验证一个非常长的 CLI 命令注册与补全机制".into(),
                model: "deepseek-v4-flash".into(),
                activity: "已定位命令注册入口，正在核对补全与权限机制".into(),
                started_at: Some(std::time::Instant::now()),
                output_tokens: 12_345,
                status: SubtaskStatus::Running,
            })
            .collect(),
    };

    for width in 0..40 {
        let rows = r.build_subtask_rows(&progress, width);
        assert!(rows.len() <= MAX_SUBTASK_PANEL_ROWS);
        assert!(
            rows.iter().all(|row| row.len() <= width),
            "width={width}, row widths={:?}",
            rows.iter().map(Vec::len).collect::<Vec<_>>()
        );
        assert!(
            rows.iter()
                .all(|row| !row.last().is_some_and(|cell| cell.width > 1)),
            "width={width}: wide glyph split at right edge"
        );
    }
}

#[test]
fn subtask_panel_prioritizes_live_rows_and_truthfully_aggregates_hidden_rows() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, buf) = new_capturing(100, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    let mut status = status_basic();
    let item = |label: &str, state| SubtaskItem {
        label: label.into(),
        description: format!("inspect {label}"),
        model: "deepseek-v4-flash".into(),
        activity: String::new(),
        started_at: Some(std::time::Instant::now()),
        output_tokens: 0,
        status: state,
    };
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 4,
        total: 8,
        items: vec![
            item("done#1", SubtaskStatus::Completed),
            item("done#2", SubtaskStatus::Completed),
            item("done#3", SubtaskStatus::Completed),
            item("done#4", SubtaskStatus::Completed),
            item("pending#1", SubtaskStatus::Pending),
            item("pending#2", SubtaskStatus::Pending),
            item("running#1", SubtaskStatus::Running),
            item("failed#1", SubtaskStatus::Failed),
        ],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: vec![],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let grid = vterm.dump();
    assert!(grid.contains("running#1"));
    assert!(!grid.contains("failed#1"));
    assert!(grid.contains("5/8 finished · 1 running · 2 pending"));
    assert!(grid.contains("2 pending · 1 failed"));
}

#[test]
fn subtask_panel_uses_six_rows_for_three_running_and_terminal_summary() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (r, _buf) = new_capturing(120, 24);
    let item = |label: &str, state| SubtaskItem {
        label: label.into(),
        description: format!("inspect {label}"),
        model: "GLM-5.2".into(),
        activity: "正在分析结果".into(),
        started_at: Some(std::time::Instant::now()),
        output_tokens: 128,
        status: state,
    };
    let progress = SubtaskProgress {
        call_id: "call-task".into(),
        completed: 2,
        total: 7,
        items: vec![
            item("done#1", SubtaskStatus::Completed),
            item("done#2", SubtaskStatus::Completed),
            item("failed#1", SubtaskStatus::Failed),
            item("explore#4", SubtaskStatus::Running),
            item("explore#5", SubtaskStatus::Running),
            item("explore#6", SubtaskStatus::Running),
            item("pending#1", SubtaskStatus::Pending),
        ],
    };

    let rows = r.build_subtask_rows(&progress, 120);
    let text = rows
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
        .collect::<Vec<_>>();

    assert_eq!(text.len(), MAX_SUBTASK_PANEL_ROWS);
    assert!(text[0].trim().is_empty());
    assert!(text[1].contains("3/7 finished · 3 running · 1 pending"));
    assert!(text.iter().any(|line| line.contains("explore#4")));
    assert!(text.iter().any(|line| line.contains("explore#5")));
    assert!(text.iter().any(|line| line.contains("explore#6")));
    assert!(text[5].contains("1 pending · 1 failed"));
    assert!(text.iter().all(|line| !line.contains("failed#1")));
    assert!(text.iter().all(|line| !line.contains("pending#1")));
}

#[test]
fn subtask_panel_expands_the_only_pending_task() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (r, _buf) = new_capturing(120, 24);
    let item = |label: &str, state| SubtaskItem {
        label: label.into(),
        description: format!("inspect {label}"),
        model: "GLM-5.2".into(),
        activity: "working".into(),
        started_at: Some(std::time::Instant::now()),
        output_tokens: 128,
        status: state,
    };
    let progress = SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 4,
        items: vec![
            item("explore#1", SubtaskStatus::Running),
            item("explore#2", SubtaskStatus::Running),
            item("explore#3", SubtaskStatus::Running),
            item("explore#4", SubtaskStatus::Pending),
        ],
    };

    let text = r
        .build_subtask_rows(&progress, 120)
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
        .collect::<Vec<_>>();

    assert_eq!(text.len(), MAX_SUBTASK_PANEL_ROWS);
    assert!(text[0].trim().is_empty());
    assert!(text[5].contains("explore#4 · GLM-5.2 · inspect explore#4 · pending"));
    assert!(!text[5].contains("1 pending"));
}

#[test]
fn subtask_panel_respects_short_screen_footer_budget() {
    use crate::render::{GoalStatus, SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, buf) = new_capturing(80, 8);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 8);
    let mut status = status_basic();
    status.goal = Some(GoalStatus {
        condition: "finish the audit".into(),
        round: 2,
        elapsed_secs: 12,
        phase: jeikcode_coding::GoalPhase::Pursuing,
    });
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 3,
        items: (1..=3)
            .map(|n| SubtaskItem {
                label: format!("explore#{n}"),
                description: format!("inspect area {n}"),
                model: "deepseek-v4-flash".into(),
                activity: "thinking".into(),
                started_at: Some(std::time::Instant::now()),
                output_tokens: 0,
                status: SubtaskStatus::Running,
            })
            .collect(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: vec![],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        r.current_footer_rows() <= 8,
        "footer must fit the physical screen"
    );
    assert_eq!(r.current_footer_rows(), r.last_painted_footer_rows);
    assert!(vterm
        .dump()
        .contains("Subtasks · 0/3 finished · 3 running · 0 pending"));
}

#[test]
fn subtask_panel_two_row_budget_matches_the_rows_actually_painted() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, _buf) = new_capturing(80, 7);
    r.status = status_basic();
    let progress = SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 1,
        items: vec![SubtaskItem {
            label: "pending#1".into(),
            description: "wait for a slot".into(),
            model: "GLM-5.2".into(),
            activity: String::new(),
            started_at: None,
            output_tokens: 0,
            status: SubtaskStatus::Pending,
        }],
    };

    assert_eq!(r.subtask_panel_cap(), 2, "exercise the exact edge case");
    let rows = r.build_subtask_rows(&progress, 80);
    assert_eq!(rows.len(), 2, "spacer + header fit; summary must fold");
    assert_eq!(
        r.subtask_panel_row_count(&progress),
        rows.len(),
        "footer reservation must equal the rows that will be painted"
    );
}

#[test]
fn subtask_panel_uses_zero_rows_when_no_footer_budget_remains() {
    use crate::render::{GoalStatus, SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, _buf) = new_capturing(80, 5);
    let mut status = status_basic();
    status.goal = Some(GoalStatus {
        condition: "finish".into(),
        round: 1,
        elapsed_secs: 1,
        phase: jeikcode_coding::GoalPhase::Pursuing,
    });
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 1,
        items: vec![SubtaskItem {
            label: "explore#1".into(),
            description: "inspect".into(),
            model: "deepseek-v4-flash".into(),
            activity: "thinking".into(),
            started_at: Some(std::time::Instant::now()),
            output_tokens: 0,
            status: SubtaskStatus::Running,
        }],
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: vec![],
    });
    r.flush_deferred();

    assert!(r.current_footer_rows() <= 5);
    assert_eq!(r.current_footer_rows(), r.last_painted_footer_rows);
}

#[test]
fn subtask_panel_replaces_generic_body_spinner() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, buf) = new_capturing(100, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    let mut status = status_basic();
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 1,
        items: vec![SubtaskItem {
            label: "explore#1".into(),
            description: "inspect jeikcode".into(),
            model: "deepseek-v4-flash".into(),
            activity: "thinking".into(),
            started_at: Some(std::time::Instant::now()),
            output_tokens: 0,
            status: SubtaskStatus::Running,
        }],
    });
    r.render(UiLine::StreamingBox {
        buf: String::new(),
        cursor_byte: 0,
        frame: "\u{25d0}".into(),
        label: "Thinking\u{2026} (2s)".into(),
        status,
        menu: None,
        attachments: vec![],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let grid = vterm.dump();
    assert!(grid.contains("Subtasks · 0/1 finished · 1 running · 0 pending"));
    assert!(!grid.contains("Thinking"));
    assert!(!r.live_spinner_active);
}

#[test]
fn approval_panel_temporarily_hides_subtask_panel() {
    use crate::render::{SubtaskItem, SubtaskProgress, SubtaskStatus};

    let (mut r, buf) = new_capturing(100, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 24);
    let mut status = status_basic();
    status.subtasks = Some(SubtaskProgress {
        call_id: "call-task".into(),
        completed: 0,
        total: 1,
        items: vec![SubtaskItem {
            label: "worker#1".into(),
            description: "edit scoped files".into(),
            model: "deepseek-v4-flash".into(),
            activity: "waiting".into(),
            started_at: Some(std::time::Instant::now()),
            output_tokens: 0,
            status: SubtaskStatus::Running,
        }],
    });
    status.approval = Some(crate::render::ApprovalPanelView {
        tool: "Task".into(),
        detail: "worker scope".into(),
        options: vec!["Allow".into(), "Deny".into()],
        selected: 0,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: vec![],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let grid = vterm.dump();
    assert!(grid.contains("Allow"));
    assert!(!grid.contains("Subtasks"));
    assert_eq!(r.current_footer_rows(), r.last_painted_footer_rows);
}

#[test]
fn approval_panel_renders_selectable_options() {
    let (mut r, buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let mut status = status_basic();
    status.approval = Some(crate::render::ApprovalPanelView {
        tool: "Bash".into(),
        detail: "rm -rf build/".into(),
        options: vec![
            "Allow once".into(),
            "Always allow Bash".into(),
            "Deny".into(),
        ],
        selected: 0,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();
    // Compact panel: only the selectable options (no header/detail/hint row).
    assert!(
        vterm.any_row(|r| r.contains("Allow once")),
        "allow once row\n{dump}"
    );
    assert!(
        vterm.any_row(|r| r.contains("Always allow Bash")),
        "always row (carries tool name)\n{dump}"
    );
    assert!(vterm.any_row(|r| r.contains("Deny")), "deny row\n{dump}");
    assert!(
        vterm.any_row(|r| r.contains("▸") && r.contains("Allow once")),
        "selected marker on option 0\n{dump}"
    );
    // The command detail IS now displayed in the panel header.
    assert!(
        vterm.any_row(|r| r.contains("rm -rf build/")),
        "detail must be in the panel header\n{dump}"
    );
    // Panel renders BELOW the input box (chevron ❯).
    let h = vterm.height() as usize;
    let row_of = |n: &str| (0..h).find(|&i| vterm.row_text(i).contains(n));
    assert!(
        row_of("Allow once") > row_of("❯"),
        "panel below input\n{dump}"
    );
}

// request_user_input panel: the question header + a mode-specific body
// render, in the same modal slot as approval (replacing the input box).
#[test]
fn user_input_panel_renders_all_three_modes() {
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;

    // Single: numbered list with per-item descriptions, cursor row has the
    // ❯ marker, "Other" appended as the last numbered option.
    {
        let (mut r, buf) = new_capturing(80, 24);
        r.caps.colors = true;
        let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
        let mut status = status_basic();
        let view = crate::render::UserInputPanelView {
            header: "Library".into(),
            question: "Which library?".into(),
            mode: UserInputMode::Single,
            options: vec![
                ("date-fns".into(), Some("Tree-shakeable".into())),
                ("Day.js".into(), None),
            ],
            cursor: 0,
            checked: vec![false, false, false],
            text: String::new(),
            custom_text: String::new(),
            custom: true,
            scroll_offset: 0,
            batch: None,
        };
        // Row count: header + blank + question + blank
        //   + opt1 label + opt1 desc + opt2 label (no desc)
        //   + custom inline row (1 line) + blank + hint.
        assert_eq!(r.build_user_input_rows(&view, 78, 80).len(), 4 + 3 + 1 + 2);
        status.user_input = Some(view);
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status,
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        let dump = vterm.dump();
        assert!(
            vterm.any_row(|r| r.contains("Library")),
            "header chip\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("Which library?")),
            "question\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("1. date-fns")),
            "numbered option 1\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("Tree-shakeable")),
            "description line rendered\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("2. Day.js")),
            "numbered option 2\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("\u{276f}") && r.contains("date-fns")),
            "cursor marker on option 1\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("3.") && r.contains("输")),
            "custom-answer row: number + faint placeholder (输入自己的答案…)\n{dump}"
        );
        assert!(
            !vterm.any_row(|r| r.contains("Other") || r.contains("Type a custom answer")),
            "no redundant 'Other' label/subtitle\n{dump}"
        );
        // Single mode must NOT render a checkbox.
        assert!(
            !vterm.any_row(|r| r.contains("[x]") || r.contains("[ ]")),
            "single must NOT render checkboxes\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("1-3 select")),
            "single hint\n{dump}"
        );
    }

    // Multiple: checkbox prefixes reflect the `checked` flags; "Other" row
    // shows the typed buffer.
    {
        let (mut r, buf) = new_capturing(80, 24);
        r.caps.colors = true;
        let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
        let mut status = status_basic();
        let view = crate::render::UserInputPanelView {
            header: "Features".into(),
            question: "Which features?".into(),
            mode: UserInputMode::Multiple,
            options: vec![
                ("Streaming".into(), Some("Token-by-token".into())),
                ("Tool use".into(), None),
            ],
            // checked has length options.len()+1 (Other slot last); Other checked.
            cursor: 0,
            checked: vec![true, false, true],
            text: String::new(),
            custom_text: "Zig".into(),
            custom: true,
            scroll_offset: 0,
            batch: None,
        };
        assert_eq!(r.build_user_input_rows(&view, 78, 80).len(), 12);
        status.user_input = Some(view);
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status,
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        let dump = vterm.dump();
        assert!(
            vterm.any_row(|r| r.contains("[x] 1. Streaming")),
            "Streaming checked\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("Token-by-token")),
            "description rendered\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("[ ] 2. Tool use")),
            "Tool use unchecked\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("[x] 3. Zig")),
            "custom-answer row: checkbox + number + typed text (no 'Other' word)\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("Zig")),
            "custom text shown\n{dump}"
        );
        // Multiple: Submit row after Other (unicode ✔ 提交).
        assert!(
            vterm.any_row(|r| r.contains("\u{2714}") || r.contains("Submit")),
            "Submit row must be rendered\n{dump}"
        );
        // Multiple hint no longer says "1-N toggle … Enter confirm" — it says Submit row confirms.
        assert!(
            vterm.any_row(|r| r.contains("Space toggle")),
            "multiple hint Space toggle\n{dump}"
        );
    }

    // Text: a `> {buffer}` input row shows the typed answer.
    {
        let (mut r, buf) = new_capturing(80, 24);
        r.caps.colors = true;
        let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
        let mut status = status_basic();
        let view = crate::render::UserInputPanelView {
            header: "Name".into(),
            question: "Project name?".into(),
            mode: UserInputMode::Text,
            options: vec![],
            cursor: 0,
            checked: vec![],
            text: "jeikcode".into(),
            custom_text: String::new(),
            custom: true,
            scroll_offset: 0,
            batch: None,
        };
        // header + blank + question + blank + input + hint = 6.
        assert_eq!(r.build_user_input_rows(&view, 78, 80).len(), 6);
        status.user_input = Some(view);
        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status,
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        let dump = vterm.dump();
        assert!(
            vterm.any_row(|r| r.contains("Project name?")),
            "question header\n{dump}"
        );
        assert!(
            vterm.any_row(|r| r.contains("> jeikcode")),
            "text input row\n{dump}"
        );
    }
}

#[test]
fn custom_answer_cursor_renders_before_the_placeholder() {
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;

    // When the empty custom-answer row is on the cursor, the caret ▏ must sit
    // at the FRONT (where typing begins), with the placeholder trailing as a
    // hint — not after the placeholder text.
    let (mut r, buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let mut status = status_basic();
    let view = crate::render::UserInputPanelView {
        header: "Library".into(),
        question: "Which?".into(),
        mode: UserInputMode::Single,
        options: vec![("date-fns".into(), None), ("Day.js".into(), None)],
        cursor: 2, // the custom-answer row (after the 2 options)
        checked: vec![false, false, false],
        text: String::new(),
        custom_text: String::new(), // empty → placeholder shown
        custom: true,
        scroll_offset: 0,
        batch: None,
    };
    status.user_input = Some(view);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();

    let row = (0..24)
        .map(|y| vterm.row_text(y))
        .find(|s| s.contains('输'))
        .unwrap_or_else(|| panic!("custom-answer row not found\n{dump}"));
    let caret = row
        .find('\u{258f}')
        .unwrap_or_else(|| panic!("caret ▏ not rendered\nrow={row:?}\n{dump}"));
    let placeholder = row.find('输').expect("placeholder present");
    assert!(
        caret < placeholder,
        "caret ▏ must render BEFORE the placeholder (输入自己的答案…)\nrow={row:?}\n{dump}"
    );
}

#[test]
fn long_user_input_wraps_and_short_terminals_follow_cursor() {
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;
    let (r, _buf) = new_capturing(42, 12);
    let view = crate::render::UserInputPanelView {
            header: "Versioning scope".into(),
            question: "Which versioning strategy should business users choose without touching git directly?".into(),
            mode: UserInputMode::Single,
            options: vec![
                ("Per-workspace git repository with an intentionally long label".into(),
                 Some("Wrap git commands behind a Python API so business users never invoke git directly.".into())),
                ("Python snapshot archive with complete release history".into(),
                 Some("Copy workspace state into a versioned archive for every release and draft checkpoint.".into())),
                ("Change log plus content hash manifest".into(),
                 Some("Record every modification without taking full-file snapshots.".into())),
            ],
            cursor: 1,
            checked: vec![false; 4],
            text: String::new(),
            custom_text: String::new(),
            custom: true,
            scroll_offset: 0,
            batch: None,
        };

    let full = r.build_user_input_rows(&view, 40, 42);
    let full_dump = full
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(full.len() > 11);
    assert!(
        full_dump.contains("directly?")
            && full_dump.contains("intentionally long label")
            && full_dump.contains("draft checkpoint.")
            && full_dump.contains("taking full-file snapshots."),
        "wrapped text lost its tail:\n{full_dump}"
    );

    let fitted = r.build_user_input_panel_view(&view, 40, 42, 12);
    let dump = fitted
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(fitted.len() <= 11);
    assert!(
        dump.contains("Python snapshot"),
        "cursor option missing:\n{dump}"
    );
    assert!(
        dump.contains("hidden lines"),
        "overflow was silently clipped:\n{dump}"
    );

    let mut scrollable = view.clone();
    scrollable.options[1].1 = Some(
        (1..=30)
            .map(|i| format!("detail-{i:02}"))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let dump_rows = |rows: &[Vec<Cell>]| {
        rows.iter()
            .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let before = r.build_user_input_panel_view(&scrollable, 40, 42, 12);
    scrollable.scroll_offset = 5;
    let after = r.build_user_input_panel_view(&scrollable, 40, 42, 12);
    assert_ne!(dump_rows(&before), dump_rows(&after));
    assert!(
        dump_rows(&after).contains("detail-20"),
        "PageDown did not expose later continuation lines:\n{}",
        dump_rows(&after)
    );

    for height in 0usize..=4 {
        let tiny = r.build_user_input_panel_view(&view, 40, 42, height);
        assert!(tiny.len() <= height.saturating_sub(1));
        if height >= 2 {
            assert!(
                dump_rows(&tiny).contains("Python snapshot"),
                "height {height} lost the active option:\n{}",
                dump_rows(&tiny)
            );
        }
    }
}

#[test]
fn user_input_batch_navigator_and_parity() {
    use crate::render::{UserInputBatchMeta, UserInputPanelView};
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;
    let (r, _buf) = new_capturing(80, 24);

    let base = |batch| UserInputPanelView {
        header: "Auth".into(),
        question: "Which auth?".into(),
        mode: UserInputMode::Single,
        options: vec![("OAuth".into(), None), ("Token".into(), None)],
        cursor: 0,
        checked: vec![false, false, false],
        text: String::new(),
        custom_text: String::new(),
        custom: true,
        scroll_offset: 0,
        batch,
    };

    // N==1 parity: batch None and batch Some(total=1) both equal the single renderer.
    let single = base(None);
    let single_rows = r.build_user_input_rows(&single, 78, 80).len();
    assert_eq!(r.user_input_panel_view_row_count(&single), single_rows);
    let one = base(Some(UserInputBatchMeta {
        total: 1,
        index: 1,
        answered: vec![false],
        on_submit: false,
    }));
    assert_eq!(
        r.build_user_input_panel_view(&one, 78, 80, 24).len(),
        single_rows,
        "total==1 delegates to the single renderer"
    );

    // N==2 on a question: navigator + blank + single rows + tab hint.
    let q = base(Some(UserInputBatchMeta {
        total: 2,
        index: 1,
        answered: vec![false, false],
        on_submit: false,
    }));
    let q_rows = r.build_user_input_panel_view(&q, 78, 80, 24);
    assert_eq!(
        q_rows.len(),
        r.user_input_panel_view_row_count(&q),
        "row_count invariant (question)"
    );
    // nav + blank + (single rows minus its own hint) + one batch hint = single + 2.
    assert_eq!(q_rows.len(), single_rows + 2);

    // Submit stop: exactly 5 rows (nav + blank + submit + blank + hint).
    let sub = base(Some(UserInputBatchMeta {
        total: 2,
        index: 2,
        answered: vec![true, false],
        on_submit: true,
    }));
    let sub_rows = r.build_user_input_panel_view(&sub, 78, 80, 24);
    assert_eq!(
        sub_rows.len(),
        r.user_input_panel_view_row_count(&sub),
        "row_count invariant (submit)"
    );
    assert_eq!(sub_rows.len(), 5);
    let tiny_submit = r.build_user_input_panel_view(&sub, 78, 80, 3);
    let tiny_dump = tiny_submit
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    let compact_dump = tiny_dump.replace(' ', "");
    assert!(
        compact_dump.contains("提交全部") || tiny_dump.contains("Submit all"),
        "tiny batch viewport lost its active submit row:\n{tiny_dump}"
    );
}

/// Round-cap checkpoint: `round_cap_view` produces a Single-mode
/// `UserInputPanelView` with the correct header, question, and two options.
#[test]
fn round_cap_view_renders_header_and_two_options() {
    // cap=400 (after one continuation) but base=200 (the re-arm step): the
    // question shows the grown cap, the "continue" description must show base.
    let view = crate::render::round_cap_view(400, 200, 0, "2h0m0s · 305.00K tokens");
    assert_eq!(view.header, "轮次上限");
    assert!(
        view.question.contains("已运行 400 轮"),
        "question should contain '已运行 400 轮', got: {}",
        view.question
    );
    assert_eq!(view.options.len(), 2);
    assert_eq!(view.options[0].0, "继续");
    assert_eq!(
        view.options[0].1.as_deref(),
        Some("再跑 200 轮后重新确认"),
        "continue description must use base (200), not cap (400)"
    );
    assert_eq!(view.options[1].0, "停止");
}

/// Step 1: option rows carry `1. ` / `2. ` / `3. ` numeric prefixes, the
/// selected row (`selected=0`) spans the full terminal width with reverse
/// highlight, and a hint row appears after the last option.
///
/// `approval_panel_row_count` must equal `options.len() + 2` (header + hint rows).
#[test]
fn approval_panel_numbered_prefixes_fullwidth_hint() {
    let _locale = crate::i18n::test_lock();
    crate::i18n::set_locale(crate::i18n::Locale::En);
    const W: u16 = 80;
    let (mut r, buf) = new_capturing(W, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(W, 24);

    let mut status = status_basic();
    let panel = crate::render::ApprovalPanelView {
        tool: "Bash".into(),
        detail: "echo hi".into(),
        options: vec![
            "Allow once".into(),
            "Always allow Bash".into(),
            "Deny".into(),
        ],
        selected: 0,
    };
    status.approval = Some(panel.clone());
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();

    // 1. Numbered prefixes appear.
    assert!(
        vterm.any_row(|r| r.contains("1. ")),
        "option 0 prefix '1. '\n{dump}"
    );
    assert!(
        vterm.any_row(|r| r.contains("2. ")),
        "option 1 prefix '2. '\n{dump}"
    );
    assert!(
        vterm.any_row(|r| r.contains("3. ")),
        "option 2 prefix '3. '\n{dump}"
    );

    // 2. Selected row (option 0 / Allow once) spans full terminal width with
    //    reverse highlight. Find the row, then check every cell is reverse.
    let h = vterm.height() as usize;
    let selected_row = (0..h)
        .find(|&i| vterm.row_text(i).contains("1. ") && vterm.row_text(i).contains("Allow once"))
        .expect("selected row with '1. Allow once' not found");
    for col in 0..W as usize {
        let cell = vterm.cell_at(selected_row, col);
        assert!(
            cell.reverse,
            "selected row col {col} must be reverse-highlighted (full-width)\n{dump}"
        );
    }

    // 3. Hint row present somewhere below the options.
    // The hint contains "select" (en locale) or "选择" (zh) or ASCII-downgraded equivalent.
    let hint_present =
        vterm.any_row(|r| r.contains("select") || r.contains("选择") || r.contains("Enter"));
    assert!(
        hint_present,
        "hint row with keyboard hint text not found\n{dump}"
    );

    // 4. Header row names what is being approved.
    assert!(
        vterm.any_row(|r| r.contains("Allow Bash(echo hi)")),
        "approval header 'Allow Bash(echo hi)?' not found\n{dump}"
    );

    // 5. approval_panel_row_count == 1 header + options + 1 hint.
    assert_eq!(
        r.approval_panel_row_count(&panel),
        panel.options.len() + 2,
        "row count must be header + options + hint"
    );
}

/// Step 1 digit keys: `accel_index` falls back for y/a/n; digit routing is
/// tested via the pure `ApprovalPanel.accel_index` + index-based resolution
/// in `handle_approval_key`. This test confirms the option ordering contract
/// so digit→index mapping is meaningful.
#[test]
fn approval_panel_option_order_for_digit_keys() {
    use crate::state::{ApprovalKind, ApprovalOption, ApprovalPanel};
    let p = ApprovalPanel {
        tool: "bash".into(),
        detail: "cmd".into(),
        options: vec![
            ApprovalOption {
                label: "Allow once".into(),
                kind: ApprovalKind::AllowOnce,
                accel: 'y',
            },
            ApprovalOption {
                label: "Always allow bash".into(),
                kind: ApprovalKind::AlwaysAllow,
                accel: 'a',
            },
            ApprovalOption {
                label: "Deny".into(),
                kind: ApprovalKind::Deny,
                accel: 'n',
            },
        ],
        selected: 0,
        cache_key: String::new(),
    };
    // Digit routing: index = (c as usize) - ('1' as usize).
    // '1' → idx 0 → AllowOnce
    assert_eq!(
        p.options
            .get(('1' as usize) - ('1' as usize))
            .map(|o| o.kind),
        Some(ApprovalKind::AllowOnce)
    );
    // '2' → idx 1 → AlwaysAllow
    assert_eq!(
        p.options
            .get(('2' as usize) - ('1' as usize))
            .map(|o| o.kind),
        Some(ApprovalKind::AlwaysAllow)
    );
    // '3' → idx 2 → Deny
    assert_eq!(
        p.options
            .get(('3' as usize) - ('1' as usize))
            .map(|o| o.kind),
        Some(ApprovalKind::Deny)
    );
    // '9' → idx 8 → out of bounds → None (no panic)
    assert_eq!(
        p.options
            .get(('9' as usize) - ('1' as usize))
            .map(|o| o.kind),
        None
    );
    // Letter accelerator still works (y/a/n).
    assert_eq!(
        p.accel_index('y')
            .and_then(|i| p.options.get(i).map(|o| o.kind)),
        Some(ApprovalKind::AllowOnce)
    );
    assert_eq!(
        p.accel_index('a')
            .and_then(|i| p.options.get(i).map(|o| o.kind)),
        Some(ApprovalKind::AlwaysAllow)
    );
    assert_eq!(
        p.accel_index('n')
            .and_then(|i| p.options.get(i).map(|o| o.kind)),
        Some(ApprovalKind::Deny)
    );
}

/// `attachments` from `UiLine::InputPrompt` paints a `└ [Image #N]`
/// preview row between the bot_rule and the menu — same string the
/// post-submit body echoes via `UiLine::ImageAttachment`. This is
/// the only visual signal users have pre-submit that a paste
/// actually attached an image (vs `[Image #N]` that they typed as
/// literal text).
#[test]
fn input_prompt_attachments_render_preview_rows() {
    let (mut r, buf) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: "see [Image #3] please".into(),
        cursor_byte: 21,
        menu: None,
        status: status_basic(),
        attachments: vec![3],
    });
    r.flush_deferred();
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();
    assert!(
        dump.contains("└ [Image #3]"),
        "preview row must render the muted `└ [Image #N]` echo string; got:\n{}",
        dump
    );
}

/// Empty `attachments` keeps the footer at its prior height — no
/// blank preview row, no off-by-one in `current_footer_rows()`.
/// Regression guard: an earlier draft would have incremented the
/// row count even when the vec was empty, pushing the input box
/// up by one row whenever `attachments` was wired through.
#[test]
fn input_prompt_no_attachments_keeps_footer_height() {
    let (mut r, _) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: "before".into(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    let baseline = r.current_footer_rows();
    r.render(UiLine::InputPrompt {
        buf: "no images here".into(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    assert_eq!(
        r.current_footer_rows(),
        baseline,
        "empty attachments must not change footer height"
    );
}

/// Footer height grows by exactly one row per attachment, so the
/// body anchor (computed from `current_footer_rows()`) tracks the
/// preview rows. Without this, a user with two attachments would
/// see the topmost body row clipped under the input box.
#[test]
fn input_prompt_each_attachment_adds_one_row() {
    let (mut r, _) = new_capturing(80, 24);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    let baseline = r.current_footer_rows();
    r.render(UiLine::InputPrompt {
        buf: "[Image #1] [Image #2]".into(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: vec![1, 2],
    });
    assert_eq!(
        r.current_footer_rows(),
        baseline + 2,
        "two attachments must add exactly two preview rows"
    );
}

/// A full viewport used to lose the user row when the event loop emitted
/// `User` first and `ImageAttachment` second: `User` committed a spacer,
/// the attachment popped it only from memory, and the already-emitted LF
/// could not be undone. The grouped variant emits no temporary row.
#[test]
fn user_with_attachment_stays_visible_when_body_is_full() {
    let w = 80;
    let h = 12;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap = h as usize - r.current_footer_rows();
    for i in 0..cap {
        r.render(UiLine::CommandOutput(format!("filler-{i}")));
    }
    r.render(UiLine::UserWithAttachments {
        text: "[Image #1]你好".into(),
        attachments: vec![1],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let visible = vterm.dump();
    assert!(
        visible.contains("❯ [Image #1]") && visible.contains('你') && visible.contains('好'),
        "user text must remain visible beside its attachment:\n{visible}"
    );
    assert!(
        visible.contains("└ [Image #1]"),
        "attachment echo must remain visible below user text:\n{visible}"
    );
}

/// Regression: SGR (`\x1b[31m…\x1b[39m`) embedded in a
/// `UiLine::CommandOutput` payload — emitted by the `/codingplan`
/// SetupReport for locked-model rows — must reach the cell grid
/// as a `CellStyle::fg = Some(DarkRed)` span rather than landing
/// as literal `^[[31m` characters. Without the SGR-aware
/// CommandOutput path in retained-mode, locked rows render
/// without the colour cue, defeating the visual signal the user
/// asked for.
#[test]
fn retained_command_output_renders_sgr_colour() {
    let (mut r, _buf) = new_capturing(80, 24);
    // Construct the exact byte sequence the `Msg::CpLocked`
    // template produces: red-fg open, visible content, default-fg
    // close. PAD_COL (2 spaces) on the left is added by
    // push_body_text_sgr; the template-level 6-space indent stays
    // on the visible side.
    let line = "      \x1b[31m× GLM-5.1  (requires Pro plan or higher)\x1b[39m\n";
    r.render(UiLine::CommandOutput(line.into()));

    // Find the row containing the locked-model name and check
    // every glyph cell up to the closing SGR is DarkRed.
    let mut found_red = false;
    for row in &r.body_lines {
        let text: String = row.iter().map(|c| c.ch).collect();
        if text.contains("GLM-5.1") {
            for cell in row {
                // Skip the leading PAD_COL spaces (no colour applied
                // before SGR fires) — only assert the styled span.
                if cell.ch == ' ' && cell.style.fg.is_none() {
                    continue;
                }
                assert_eq!(
                    cell.style.fg,
                    Some(Color::DarkRed),
                    "cell '{}' in locked row must carry DarkRed fg, got {:?}",
                    cell.ch,
                    cell.style.fg,
                );
            }
            found_red = true;
            break;
        }
    }
    assert!(
        found_red,
        "no row containing 'GLM-5.1' found in body_lines:\n{:?}",
        r.body_lines
            .iter()
            .map(|row| row.iter().map(|c| c.ch).collect::<String>())
            .collect::<Vec<_>>()
    );

    // And the raw `^[[31m` characters must NOT appear as cells —
    // that's the bug we're guarding against.
    for row in &r.body_lines {
        let text: String = row.iter().map(|c| c.ch).collect();
        assert!(
            !text.contains("[31m"),
            "SGR bytes leaked into cells as literal text: {:?}",
            text,
        );
    }
}

/// User-message text uses the foreground paired with its explicit panel
/// background. Inheriting the terminal default is unsafe on Windows where
/// `Auto` may fall back to a dark panel inside an actually-light terminal.
#[test]
fn retained_user_message_text_uses_panel_foreground() {
    let _theme = crate::highlight::theme::test_lock();
    crate::highlight::theme::set_theme_mode(false);
    let (mut r, _buf) = new_capturing(80, 24);
    let expected_fg = crate::render::theme::role(r.caps, crate::render::theme::Role::PanelFg);
    r.render(UiLine::User("hello".into()));

    let mut found = false;
    for row in &r.body_lines {
        let text: String = row.iter().map(|c| c.ch).collect();
        if !text.contains("hello") {
            continue;
        }
        found = true;
        // The text glyphs (the alphabetic cells; the chevron is a glyph/space)
        // must carry the foreground selected for the panel background.
        for cell in row {
            if cell.ch.is_alphabetic() {
                assert_eq!(
                    cell.style.fg, expected_fg,
                    "user text cell '{}' must use panel fg {:?}, got {:?}",
                    cell.ch, expected_fg, cell.style.fg,
                );
            }
        }
        break;
    }
    assert!(found, "no row containing the user text 'hello' found");
}

/// A multi-line user message reads as one unit via the panel background,
/// not a coloured bar: the `❯` chevron sits on the first row, and every
/// continuation row starts with a plain bg-filled indent (no `▎` bar) so
/// the block is delineated by its background alone.
#[test]
fn retained_multiline_user_message_continuation_is_bg_no_bar() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let expected_bg = crate::render::theme::role(r.caps, crate::render::theme::Role::PanelBg);
    r.render(UiLine::User("first line\nsecond line".into()));

    let mut saw_chevron = false;
    let mut saw_continuation = false;
    for row in &r.body_lines {
        let text: String = row.iter().map(|c| c.ch).collect();
        if text.contains("first line") {
            saw_chevron = true;
            assert_eq!(
                row.first().map(|c| c.ch),
                Some('\u{276f}'),
                "first row must start with the ❯ chevron, got {:?}",
                text
            );
        }
        if text.contains("second line") {
            saw_continuation = true;
            let head = row.first().expect("continuation row must not be empty");
            assert_eq!(
                head.ch, ' ',
                "continuation must start with a plain indent, not a ▎ bar, got {:?}",
                head.ch
            );
            assert_eq!(
                head.style.bg, expected_bg,
                "the continuation indent must carry the panel background"
            );
            assert!(
                row.iter().all(|c| c.ch != '\u{258e}'),
                "continuation row must not contain a ▎ bar"
            );
        }
    }
    assert!(
        saw_chevron && saw_continuation,
        "expected a chevron row and a continuation row"
    );
}

#[test]
fn retained_user_message_renders_panel_bg_block() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = true;
    let expected_bg = crate::render::theme::role(r.caps, crate::render::theme::Role::PanelBg);
    assert!(
        expected_bg.is_some(),
        "PanelBg must resolve to a colour when colours are on"
    );
    r.render(UiLine::User("hello".into()));

    // Locate the content row (the one carrying the user's text).
    let idx = r
        .body_lines
        .iter()
        .position(|row| {
            row.iter()
                .map(|c| c.ch)
                .collect::<String>()
                .contains("hello")
        })
        .expect("user text row present");

    // Every cell on the content row carries the panel background, including
    // the ❯ marker cell and the trailing padding spaces.
    let content = &r.body_lines[idx];
    assert!(
        content.iter().all(|c| c.style.bg == expected_bg),
        "all content cells must carry PanelBg, got {:?}",
        content.iter().map(|c| c.style.bg).collect::<Vec<_>>()
    );
    // Padded to screen width − PAD_COL (80 − 2 = 78) display columns.
    let cols: usize = content.iter().map(|c| c.width as usize).sum();
    assert_eq!(cols, 78, "content row padded to screen width − PAD_COL");

    // The panel background hugs the content: no blank background padding
    // row above or below. The normal paragraph spacer remains below.
    assert_eq!(idx, 0, "no bg padding row may precede the content");
    let below = &r.body_lines[idx + 1];
    assert!(
        below.is_empty(),
        "the row below content must be the plain paragraph spacer"
    );
}

#[test]
fn retained_user_message_no_bg_when_colours_disabled() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = false;
    r.render(UiLine::User("hello".into()));
    for row in &r.body_lines {
        for c in row {
            assert_eq!(c.style.bg, None, "no background when colours are disabled");
        }
    }
}

/// Submitting a recalled prompt clears the composer before its permanent
/// user echo is laid out. Otherwise a wrapped history entry keeps the
/// footer artificially tall while the echo is appended, which promotes
/// the echo's first row into native scrollback. The current viewport then
/// shows only the continuation row until the user scrolls upward.
#[test]
fn retained_submit_clears_wrapped_composer_before_user_echo() {
    let (mut r, _buf) = new_capturing(40, 12);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    let empty_footer_rows = r.current_footer_rows();
    // One leading separator + two text rows + trailing separator appended
    // by `push_user_message` = 4 rows total.
    let body_rows_before_echo = 12usize.saturating_sub(empty_footer_rows + 4);
    for i in 0..body_rows_before_echo {
        r.push_body_text(&format!("prior-{i}"), &CellStyle::default());
    }

    let recalled = "a recalled prompt long enough to wrap across several composer rows";
    r.render(UiLine::InputPrompt {
        buf: recalled.into(),
        cursor_byte: recalled.len(),
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    assert!(
        r.current_footer_rows() > empty_footer_rows,
        "fixture must produce a taller wrapped composer"
    );

    let scrolled_before = r.scrolled_off;
    r.render(UiLine::ClearTransient);
    r.render(UiLine::User("first line\nsecond line".into()));

    assert_eq!(
        r.scrolled_off, scrolled_before,
        "the first echo row must remain visible instead of being promoted to native scrollback"
    );
    let visible: Vec<String> = r.body_lines[r.scrolled_off..]
        .iter()
        .map(|row| row.iter().map(|cell| cell.ch).collect())
        .collect();
    assert!(visible.iter().any(|row| row.contains("first line")));
    assert!(visible.iter().any(|row| row.contains("second line")));
}

/// No-colour terminals keep the `▎` continuation bar (there is no panel
/// background to delineate a multi-line block without it). On Windows /
/// no-unicode-font terminals that bar falls back to an ASCII `|` (2 display
/// cols, same as `❯`→`>`), so layout stays identical and no tofu appears.
#[test]
fn retained_multiline_user_bar_ascii_fallback() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.caps.colors = false; // no panel background → bar is kept as the grouping cue
    r.caps.unicode_symbols = false; // Windows legacy conhost / no-unicode font
    r.render(UiLine::User("first line\nsecond line".into()));

    let mut saw_bar = false;
    for row in &r.body_lines {
        let text: String = row.iter().map(|c| c.ch).collect();
        if text.contains("second line") {
            saw_bar = true;
            let bar = row.first().expect("continuation row must not be empty");
            assert_eq!(
                bar.ch, '|',
                "ascii fallback bar must be '|', got {:?}",
                bar.ch
            );
        }
    }
    assert!(saw_bar, "expected a continuation row");
}

/// Regression: when a long Bash command wraps to multiple terminal
/// rows, the inflight spinner `⠙ Bash(...)` may occupy 2+ body rows.
/// After `ToolCallCommit` freezes it to `● Bash(...)`, the old
/// spinner rows must all be erased — otherwise the user sees BOTH
/// `⠙ Bash(...)` and `● Bash(...)` on screen at the same time.
#[test]
fn retained_commit_inflight_erases_all_spinner_rows() {
    // Use a narrow terminal so the command wraps to 2+ rows.
    let (mut r, buf) = new_capturing(40, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(40, 24);
    let status = status_basic();

    // Seed a full frame so footer is painted.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // ToolCallInFlight with a long command that wraps to 2 rows.
    let long_detail = "rm -rf /very/long/path/that/wraps/to/multiple/rows/on/40col/terminal";
    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: long_detail.into(),
        hint: None,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Confirm the inflight spinner occupies more than 1 body row.
    assert!(
        r.inflight_tool_rows > 1,
        "inflight spinner should occupy multiple rows for a long command on 40-col terminal, \
             but inflight_tool_rows = {}",
        r.inflight_tool_rows,
    );

    // Now commit the inflight spinner (simulates ApprovalNeeded → ToolCallCommit).
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-1".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Check body_lines: there should be exactly one row with "● Bash"
    // and NO row with a spinner glyph (⠙ or similar Braille pattern).
    let bash_rows: Vec<_> = r
        .body_lines
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("Bash")
        })
        .collect();

    assert_eq!(
        bash_rows.len(),
        1,
        "there should be exactly 1 Bash row in body_lines, found {}:\n{:?}",
        bash_rows.len(),
        bash_rows
            .iter()
            .map(|(i, row)| (i, row.iter().map(|c| c.ch).collect::<String>()))
            .collect::<Vec<_>>(),
    );

    // The committed row should start with ● (U+25CF), not a spinner glyph.
    let (idx, bash_row) = bash_rows[0];
    let first_ch = bash_row.first().map(|c| c.ch).unwrap_or('\0');
    assert_eq!(
        first_ch, '\u{25cf}',
        "committed Bash row at index {} should start with ●, found '{}'",
        idx, first_ch,
    );

    // Check virtual terminal: no row should contain a Braille spinner
    // glyph (U+2800–U+28FF) alongside "Bash".
    for i in 0..vterm.height() as usize {
        let text = vterm.row_text(i);
        if text.contains("Bash") {
            let has_spinner = text.chars().any(|c| c >= '\u{2800}' && c <= '\u{28FF}');
            assert!(
                !has_spinner,
                "terminal row {} still has a spinner glyph alongside Bash: {:?}",
                i, text,
            );
        }
    }
}

#[test]
fn diff_panel_preserves_semantic_styles_and_expands_tabs() {
    let (r, _buf) = new_capturing(80, 24);
    let rows = vec![
        DiffPanelRow::new(vec![
            DiffPanelSpan::new("+1", DiffPanelTone::Add),
            DiffPanelSpan::new("  -2", DiffPanelTone::Remove),
        ]),
        DiffPanelRow::new(vec![DiffPanelSpan::new(
            "\tselected.rs",
            DiffPanelTone::Highlight,
        )]),
    ];
    let title = DiffPanelRow::new(vec![
        DiffPanelSpan::new("Diff", DiffPanelTone::Default).bold()
    ]);
    let overlay = r.build_diff_panel_overlay(&title, &rows, "Esc close", 60, 20);

    // Borderless layout: [0]=top rule, [1]=title, [2..]=content rows.
    let rule = &overlay.cells[0];
    assert!(
        rule.iter().all(|cell| cell.ch == '─'),
        "row 0 must be the full-width top rule"
    );
    let stats = &overlay.cells[2];
    let add = stats.iter().find(|cell| cell.ch == '+').expect("add span");
    let remove = stats
        .iter()
        .find(|cell| cell.ch == '-')
        .expect("remove span");
    assert_eq!(add.style.fg, r.style_for(Role::DiffAdd).fg);
    assert_eq!(remove.style.fg, r.style_for(Role::DiffRemove).fg);

    // Selection: `/resume`-style highlight foreground, never reverse-video.
    let selected = &overlay.cells[3];
    assert!(selected.iter().all(|cell| cell.ch != '\t'));
    assert!(
        selected.iter().all(|cell| !cell.style.reverse),
        "selection must not use reverse-video"
    );
    let glyph = selected
        .iter()
        .find(|cell| cell.ch == 's')
        .expect("highlighted filename glyph");
    assert_eq!(glyph.style.fg, r.session_highlight_style().fg);
}

#[test]
fn diff_panel_is_fixed_height_and_inline() {
    // The panel is a FIXED height (not content-sized) and renders inline
    // right after the body (here empty → y == 0), never a full-screen
    // takeover. It also pads a short content list to the fixed height.
    let (r, _buf) = new_capturing(80, 24);
    let rows = vec![
        DiffPanelRow::new(vec![DiffPanelSpan::new("summary", DiffPanelTone::Muted)]),
        DiffPanelRow::new(Vec::new()),
        DiffPanelRow::new(vec![DiffPanelSpan::new("a.rs", DiffPanelTone::Default)]),
    ];
    let title = DiffPanelRow::new(vec![DiffPanelSpan::new("Diff", DiffPanelTone::Default)]);
    // Ask for a fixed 12-row panel even though there are only 3 content rows.
    let overlay = r.build_diff_panel_overlay(&title, &rows, "Esc close", 0, 12);

    assert_eq!(
        overlay.cells.len(),
        12,
        "panel must honour its fixed height, padding short content"
    );
    assert!(
        overlay.cells.len() < 24,
        "fixed-height panel must not take over the whole screen"
    );
    // Empty body → the panel hugs the top (row 0), following the conversation
    // rather than pinning to the screen bottom.
    assert_eq!(overlay.y, 0, "panel must anchor inline after the body");
    // Last row is the muted key hint, not blank padding.
    let hint = &overlay.cells[overlay.cells.len() - 1];
    assert!(
        hint.iter().any(|cell| cell.ch == 'E'),
        "hint row must sit at the bottom edge of the fixed panel"
    );
}

// --- width-aware truncation tests (Bug B) ---
//
// ToolGroup rows are forced to single terminal lines so child indices map
// 1:1 with terminal positions for in-place CUP rewrites. Pre-fix the
// truncators counted code points instead of display columns, so a row of
// 30 汉字 (60 cols) on a 40-col screen never tripped the truncate branch
// and the wide cells leaked past the screen edge — Screen::draw_row then
// hard-cut mid-glyph with no `…` marker.

#[test]
fn build_one_row_cjk_does_not_overflow_screen() {
    // 30 汉字 = 60 display cols. Screen 40 → avail = 40 - PAD_COL = 38.
    // Row's summed cell widths must fit within avail.
    let text = "你".repeat(30);
    let row = build_one_row(&text, &CellStyle::default(), 40, true);
    let total_cols: usize = row.iter().map(|c| c.width as usize).sum();
    assert!(
        total_cols <= 38,
        "row width {} cols exceeds avail 38 (screen=40, PAD_COL=2)",
        total_cols
    );
}

#[test]
fn inflight_tool_meta_survives_wrapping_without_overflow() {
    // Regression (narrow window): an in-flight tool row with a long detail
    // wrapped, and the ` · 93.7s` duration was appended to the FIRST
    // already-full-width row, overflowing the screen — the terminal then
    // clipped/re-wrapped it and the time anchor vanished. The meta must
    // survive, and NO row may exceed the available width.
    let (r, _sink) = new_capturing(40, 24);
    let plain = CellStyle::default();
    let detail = "(mod.rs, publish_service.rs, publish_service.rs, PublishSkill.tsx, skill.ts)";
    let rows = r.build_mixed_style_rows(
        "◑ ",
        &plain,
        "ParallelEditFiles",
        &plain,
        detail,
        &plain,
        " · 93.7s",
        &plain,
        &format!("ParallelEditFiles{detail}"),
    );
    let avail = 40usize - PAD_COL;
    for row in &rows {
        let w: usize = row.iter().map(|c| c.width as usize).sum();
        assert!(w <= avail, "row width {w} exceeds avail {avail}: {row:?}");
    }
    let all: String = rows
        .iter()
        .flat_map(|row| row.iter().map(|c| c.ch))
        .collect();
    assert!(
        all.contains("93.7s"),
        "duration must survive wrapping, got: {all:?}",
    );
}

#[test]
fn truncate_body_str_uses_display_width_not_char_count() {
    // 50 汉字 = 100 display cols. Budget 10 means "≤10 display cols of
    // visible content"; the old `char_indices().nth(10)` cut after 10 code
    // points (= 20 cols) which still overflows narrow ToolGroup rows.
    let out = truncate_body_str(&"你".repeat(50), 10);
    let w = crate::width::display_width(&out);
    assert!(w <= 10, "output {} cols exceeds budget 10", w);
}

// --- SGR parser parity (Bug C) ---
//
// `CellStyle.faint` exists (cell.rs:48) and `cell::apply_sgr_params`
// already honors SGR 2 + clears it on SGR 22. The retained.rs local
// parser was missing both — commit 24b6dc04 switched the resumed
// divider to `\x1b[2m`, but trusted output routed through this parser
// would silently drop dim.

#[test]
fn apply_sgr_handles_faint_sgr_2() {
    let mut style = CellStyle::default();
    apply_sgr("2", &mut style);
    assert!(style.faint, "SGR 2 must set faint");
}

#[test]
fn apply_sgr_37_is_grey_for_dark_table_borders() {
    // SGR 37 is emitted by `theme::md_border_open()` for table borders
    // on dark themes (DarkGrey/SGR 90 is swallowed by the bg there).
    // The parser must map it to Color::Grey — a visible light-gray —
    // not drop it (which would fall back to the default fg) and not
    // bright white (Color::White / SGR 97).
    let mut style = CellStyle::default();
    apply_sgr("37", &mut style);
    assert_eq!(
        style.fg,
        Some(Color::Grey),
        "SGR 37 must map to Color::Grey"
    );
}

#[test]
fn apply_sgr_34_is_blue_for_light_theme_headings() {
    // SGR 34 is emitted by `theme::md_heading_open()` on LIGHT themes
    // (dark uses bright cyan / SGR 96). The parser must map it to a
    // visible blue — dropping it (the old `_ => {}` arm) left light-theme
    // headings in the default fg (black): the "colours vanished on the
    // light theme" bug. Mirrors `render::cell::apply_sgr`'s 34→DarkBlue.
    let mut style = CellStyle::default();
    apply_sgr("34", &mut style);
    assert_eq!(style.fg, Some(Color::DarkBlue), "SGR 34 must map to blue");
}

#[test]
fn apply_sgr_35_is_magenta_for_light_theme_inline_code() {
    // SGR 35 is emitted by `theme::md_inline_code_open()` on LIGHT themes
    // (dark uses bright cyan / SGR 96). Must map to magenta so `code`
    // spans stay coloured on white; the old parser dropped it → black.
    let mut style = CellStyle::default();
    apply_sgr("35", &mut style);
    assert_eq!(
        style.fg,
        Some(Color::DarkMagenta),
        "SGR 35 must map to magenta"
    );
}

#[test]
fn apply_sgr_22_clears_both_bold_and_faint() {
    let mut style = CellStyle {
        bold: true,
        faint: true,
        ..CellStyle::default()
    };
    apply_sgr("22", &mut style);
    // ECMA-48 22 = "normal intensity" — clears bold AND faint as a pair;
    // there's no per-attribute toggle for faint.
    assert!(!style.bold, "SGR 22 must clear bold");
    assert!(!style.faint, "SGR 22 must clear faint");
}

#[test]
fn retained_body_lines_cap_is_5000_not_height_times_4() {
    let (mut r, _buf) = new_capturing(80, 24);
    // Push 5050 user lines (use a method that goes through push_body_row).
    for i in 0..5050 {
        r.render(UiLine::User(format!("line {}", i)));
    }
    assert_eq!(
        r.body_lines.len(),
        5000,
        "body_lines should cap at 5000, got {}",
        r.body_lines.len()
    );
}

#[test]
fn retained_message_marks_tracked_on_user_push() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.render(UiLine::User("hi".into()));
    assert_eq!(r.message_marks.len(), 1);
    assert_eq!(r.message_marks[0].kind, crate::render::MarkKind::User);
}

#[test]
fn retained_blank_line_between_tool_result_and_assistant() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.render(UiLine::ToolCall {
        name: "web_search".into(),
        detail: "长沙天气".into(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "sources: weather.com.cn".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::AssistantText("今天长沙的天气情况如下：\n".into()));

    let lines: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().map(|c| c.ch).collect::<String>())
        .collect();

    // There should be a blank spacer line at index 2 (between ToolResult at index 1 and AssistantText at index 3)
    assert!(
        lines.len() >= 4,
        "Expected at least 4 lines, got {:?}",
        lines
    );
    assert!(
        lines[2].trim().is_empty(),
        "Expected line 2 to be blank, got {:?}",
        lines[2]
    );
    assert!(
        lines[3].contains("今"),
        "Expected line 3 to contain assistant text, got {:?}",
        lines[3]
    );
}

#[test]
fn retained_message_marks_decremented_on_drain() {
    let (mut r, _buf) = new_capturing(80, 24);
    // Each UiLine::User pushes 2 body rows (text + paragraph spacer).
    // 5005 users → 10010 body rows. drain = 10010 - 5000 = 5010 rows from front.
    // Marks at line_idx < 5010 are dropped; the first surviving mark is at
    // original idx=5010, which normalises to 0 after subtracting the drain.
    for i in 0..5005 {
        r.render(UiLine::User(format!("line {}", i)));
    }
    // 5010 / 2 = 2505 marks dropped; 5005 - 2505 = 2500 survive.
    assert_eq!(r.message_marks.len(), 2500);
    assert_eq!(
        r.message_marks[0].line_idx, 0,
        "first surviving mark should point at body_lines[0] after drain"
    );
}

#[test]
fn retained_with_writer_keeps_mouse_capture_off_for_outer_scrollback() {
    // Unified wheel policy: the host terminal / xterm owns scrollback, so
    // TUI must not capture mouse reports at startup.
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    let startup = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&startup);
    assert!(
        !s.contains("\x1b[?1002h"),
        "startup must NOT enable button-event tracking: {:?}",
        s
    );
    assert!(
        !s.contains("\x1b[?1006h"),
        "startup must NOT enable SGR mouse coords: {:?}",
        s
    );
    drop(r);
    // Drop must still emit the disable sequence as a defensive
    // hygiene measure (clears any stale capture state inherited
    // from a prior process or panicked jeikcode run).
    let after_drop_bytes = buf.lock().unwrap().clone();
    let after_drop = String::from_utf8_lossy(&after_drop_bytes);
    assert!(
        after_drop.contains("\x1b[?1002l"),
        "Drop must emit mouse-mode disable (1002l) defensively: {:?}",
        after_drop
    );
    assert!(
        after_drop.contains("\x1b[?1006l"),
        "Drop must emit mouse-mode disable (1006l) defensively: {:?}",
        after_drop
    );
}

#[test]
fn retained_suspend_disables_mouse_capture() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let mut r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    buf.lock().unwrap().clear();
    r.suspend_for_external();
    let bytes = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&bytes);
    assert!(
        s.contains("\x1b[?1006l"),
        "suspend must disable SGR: {:?}",
        s
    );
    assert!(
        s.contains("\x1b[?1002l"),
        "suspend must disable button-event: {:?}",
        s
    );
}

#[test]
fn retained_resume_keeps_mouse_capture_off() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let mut r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    r.suspend_for_external();
    buf.lock().unwrap().clear();
    r.resume_from_external();
    let bytes = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&bytes);
    assert!(
        !s.contains("\x1b[?1002h"),
        "resume must NOT re-enable button-event tracking: {:?}",
        s
    );
    assert!(
        !s.contains("\x1b[?1006h"),
        "resume must NOT re-enable SGR mouse coords: {:?}",
        s
    );
}

#[test]
#[cfg(not(windows))]
fn retained_resume_does_not_request_keyboard_release_events() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let mut r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    r.suspend_for_external();
    buf.lock().unwrap().clear();

    r.resume_from_external();

    let bytes = buf.lock().unwrap().clone();
    let output = String::from_utf8_lossy(&bytes);
    assert!(
        output.contains("\x1b[>1u") && !output.contains("\x1b[>3u"),
        "resume must enable disambiguation without release reports: {output:?}"
    );
}

#[test]
fn retained_shutdown_disables_mouse_capture() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let mut r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    // clear startup bytes
    buf.lock().unwrap().clear();
    r.shutdown();
    let bytes = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&bytes);
    assert!(
        s.contains("\x1b[?1002l"),
        "shutdown must disable button-event: {:?}",
        s
    );
    assert!(
        s.contains("\x1b[?1006l"),
        "shutdown must disable SGR coords: {:?}",
        s
    );
}

/// Pins the Issue-1 contract: when a mouse-wheel tick reaches
/// `RetainedRenderer::scroll_body`, it must do nothing. We
/// receive the event because `?1002h` (enabled for drag
/// selection) consumes wheel ticks from the SGR mouse stream,
/// but acting on the event would only shift OUR cell grid — the
/// host terminal's scrollback would still be unreachable. The
/// user-facing scrollback path is the terminal-level Shift+wheel
/// / Cmd+↑ bypass, which the terminal resolves BEFORE the event
/// hits our stdin.
///
/// Regression guard: a future change that wires this method up
/// to body movement would silently break "Shift+wheel scrolls
/// the terminal" because the body would also jump, and would
/// pollute scrollback because emit-side LFs would push stale
/// rows into history.
#[test]
fn retained_scroll_body_is_noop_to_preserve_native_scrollback() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let sink = CapturingSink(buf.clone());
    let mut r = RetainedRenderer::with_writer(sink, caps_with_color(), 80, 24);
    // Seed enough body content that any naive scroll attempt
    // would have something to emit (we want to assert that even
    // with rows present, scroll_body writes nothing).
    for i in 0..40 {
        r.render(UiLine::User(format!("L{}", i)));
    }
    r.flush_deferred();
    // Capture the byte count right BEFORE the wheel arrives so
    // anything emitted by the wheel call shows up as a delta.
    let before = buf.lock().unwrap().len();
    // Simulate a few wheel ticks in each direction.
    r.scroll_body(-3);
    r.scroll_body(3);
    r.scroll_body(-1);
    r.scroll_body(1);
    let after = buf.lock().unwrap().len();
    assert_eq!(
        before,
        after,
        "scroll_body must NOT write any bytes — wheel scroll belongs to the \
             terminal's native scrollback via Shift+wheel / Cmd+↑. Emitted {} \
             unexpected bytes.",
        after - before
    );
}

/// Contract inverted from the original `retained_drag_selection_
/// Live scrollback feed: once body_lines exceeds the visible cap,
/// every subsequent `emit_body_line_inner` must precede its own
/// body-row emit with a "park at (h,1) + LF" sequence — that's the
/// instruction terminals interpret as "scroll the entire visible
/// area up by 1, top row enters native scrollback". The user
/// experience this unlocks is `cmd+↑` / mouse-wheel during the
/// jeikcode session showing history above the live viewport.
#[test]
fn retained_overflow_pushes_oldest_to_scrollback() {
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(80, h);
    // Seed footer state so current_footer_rows() is stable.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    // Fill the body up to the cap (no overflow expected yet) so we
    // know exactly when the first scrollback feed should land.
    let cap = (h as usize).saturating_sub(r.current_footer_rows());
    for i in 0..cap {
        r.render(UiLine::AssistantText(format!("filler {}\n", i)));
    }
    r.flush_deferred();
    // Reset the capture so subsequent overflow events are isolated.
    buf.lock().unwrap().clear();
    // One more body line — body_lines.len() is now == cap at entry
    // to emit_body_line_inner, so it must trigger the bottom-LF
    // scroll BEFORE its own row emit.
    r.render(UiLine::AssistantText("overflow row\n".into()));
    r.flush_deferred();
    let captured = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&captured);
    let expected = format!("\x1b[{};1H\n", h);
    assert!(
        s.contains(&expected),
        "overflow emit must include bottom-row LF scroll trigger {:?}\nfull: {:?}",
        expected,
        s
    );
}

/// Regression for the user-reported "scrolling up shows duplicate
/// content" bug on macOS Terminal.app (and reproduced on every
/// emulator tested). Each unique body row must enter native
/// scrollback at most ONCE across its lifetime, even if intermediate
/// tail pops (spinner clear, approval pop, ImageAttachment, inflight
/// commit) make `body_lines.len()` re-cross the cap threshold.
///
/// Mechanism the bug exploits: after an overflow LF promotes row R
/// to native scrollback, R remains at the front of `body_lines`.
/// When `body_lines.last()` is popped, `start = len - cap` decreases,
/// re-exposing R at viewport row 0. The next push that overflows
/// then LFs R into scrollback a SECOND time — duplicate.
///
/// Repro sequence: fill body to exactly `cap`, push and clear a
/// transient spinner (neither operation may promote history), then
/// push one permanent body row (the first and only promotion).
#[test]
fn retained_spinner_pop_does_not_duplicate_scrollback() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Seed footer geometry so `cap` is stable.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let cap = (h as usize).saturating_sub(r.current_footer_rows());

    // Fill body to exactly cap (no overflow yet — each push has
    // body_lines.len() < cap at entry to emit_body_line_inner).
    // Use a uniquely-identifiable first row so we can count its
    // appearances in scrollback.
    let probe = "PROBE-ROW-XYZ";
    r.render(UiLine::AssistantText(format!("{}\n", probe)));
    for i in 1..cap {
        r.render(UiLine::AssistantText(format!("filler-{:03}\n", i)));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Spinner push is transient even though body_lines.len() == cap:
    // it must not LF the PROBE row into native scrollback.
    r.render(UiLine::Spinner {
        frame: "⠋".into(),
        label: "Pondering…".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let count_probe = |vt: &crate::test_term::VirtualTerminal| -> usize {
        vt.scrollback_texts()
            .iter()
            .filter(|row| row.contains(probe))
            .count()
    };
    assert_eq!(
        count_probe(&vterm),
        0,
        "transient spinner must not promote PROBE into scrollback; got {}.\nscrollback:\n{}",
        count_probe(&vterm),
        vterm.scrollback_texts().join("\n")
    );

    // Idle InputPrompt triggers clear_live_spinner → pops the
    // transient spinner row. body_lines.len() drops from cap+1 back
    // to cap without changing the scrollback boundary.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The next permanent body push performs the one legitimate
    // overflow and promotes PROBE exactly once.
    r.render(UiLine::AssistantText("after-pop\n".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert_eq!(
        count_probe(&vterm),
        1,
        "PROBE duplicated in scrollback after spinner-pop + push (count={}).\nscrollback:\n{}",
        count_probe(&vterm),
        vterm.scrollback_texts().join("\n")
    );
}

/// Regression for a live-spinner/streaming interleave at the exact
/// overflow boundary. The transient spinner and its spacer used to
/// append past `cap` without advancing `scrolled_off`. That made the
/// painted viewport start one or two rows after the logical scroll
/// boundary; the next permanent push then LF-promoted the wrong
/// physical top row while advancing `scrolled_off` as if it had
/// promoted the logical top row. Repeating the interleave could put
/// the same permanent row into native scrollback more than once.
#[test]
fn retained_full_body_spinner_stream_does_not_duplicate_scrollback() {
    let w: u16 = 80;
    let h: u16 = 12;
    for (case, trailing_blank) in [("spinner-only", true), ("spinner-spacer", false)] {
        let (mut r, buf) = new_capturing(w, h);
        let mut vterm = crate::test_term::VirtualTerminal::new(w, h);

        r.render(UiLine::InputPrompt {
            buf: String::new(),
            cursor_byte: 0,
            menu: None,
            status: status_basic(),
            attachments: Vec::new(),
        });
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        let cap = (h as usize).saturating_sub(r.current_footer_rows());

        // Establish a non-zero logical scrollback boundary, matching
        // the real trace (`len=565, scrolled_off=524, cap=41`). A
        // trailing blank makes the spinner a one-row transient strip;
        // a trailing marker forces the two-row spacer+spinner shape.
        let seed_rows = cap + 20;
        let seed_markers = seed_rows - usize::from(trailing_blank);
        for i in 0..seed_markers {
            r.render(UiLine::AssistantText(format!("{case}-PINNED-{i:03}\n")));
        }
        if trailing_blank {
            r.render(UiLine::AssistantText("\n".into()));
        }
        r.flush_deferred();
        drain_into_vterm(&buf, &mut vterm);
        assert!(r.scrolled_off > 0, "{case}: setup must overflow");

        // Match the trace signature: while the transcript remains
        // pinned at the overflow boundary, repeatedly paint a live
        // spinner, clear it to verify the covered tail is restored,
        // then recreate it before the next permanent streamed line.
        for i in 0..(cap + 6) {
            let expected_top: String = r.body_lines[r.scrolled_off]
                .iter()
                .map(|cell| cell.ch)
                .collect();
            r.render(UiLine::Spinner {
                frame: "⠋".into(),
                label: format!("{case} Pondering {i}"),
            });
            r.flush_deferred();
            drain_into_vterm(&buf, &mut vterm);

            assert_eq!(
                r.live_spinner_spacer_active, !trailing_blank,
                "{case}: wrong transient strip shape"
            );
            assert_eq!(
                vterm.row_text(0).trim_end(),
                expected_top.trim_end(),
                "{case}: spinner paint moved the physical top away from scrolled_off"
            );
            assert!(
                vterm
                    .row_text(cap - 1)
                    .contains(&format!("{case} Pondering {i}")),
                "{case}: spinner must occupy the final body slot\n{}",
                vterm.dump()
            );
            if !trailing_blank {
                assert!(
                    vterm.row_text(cap - 2).trim().is_empty(),
                    "{case}: spacer must occupy the slot above the spinner\n{}",
                    vterm.dump()
                );
            }
            assert!(
                vterm.row_text(cap).contains('─'),
                "{case}: transient strip overwrote the footer boundary\n{}",
                vterm.dump()
            );

            r.render(UiLine::InputPrompt {
                buf: String::new(),
                cursor_byte: 0,
                menu: None,
                status: status_basic(),
                attachments: Vec::new(),
            });
            r.flush_deferred();
            drain_into_vterm(&buf, &mut vterm);
            for (screen_row, body_row) in
                r.body_lines[r.scrolled_off..].iter().take(cap).enumerate()
            {
                let expected: String = body_row.iter().map(|cell| cell.ch).collect();
                assert_eq!(
                    vterm.row_text(screen_row).trim_end(),
                    expected.trim_end(),
                    "{case}: clearing spinner did not restore permanent row {screen_row}"
                );
            }

            r.render(UiLine::Spinner {
                frame: "⠙".into(),
                label: format!("{case} Pondering {i}"),
            });
            r.flush_deferred();
            drain_into_vterm(&buf, &mut vterm);
            let suffix = if trailing_blank { "\n\n" } else { "\n" };
            r.render(UiLine::AssistantText(format!(
                "{case}-STREAM-{i:03}{suffix}"
            )));
            r.flush_deferred();
            drain_into_vterm(&buf, &mut vterm);
        }

        let scrollback = vterm.scrollback_texts();
        let adjacent_duplicates: Vec<_> = scrollback
            .windows(2)
            .filter(|rows| !rows[0].trim().is_empty() && rows[0] == rows[1])
            .map(|rows| rows[0].clone())
            .collect();
        assert!(
            adjacent_duplicates.is_empty(),
            "{case}: full-body spinner/stream interleave duplicated adjacent \
                 native scrollback rows: {adjacent_duplicates:?}\nscrollback:\n{}",
            scrollback.join("\n")
        );

        let all_terminal_rows = scrollback
            .iter()
            .cloned()
            .chain((0..h as usize).map(|row| vterm.row_text(row)))
            .collect::<Vec<_>>();
        for i in 0..seed_markers {
            let marker = format!("{case}-PINNED-{i:03}");
            let count = all_terminal_rows
                .iter()
                .filter(|row| row.contains(&marker))
                .count();
            assert_eq!(
                count,
                1,
                "{case}: {marker} must occur exactly once across terminal \
                     history and viewport (found {count})\nterminal rows:\n{}",
                all_terminal_rows.join("\n"),
            );
        }
        for i in 0..(cap + 6) {
            let marker = format!("{case}-STREAM-{i:03}");
            let count = all_terminal_rows
                .iter()
                .filter(|row| row.contains(&marker))
                .count();
            assert_eq!(
                count,
                1,
                "{case}: {marker} must occur exactly once across terminal \
                     history and viewport (found {count})\nterminal rows:\n{}",
                all_terminal_rows.join("\n"),
            );
        }
    }
}

/// Regression for the user-reported "30x duplicate bullet in
/// scrollback when expanding window mid-stream" bug on macOS
/// Terminal.app. The model streamed each bullet exactly once
/// (SSE wire dump verified), but the user expanded the terminal
/// window during the stream and saw ~30 copies of the FIRST
/// bullet in native scrollback.
///
/// Mechanism this test pins: every overflow LF must promote a
/// UNIQUE row to scrollback, even when resize events arrive
/// interleaved with streaming pushes. Each row's payload should
/// appear in scrollback at most once across the entire session,
/// regardless of resize cadence.
#[test]
fn retained_stream_with_resize_larger_does_not_duplicate_scrollback() {
    let w_small: u16 = 67;
    let h_small: u16 = 24;
    let w_large: u16 = 67;
    let h_large: u16 = 41;
    let (mut r, buf) = new_capturing(w_small, h_small);
    // VTerm large enough to absorb post-resize CUPs; we'll cross-
    // check scrollback duplicates at end.
    let mut vterm = crate::test_term::VirtualTerminal::new(w_large, h_large);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_small = (h_small as usize).saturating_sub(r.current_footer_rows());

    // Phase 1 — stream PAST the small cap so several overflow LFs
    // fire and earlier rows promote to native scrollback. Tag the
    // FIRST bullet uniquely so we can count its scrollback copies.
    let probe = "BULLET-FIRST-ZZZ";
    r.render(UiLine::AssistantText(format!("{}\n", probe)));
    for i in 0..(cap_small + 5) {
        r.render(UiLine::AssistantText(format!("filler-bullet-{:03}\n", i)));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let count_probe = |vt: &crate::test_term::VirtualTerminal| -> usize {
        vt.scrollback_texts()
            .iter()
            .filter(|row| row.contains(probe))
            .count()
    };
    // After phase 1, PROBE has been promoted to scrollback (the
    // overflow ran past it). Must be exactly one copy.
    let phase1 = count_probe(&vterm);
    assert!(
        phase1 <= 1,
        "phase 1 already duplicated PROBE (count={}).\nscrollback:\n{}",
        phase1,
        vterm.scrollback_texts().join("\n")
    );

    // Phase 2 — resize larger MID-STREAM. This mirrors the user
    // dragging the bottom edge of their Terminal.app window. The
    // SIGWINCH coalescer in event_loop dispatches one on_resize
    // with the final geometry; the renderer must repaint without
    // re-LFing already-promoted rows.
    r.on_resize(w_large, h_large);
    drain_into_vterm(&buf, &mut vterm);

    // Phase 3 — streaming continues on the now-larger window.
    // These pushes happen on the larger cap, but `scrolled_off`
    // must still correctly account for rows already in scrollback
    // so the next overflow (whenever it lands) promotes a UNIQUE
    // new row, never PROBE again.
    for i in 0..30 {
        r.render(UiLine::AssistantText(format!(
            "post-resize-bullet-{:03}\n",
            i
        )));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let count = count_probe(&vterm);
    assert!(
            count <= 1,
            "PROBE duplicated in scrollback after resize-larger + stream (count={}).\nscrollback head:\n{}",
            count,
            vterm
                .scrollback_texts()
                .iter()
                .take(50)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
}

/// Stress test: spinner ticks INTERLEAVED with streaming pushes,
/// then a resize-larger lands mid-stream while live_spinner_active
/// is still true (model still working). Mimics the user's exact
/// repro: "expand window during output". Each unique row must
/// promote to scrollback at most once.
#[test]
fn retained_streaming_spinner_resize_does_not_duplicate_scrollback() {
    let w_small: u16 = 67;
    let h_small: u16 = 24;
    let w_large: u16 = 67;
    let h_large: u16 = 41;
    let (mut r, buf) = new_capturing(w_small, h_small);
    let mut vterm = crate::test_term::VirtualTerminal::new(w_large, h_large);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_small = (h_small as usize).saturating_sub(r.current_footer_rows());

    // Stream a section header + a tagged "first bullet" + filler
    // bullets, with spinner ticks sprinkled in between (mimics
    // StreamingBox / Spinner events arriving during streaming).
    let probe = "BULLET-FIRST-RESIZE";
    r.render(UiLine::AssistantText("🛠️ 技术特色\n".into()));
    r.render(UiLine::Spinner {
        frame: "⠋".into(),
        label: "Pondering…".into(),
    });
    r.render(UiLine::AssistantText(format!("{}\n", probe)));
    r.render(UiLine::Spinner {
        frame: "⠙".into(),
        label: "Pondering…".into(),
    });
    // Push past the small cap to trigger several overflow LFs.
    for i in 0..(cap_small + 10) {
        r.render(UiLine::AssistantText(format!("filler-bullet-{:03}\n", i)));
        if i % 3 == 0 {
            r.render(UiLine::Spinner {
                frame: "⠹".into(),
                label: "Pondering…".into(),
            });
        }
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Mid-stream RESIZE LARGER. live_spinner_active is true.
    r.on_resize(w_large, h_large);
    drain_into_vterm(&buf, &mut vterm);

    // Keep streaming + spinner ticks after the resize.
    for i in 0..50 {
        r.render(UiLine::AssistantText(format!(
            "post-resize-bullet-{:03}\n",
            i
        )));
        if i % 2 == 0 {
            r.render(UiLine::Spinner {
                frame: "⠸".into(),
                label: "Pondering…".into(),
            });
        }
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let count = vterm
        .scrollback_texts()
        .iter()
        .filter(|row| row.contains(probe))
        .count();
    assert!(
            count <= 1,
            "PROBE duplicated in scrollback across streaming + spinner + resize (count={}).\nscrollback head (first 40 lines):\n{}",
            count,
            vterm
                .scrollback_texts()
                .iter()
                .take(40)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
}

/// REPRO: during streaming with a full viewport, the user's own echo
/// row must stay visible. When a tool runs *after* the echo, the echo
/// becomes a middle permanent row; the live-spinner overlay's
/// "keep prefix + newest 2 permanent rows" heuristic omits the middle,
/// so the echo vanishes until the spinner clears (the reported bug).
#[test]
fn retained_streaming_spinner_keeps_user_echo_when_tool_follows() {
    let w: u16 = 60;
    let h: u16 = 20;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap = (h as usize).saturating_sub(r.current_footer_rows());
    // Prior turn fills the viewport so the new turn overflows.
    for i in 0..(cap + 4) {
        r.render(UiLine::AssistantText(format!("prior-line-{:03}\n", i)));
    }
    // New turn: user echo, THEN a tool runs (so the echo is no longer
    // one of the two newest permanent rows), THEN the spinner ticks.
    let echo = "check-beijing-weather-please";
    r.render(UiLine::User(echo.into()));
    r.render(UiLine::AssistantText("WebSearch(beijing weather)\n".into()));
    r.render(UiLine::AssistantText(
        "sources: tianqi.com, exa.ai +3\n".into(),
    ));
    r.render(UiLine::Spinner {
        frame: "⠋".into(),
        label: "Pondering…".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        vterm.any_row(|row| row.contains(echo)),
        "user echo must stay on screen while the spinner is active.\n{}",
        vterm.dump()
    );
}

/// Sub-cap pushes must NOT touch the bottom row — that would scroll
/// content the user can still see into native scrollback prematurely,
/// duplicating rows between the visible area and the scrollback view.
/// The bottom-LF is reserved for genuine overflow moments only.
#[test]
fn retained_below_cap_does_not_scroll_terminal() {
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(80, h);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let cap = (h as usize).saturating_sub(r.current_footer_rows());
    // Push strictly fewer body rows than cap so emit_body_line_inner
    // never enters the overflow branch.
    let push_count = cap.saturating_sub(2);
    buf.lock().unwrap().clear();
    for i in 0..push_count {
        r.render(UiLine::AssistantText(format!("row {}\n", i)));
    }
    r.flush_deferred();
    let captured = buf.lock().unwrap().clone();
    let s = String::from_utf8_lossy(&captured);
    let forbidden = format!("\x1b[{};1H\n", h);
    assert!(
        !s.contains(&forbidden),
        "below-cap pushes must not emit bottom-LF scroll {:?}\nfull: {:?}",
        forbidden,
        s
    );
}

/// After overflow has happened, the visible body region must still
/// show the MOST RECENT body_height rows of `body_lines`, with the
/// footer immediately below — i.e. the scroll-up-then-repaint dance
/// must leave the on-screen state identical to "if the cap had never
/// been exceeded and we just painted the tail directly". Without the
/// `shift_prev_up` sync the cell-diff would produce a smeared frame
/// (stale top row + duplicate row at the bottom).
#[test]
fn retained_overflow_keeps_visible_body_correct() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let cap = (h as usize).saturating_sub(r.current_footer_rows());
    // Push 2x cap rows to guarantee overflow events have fired.
    for i in 0..(cap * 2) {
        r.render(UiLine::AssistantText(format!("R{:03}\n", i)));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The body_lines tail's most recent labels MUST be visible on
    // the live viewport rows [0..body_rows_on_screen). The very last
    // row before the footer should show the latest pushed label.
    let body_rows_on_screen = r.body_bottom_row() as usize;
    assert!(
        body_rows_on_screen > 0,
        "body should occupy at least one row after overflow"
    );
    // Take a sample of the most recent labels and confirm each is
    // present somewhere in the live body region.
    let total = r.body_lines.len();
    // The body_lines that actually live in the screen tail.
    let tail_start = total.saturating_sub(body_rows_on_screen);
    let mut seen_recent = 0;
    for idx in tail_start..total {
        // Recover the label by scanning body_lines for the printable chars.
        let label: String = r.body_lines[idx]
            .iter()
            .filter(|c| c.width > 0)
            .map(|c| c.ch)
            .collect();
        let label = label.trim().to_string();
        if label.is_empty() {
            continue;
        }
        let found = (0..body_rows_on_screen).any(|row| vterm.row_text(row).contains(&label));
        if found {
            seen_recent += 1;
        }
    }
    assert!(
        seen_recent >= 1,
        "expected at least one recent body row visible on screen after overflow; \
             body_rows_on_screen={} total={}\ndump:\n{}",
        body_rows_on_screen,
        total,
        vterm.dump()
    );
    // The oldest row (R000) MUST NOT be in the live viewport
    // (it should have been scrolled out into scrollback).
    let oldest_visible_in_live =
        (0..body_rows_on_screen).any(|row| vterm.row_text(row).contains("R000"));
    assert!(
        !oldest_visible_in_live,
        "oldest body row R000 must be off-screen (scrolled into native scrollback) \
             after pushing 2*cap rows\ndump:\n{}",
        vterm.dump()
    );
}

/// Regression (top-anchored body model): `commit_inflight_tool`
/// previously read `body_bottom_row()` AFTER truncating the
/// inflight rows, so the erase range pointed at the LAST `remove`
/// rows of REMAINING body content rather than the rows that
/// formerly held the spinner. Cell-diff could not catch the
/// regression because the Screen buffer state matched the body
/// (we erased the physical terminal but left buffer marks intact).
/// User-visible bug: prior body markers vanished from the terminal
/// after every tool commit when the body had pre-existing content.
#[test]
fn retained_commit_inflight_preserves_prior_body() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Seed a full frame so footer is painted (mirrors real boot).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Push N markers as body rows BEFORE the inflight starts.
    const N: usize = 5;
    for i in 0..N {
        r.render(UiLine::AssistantText(format!("MARKER_R{}\n", i)));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Trigger inflight (adds rows AFTER the markers).
    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "ls -la /tmp".into(),
        hint: None,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Commit (truncates inflight rows — must NOT clobber markers).
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-1".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // All N markers must still be visible on the terminal.
    for i in 0..N {
        let label = format!("MARKER_R{}", i);
        assert!(
            vterm.any_row(|row| row.contains(&label)),
            "MARKER_R{} should still be on terminal after commit_inflight_tool, \
                 but it was erased by the over-erase bug.\ndump:\n{}",
            i,
            vterm.dump()
        );
    }
}

/// Regression: the bash "Press Ctrl+o …" hint must ride INSIDE the
/// inflight strip so the commit erase covers it. Previously the hint was a
/// separate body row pushed AFTER the strip, breaking the "strip = body
/// tail" invariant; on commit the spinner glyph orphaned and lingered next
/// to the committed `●` (bash-only, since only bash gets the hint).
#[test]
fn retained_bash_inflight_hint_is_part_of_strip_and_cleared_on_commit() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Bash inflight WITH the Ctrl+o hint (the bash-only case that regressed).
    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "grep -n pattern file".into(),
        hint: Some("Press Ctrl+o to show real-time output while running".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // During flight the hint is visible AND part of the strip (so
    // inflight_tool_rows counts it — header + hint ≥ 2).
    assert!(
        vterm.any_row(|row| row.contains("Press Ctrl+o")),
        "hint must show during flight:\n{}",
        vterm.dump()
    );
    assert!(
        r.inflight_tool_rows >= 2,
        "hint must be part of the inflight strip (rows>=2), got {}",
        r.inflight_tool_rows
    );
    let hint_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Press Ctrl+o"))
        .expect("hint row must be visible");
    let running_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Running"))
        .expect("Running row must be visible");
    assert_eq!(
        running_row - hint_row,
        2,
        "hint and Running must have exactly one blank row between them:\n{}",
        vterm.dump()
    );

    // Commit the tool (ToolCallResult → ToolCallCommit).
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-1".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The committed tool row remains, but the hint is GONE — not orphaned
    // above the committed `●`.
    assert!(
        vterm.any_row(|row| row.contains("Bash")),
        "committed tool row must remain:\n{}",
        vterm.dump()
    );
    assert!(
        !vterm.any_row(|row| row.contains("Press Ctrl+o")),
        "hint must be cleared on commit, not left orphaned:\n{}",
        vterm.dump()
    );
}

/// Bash without the Ctrl+o hint follows the same live-spinner spacing
/// invariant: one blank row separates the command block from `Running`.
#[test]
fn retained_bash_inflight_without_hint_keeps_blank_above_running() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "cargo test -p jeikcode-tuix".into(),
        hint: None,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let command_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("cargo test"))
        .unwrap_or_else(|| panic!("bash command missing:\n{}", vterm.dump()));
    let running_row = (0..24)
        .find(|row| vterm.row_text(*row).contains("Running"))
        .unwrap_or_else(|| panic!("Running row missing:\n{}", vterm.dump()));
    assert_eq!(
        running_row - command_row,
        2,
        "command and Running must have exactly one blank row between them:\n{}",
        vterm.dump()
    );
}

/// Live bash stdout rides INSIDE the inflight strip (left-bordered tail)
/// so commit erase covers it. Row count is capped so later chunks rewrite
/// in place instead of scrolling a new copy of the command header.
#[test]
fn retained_bash_live_tail_is_part_of_strip_and_cleared_on_commit() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolCallInFlight {
        id: "call-1".into(),
        name: "Bash".into(),
        detail: "ls -la".into(),
        hint: None,
    });
    r.render(UiLine::ToolCallLiveTail {
        call_id: "call-1".into(),
        chunk: "file_one.rs\nfile_two.rs\n".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        vterm.any_row(|row| row.contains("file_one.rs")),
        "live stdout must show during flight:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.any_row(|row| row.contains('│') || row.contains('|')),
        "live stdout must use a left border:\n{}",
        vterm.dump()
    );
    let rows_during = r.inflight_tool_rows;
    assert!(
        rows_during >= 4,
        "tail must be counted in the inflight strip, got {rows_during}"
    );

    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-1".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        vterm.any_row(|row| row.contains("file_one.rs")),
        "committed tail must remain in the transcript:\n{}",
        vterm.dump()
    );
    assert_eq!(r.inflight_tool_rows, 0, "strip must be frozen after commit");
}

#[test]
fn retained_reasoning_header_is_always_visible() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::ReasoningHeader("Inspecting workflow".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(
        vterm.any_row(|row| row.contains("Thought") && row.contains("Inspecting workflow")),
        "thinking header must render:\n{}",
        vterm.dump()
    );
}

/// A second inflight tool that PREEMPTS a still-running one (the rare
/// parallel-call path) must keep ITS OWN hint. Regression guard: the hint
/// must be set AFTER the preempt-commit (which clears `inflight_hint`),
/// not before, or the new tool renders without its hint.
#[test]
fn retained_preempting_inflight_keeps_its_own_hint() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Tool A starts (still inflight — no commit).
    r.render(UiLine::ToolCallInFlight {
        id: "call-a".into(),
        name: "Bash".into(),
        detail: "first cmd".into(),
        hint: Some("HINT_FOR_A".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Tool B preempts A (arrives before A commits) with ITS OWN hint.
    r.render(UiLine::ToolCallInFlight {
        id: "call-b".into(),
        name: "Bash".into(),
        detail: "second cmd".into(),
        hint: Some("HINT_FOR_B".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // B's hint must be visible — not wiped by A's preempt-commit.
    assert!(
        vterm.any_row(|row| row.contains("HINT_FOR_B")),
        "preempting tool must keep its own hint:\n{}",
        vterm.dump()
    );
}

/// Bug repro: user reports that assistant text rows duplicate in
/// the scrollback right before a tool call commit burst,
/// visible on every terminal (macOS Terminal.app, iTerm2, VSCode
/// pwsh xterm.js) by scrolling up. Wire-dump confirms the LLM
/// only emits each line once. So the duplicate is in body_lines.
///
/// This test simulates the most-likely event sequence under load
/// — TextDelta chunks token-by-token interleaved with spinner
/// ticks, then a ToolCallStreaming → ToolCallStarted → ToolCallCommit
/// burst — and asserts that body_lines never contains two
/// adjacent entries with the same content.
/// (Rewritten to use CommandOutput instead of the removed ApprovalPrompt.)
#[test]
fn retained_approval_pending_no_duplicate_body_rows() {
    let (mut r, _buf) = new_capturing(80, 24);

    // Phase 1: stream assistant text in token-sized chunks.
    // Real provider streams ~5-30 chars per delta. Insert a
    // spinner tick every few chunks (mirrors draw_spinner_now
    // 100ms cadence). The model output for this scenario:
    //   "副本编辑成功、读回一致、删除 - PASS。\n\n步骤 7 - `search_replace`\n"
    // followed by a function-calling tool_call (no XML in text).
    let chunks = [
        "副本",
        "编辑",
        "成功",
        "、读回",
        "一致",
        "、删除 - ",
        "PASS",
        "。\n\n",
        "步骤 7",
        " - ",
        "`search_replace`",
        "\n",
    ];
    for (i, chunk) in chunks.iter().enumerate() {
        r.render(UiLine::AssistantText((*chunk).into()));
        // Spinner tick every 3 chunks to mirror real cadence
        // (one tick per ~100ms, deltas arrive ~30ms apart).
        if i % 3 == 0 {
            r.render(UiLine::StreamingBox {
                buf: String::new(),
                cursor_byte: 0,
                frame: "⠋",
                label: "Pondering · 1s".to_string(),
                status: status_basic(),
                menu: None,
                attachments: Vec::new(),
            });
        }
    }
    r.flush_deferred();

    // Phase 2: tool_call_started fires.
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::ToolCallInFlight {
        id: "call-7".into(),
        name: "WriteFile".into(),
        detail: "jeikcode_smoke_replace.txt".into(),
        hint: None,
    });
    // Spinner ticks for the inflight tool.
    for frame in ["⠋", "⠙", "⠹"] {
        r.render(UiLine::StreamingBox {
            buf: String::new(),
            cursor_byte: 0,
            frame,
            label: "Pondering · 1s".to_string(),
            status: status_basic(),
            menu: None,
            attachments: Vec::new(),
        });
    }
    r.flush_deferred();

    // Phase 3: tool executes — commit inflight + result output.
    // (Previously used ApprovalPrompt here; replaced with CommandOutput
    // since the body ApprovalPrompt variant has been removed.)
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-7".into()),
    });
    r.render(UiLine::CommandOutput(
        "wrote jeikcode_smoke_replace.txt".into(),
    ));
    r.flush_deferred();

    // Assert no two adjacent rows have identical non-blank content.
    let row_texts: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| row.iter().map(|c| c.ch).collect::<String>())
        .collect();
    for w in row_texts.windows(2) {
        let a = w[0].trim();
        let b = w[1].trim();
        if a.is_empty() || b.is_empty() {
            continue;
        }
        assert_ne!(
            a, b,
            "adjacent body_lines must not be identical (duplicate-row bug). \
                 a={:?} b={:?}",
            a, b
        );
    }

    // Specific assertion: "步骤 7" only appears once.
    let step_7_count = row_texts.iter().filter(|t| t.contains('步')).count();
    assert_eq!(
        step_7_count, 1,
        "step row must appear exactly once in body_lines, found {}: {:?}",
        step_7_count, row_texts
    );
}

/// Bug repro: single edit tool call (auto-approved) must render
/// exactly ONE ● EditFile row in body_lines. User report shows two
/// when ToolCallResult arrives and both ToolCallCommit → commit_inflight_tool
/// AND ToolResult's defense-in-depth commit_inflight_tool produce a row.
#[test]
fn retained_single_edit_file_does_not_double_editfile() {
    let (mut r, _buf) = new_capturing(80, 24);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Simulate ToolCallStarted -> inflight spinner for edit
    r.render(UiLine::ToolCallInFlight {
        id: "call-edit-1".into(),
        name: "EditFile".into(),
        detail: "numbers.txt ← \"5\"".into(),
        hint: None,
    });
    r.flush_deferred();

    // Count rows before result (should be 1: the spinner)
    let before = r
        .body_lines
        .iter()
        .filter(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("EditFile")
        })
        .count();
    eprintln!("EditFile rows before ToolCallResult: {}", before);
    assert_eq!(before, 1, "spinner row must exist before result");

    // Simulate ToolCallResult doing EXACTLY what the event loop does:
    //   ToolCallCommit (line 6813) + ToolResult (line 6859)
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-edit-1".into()),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "Edited /path/numbers.txt (1 replacement)".into(),
        diff_stats: None,
        expanded: false,
    });
    r.flush_deferred();

    // Count ● EditFile rows after result
    let after = r
        .body_lines
        .iter()
        .filter(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("EditFile") && text.contains("●")
        })
        .count();

    eprintln!("Body lines after ToolCallResult:");
    for (i, row) in r.body_lines.iter().enumerate() {
        let text: String = row.iter().map(|c| c.ch).collect();
        if !text.is_empty() {
            eprintln!("  [{}] {:?}", i, text);
        }
    }

    assert_eq!(
            after,
            1,
            "ToolCallResult must produce exactly ONE ● EditFile row, got {}. body_lines has {} total rows.\n{:?}",
            after,
            r.body_lines.len(),
            r.body_lines
                .iter()
                .map(|row| row.iter().map(|c| c.ch).collect::<String>())
                .collect::<Vec<_>>()
        );

    // Verify the └ result row is immediately after the ● row
    let tool_idx = r
        .body_lines
        .iter()
        .rposition(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("EditFile") && text.contains("●")
        })
        .unwrap();
    let result_idx = r
        .body_lines
        .iter()
        .position(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("Edited") && text.contains("replacement")
        })
        .unwrap();
    assert_eq!(
        result_idx,
        tool_idx + 1,
        "result row must be immediately after tool row, gap of {} rows",
        result_idx - tool_idx - 1
    );
}

/// Bug repro: when ToolCallCommit fires while inflight and then ToolCallResult
/// arrives later, must not produce a second ● row. (Originally tested the
/// approval flow; rewritten without the removed body ApprovalPrompt variant —
/// the double-● assertion applies equally to any two-phase ToolCallCommit
/// sequence: first commit (commit inflight), then result commit.)
#[test]
fn retained_approval_flow_does_not_double_editfile() {
    let (mut r, _buf) = new_capturing(80, 24);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // Phase 1: ToolCallStarted → inflight spinner
    r.render(UiLine::ToolCallInFlight {
        id: "call-edit-1".into(),
        name: "EditFile".into(),
        detail: "numbers.txt ← \"5\"".into(),
        hint: None,
    });
    r.flush_deferred();

    // Phase 2: ToolCallCommit commits the inflight to a permanent ● row.
    // (Previously this was the ApprovalNeeded path; now it's just the
    // first ToolCallCommit that freezes the spinner to ●.)
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-edit-1".into()),
    });
    r.flush_deferred();

    // Count ● rows AFTER first commit (should be 1)
    let mid = r
        .body_lines
        .iter()
        .filter(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("EditFile") && text.contains("●")
        })
        .count();
    eprintln!("● EditFile rows after first ToolCallCommit: {}", mid);
    assert_eq!(
        mid, 1,
        "First ToolCallCommit must produce exactly ONE ● EditFile row"
    );

    // Phase 3: ToolCallResult arrives
    // EXACT sequence from event loop: AssistantLineBreak + ToolCallCommit + ToolResult
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::ToolCallCommit {
        call_id: Some("call-edit-1".into()),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "Edited /path/numbers.txt (1 replacement)".into(),
        diff_stats: None,
        expanded: false,
    });
    r.flush_deferred();

    eprintln!("Body lines after ToolCallResult:");
    for (i, row) in r.body_lines.iter().enumerate() {
        let text: String = row.iter().map(|c| c.ch).collect();
        if !text.is_empty() {
            eprintln!("  [{}] {:?}", i, text);
        }
    }

    // Count ● EditFile rows after ToolCallResult (must still be 1)
    let after = r
        .body_lines
        .iter()
        .filter(|row| {
            let text: String = row.iter().map(|c| c.ch).collect();
            text.contains("EditFile") && text.contains("●")
        })
        .count();

    assert_eq!(
        after,
        1,
        "Full flow must produce exactly ONE ● EditFile row, got {}.\n{:?}",
        after,
        r.body_lines
            .iter()
            .map(|row| row.iter().map(|c| c.ch).collect::<String>())
            .collect::<Vec<_>>()
    );
}

/// Regression for the "missing top rule after /model switch" bug.
///
/// Reproduction sequence (mirrors the real /model flow):
///   1. Steady-state InputPrompt (no menu) — paint, drain.
///   2. Open the slash menu (4 items) via InputPrompt with menu=Some —
///      paint, drain. Footer grows from 4 rows to 8 (top+middle+bot+
///      4 menu + status).
///   3. Close the menu via InputPrompt with menu=None AND immediately
///      push a body row ("已切换到 …") in the SAME tick — no
///      flush_deferred between the two so they coalesce into one
///      paint cycle.
///   4. flush_deferred → drain into vterm.
///
/// Expected post-condition: the footer's top_rule lives at the row
/// immediately above the input prompt `>`, and reads as a row full of
/// `─` (or at least starts with `─`). The bug renders this row blank
/// because `emit_body_line_inner` wrote the body row + LF directly to
/// the terminal (advancing cursor past footer_top), then the next
/// paint's cell-diff suppressed the top_rule emit on the rows whose
/// prev_cells still held the (now-stale) menu content from before the
/// close.
#[test]
fn retained_top_rule_visible_after_menu_close_and_body_push() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Step 1: baseline InputPrompt, no menu.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Step 2: open the slash menu (4 items, mirrors /model entry).
    let items: Vec<(String, String)> = vec![
        ("model".into(), "Switch model".into()),
        ("provider".into(), "Add provider".into()),
        ("session".into(), "New session".into()),
        ("resume".into(), "Resume session".into()),
    ];
    r.render(UiLine::InputPrompt {
        buf: "/model".into(),
        cursor_byte: 6,
        menu: Some(MenuPayload {
            items: items.clone(),
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Step 3a: user selects an item — menu closes via InputPrompt with
    // menu=None. State is updated but we DON'T flush_deferred yet —
    // in the real /model path the slash-handler immediately follows
    // up with the "已切换到 …" body row in the same event_loop tick.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });

    // Step 3b: slash handler emits the confirmation body row. This
    // is the line the user actually saw on screen.
    r.render(UiLine::CommandOutput(
        "  已切换到 JeikCode-deepseek-v4-flash · deepseek-v4-flash\n".into(),
    ));

    // Step 4: coalesce + paint + drain.
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Post-condition: locate the input-prompt row (the one starting
    // with the chevron) and assert the row IMMEDIATELY ABOVE it is a
    // full-width rule. With unicode + colors enabled, the chevron is
    // '❯'. Pad column varies, so we search the whole grid.
    let prompt_row = (0..h as usize)
        .find(|&row| {
            let text = vterm.row_text(row);
            text.contains('\u{276f}')
        })
        .unwrap_or_else(|| {
            panic!(
                "no prompt-bearing row found post-menu-close;\ndump:\n{}",
                vterm.dump()
            )
        });
    assert!(
        prompt_row >= 1,
        "prompt row {} has no row above it for top_rule;\ndump:\n{}",
        prompt_row,
        vterm.dump()
    );
    let top_rule_row = prompt_row - 1;
    let dashes = (0..w as usize)
        .filter(|&c| vterm.cell_at(top_rule_row, c).ch == '\u{2500}')
        .count();
    assert!(
        dashes >= (w as usize / 2),
        "top_rule above prompt row {} (i.e. row {}) is blank/short — only {} '─' dashes.\n\
             top_rule row text: {:?}\n\
             dump:\n{}",
        prompt_row,
        top_rule_row,
        dashes,
        vterm.row_text(top_rule_row),
        vterm.dump()
    );
}

/// Regression: body rows painted via `paint_body_into_cells` were
/// only writing `clipped.len()` cells into `screen.cells[i]`, leaving
/// the trailing `[clipped.len(), width)` columns untouched. The diff
/// against `prev_cells` then emitted blanks correctly... in theory.
///
/// In practice — and only when the body overflows the visible cap so
/// `emit_body_line_inner`'s scroll-then-shift_prev_up path runs — the
/// shift rotates `prev_cells` such that the new logical body row's
/// slot in `prev_cells` holds the SAME body row's content from the
/// last frame (the prior row shifted into its position is its own
/// previous representation). So the diff sees "row content
/// unchanged" for the slot and emits zero patches for it — including
/// no blanks for the trailing columns that the body row never wrote.
///
/// When the body line is then REPLACED with shorter content (e.g.
/// `commit_inflight_tool` swapping a wrapped 3-row spinner for a
/// single committed row; the spinner row was 60-cols wide, the
/// commit row is 24-cols), the right-edge fragment of the old row
/// stays on the physical terminal because no blank patches were
/// emitted for those columns.
///
/// Reproduction here is more direct: push a LONG body row, paint;
/// then directly replace `body_lines.last()` with a SHORT row (the
/// same shape `push_or_update_live_spinner`'s in-place update does),
/// re-paint, and verify the right edge of the row is BLANK in the
/// vterm grid — not the trailing fragment of the long row.
#[test]
fn retained_short_row_replacing_long_row_clears_trailing_cells_via_vterm() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Frame 1: seed the footer.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Push a LONG body row that fits on a single terminal row
    // (body width on an 80-col terminal with no scrollbar is 80 - 4
    // = 76 cells after `push_body_text`'s PAD_COL=2 padding on each
    // side; pick a payload that lands a unique trailing marker near
    // the right edge so we can spot it later).
    let long_marker = "ENDMARKER";
    let long_payload = format!("write(/long/path/to/file.md) {}", long_marker);
    // Sanity: ensure the payload fits in a single body row so we
    // don't accidentally land the marker on a wrapped second row.
    assert!(
        long_payload.len() <= (w as usize - 2 * 2),
        "long payload must fit one body row to make the test deterministic"
    );
    r.render(UiLine::CommandOutput(long_payload.clone()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Locate the body row that holds our long content on the
    // physical terminal grid.
    let body_height = r.body_bottom_row() as usize;
    let long_screen_row = (0..body_height)
            .find(|&row_0idx| vterm.row_text(row_0idx).contains(long_marker))
            .unwrap_or_else(|| {
                panic!(
                    "long row should be visible in vterm\nbody_height={}, body_lines.len()={}\ndump:\n{}",
                    body_height,
                    r.body_lines.len(),
                    vterm.dump()
                )
            });

    // Replace the in-memory body row with a SHORTER row and re-paint
    // via the normal paint pipeline. (Mirrors the shape of
    // `commit_inflight_tool` and similar paths that swap a long
    // wrapped row for a short committed one without going through
    // emit_body_line_inner / EL erase.)
    let short = {
        let mut row: Vec<Cell> = Vec::new();
        push_str_cells(&mut row, "  write(file.md)", &CellStyle::default());
        row
    };
    if let Some(last) = r.body_lines.last_mut() {
        *last = short;
    }
    // Mark dirty so the next flush actually runs paint_frame.
    r.dirty = true;
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Assert: the marker from the long row must be GONE from the
    // physical terminal — the trailing cells where it lived must
    // have been blanked by the paint cycle.
    let row_text = vterm.row_text(long_screen_row);
    assert!(
        !row_text.contains(long_marker),
        "ghost fragment {:?} still on screen at row {}\nrow text: {:?}\ndump:\n{}",
        long_marker,
        long_screen_row,
        row_text,
        vterm.dump()
    );
}

/// Regression for the ghost-row-tail bug seen in the user
/// screenshot. The root cause is a multi-step interaction:
///   1. A body row is painted with LONG content. The cell-diff
///      emits the LONG cells; after the swap, `prev_cells` holds
///      `[LONG content][trailing blanks]` and physical terminal
///      mirrors that exactly.
///   2. Something invokes `screen.invalidate()` (or a path that
///      effectively zeroes the relevant `prev_cells` rows) — the
///      cell-diff cache now claims "no content anywhere", but the
///      physical terminal is unchanged.
///   3. The body row is replaced with SHORTER content and the
///      next paint runs. `paint_body_into_cells` only writes the
///      short cells into `screen.cells[i][0..short_len]`, leaving
///      `cells[i][short_len..w]` blank from `screen.clear()`.
///   4. The diff for trailing cols sees `cells = blank` and
///      `prev_cells = blank` (post-invalidate) → no patch emitted.
///      Physical terminal STILL holds `[LONG content tail]` at
///      those cols → user sees `[SHORT][ghost trail of LONG]`.
///
/// `paint_body_into_cells` must pad each body row to the
/// effective body width before `draw_row` and the invalidate
/// callers must physically erase the affected rows; together this
/// keeps cells / prev_cells / terminal byte-aligned across the
/// invalidate-then-shrink boundary.
#[test]
fn retained_paint_body_clears_trailing_after_invalidate_with_shorter_row_via_vterm() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Seed the footer.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Frame 1: push a LONG body row through the normal paint path.
    let long_marker = "LONG_TAIL_ZZZ";
    let mut long_row: Vec<Cell> = Vec::new();
    push_str_cells(
        &mut long_row,
        &format!("body_payload {}", long_marker),
        &CellStyle::default(),
    );
    // Extend to a near-full-width payload so the marker lands well
    // past where any subsequent short row would reach.
    let target_len = (w as usize).saturating_sub(2);
    while long_row.iter().map(|c| c.width as usize).sum::<usize>() < target_len {
        long_row.push(Cell {
            ch: 'X',
            style: CellStyle::default(),
            width: 1,
        });
    }
    r.push_body_row(long_row);
    r.dirty = true;
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Locate the row on the physical grid.
    let body_height = r.body_bottom_row() as usize;
    let long_screen_row = (0..body_height)
            .find(|&row_0idx| vterm.row_text(row_0idx).contains(long_marker))
            .unwrap_or_else(|| {
                panic!(
                    "long row should be visible in vterm\nbody_lines.len()={} body_height={}\ndump:\n{}",
                    r.body_lines.len(),
                    body_height,
                    vterm.dump()
                )
            });

    // Frame 2: simulate the invalidate-then-shrink sequence the
    // bug requires. `commit_inflight_tool` / `refresh_welcome_banner`
    // both call `screen.invalidate()` to force a cold-start repaint
    // — verify the bug class by invoking invalidate directly so the
    // test isolates the rendering invariant (not the specific
    // caller).
    r.screen.invalidate();
    // Replace `body_lines.last()` with a much shorter row.
    let mut short_row: Vec<Cell> = Vec::new();
    push_str_cells(&mut short_row, "tiny", &CellStyle::default());
    if let Some(last) = r.body_lines.last_mut() {
        *last = short_row;
    }
    r.dirty = true;
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The trailing cells must be blank — no ghost trail from the
    // LONG row.
    let after = vterm.row_text(long_screen_row);
    assert!(
        !after.contains(long_marker),
        "trailing fragment {:?} survived at row {} after invalidate+shrink: {:?}\ndump:\n{}",
        long_marker,
        long_screen_row,
        after,
        vterm.dump()
    );
    let right_edge = vterm.cell_at(long_screen_row, (w - 5) as usize);
    assert_eq!(
        right_edge.ch,
        ' ',
        "right-edge cell at row {} col {} should be blank, got {:?}\ndump:\n{}",
        long_screen_row,
        w - 5,
        right_edge,
        vterm.dump()
    );
}

/// Variant of the test above that DIRECTLY exercises the
/// `paint_body_into_cells` short-row-after-long-row case at the
/// screen.cells layer (no `body_lines.last_mut()` shenanigans),
/// driving the paint pipeline twice via `flush_deferred()`
/// against a body_lines slot whose content was just shortened.
#[test]
fn retained_paint_body_short_row_clears_trailing_cells_via_vterm() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Seed the footer.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Push a long body row directly. Use a uniquely identifiable
    // tail marker.
    let long_marker = "RIGHT_EDGE_TAIL_ZZZ";
    let mut long_row: Vec<Cell> = Vec::new();
    push_str_cells(
        &mut long_row,
        &format!("short_payload {}", long_marker),
        &CellStyle::default(),
    );
    // Force the row to be exactly the full effective body width by
    // padding with trailing spaces — same shape a CommandOutput row
    // would have when it exhausts the wrap budget. This is the case
    // where prev_cells would otherwise be wide enough that the diff
    // sees changes across the WHOLE row when we shorten.
    let target_len = (w as usize).saturating_sub(2 * 2);
    while long_row.iter().map(|c| c.width as usize).sum::<usize>() < target_len {
        long_row.push(Cell {
            ch: 'X',
            style: CellStyle::default(),
            width: 1,
        });
    }
    r.push_body_row(long_row);
    r.dirty = true;
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The long row should be on the screen.
    let body_height = r.body_bottom_row() as usize;
    let long_screen_row = (0..body_height)
            .find(|&row_0idx| vterm.row_text(row_0idx).contains(long_marker))
            .unwrap_or_else(|| {
                panic!(
                    "long row should be visible in vterm\nbody_lines.len()={} body_height={}\ndump:\n{}",
                    r.body_lines.len(),
                    body_height,
                    vterm.dump()
                )
            });

    // Replace `body_lines.last()` with a much shorter row.
    let mut short_row: Vec<Cell> = Vec::new();
    push_str_cells(&mut short_row, "tiny", &CellStyle::default());
    if let Some(last) = r.body_lines.last_mut() {
        *last = short_row;
    }
    r.dirty = true;
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The trailing cells of long_screen_row must be wiped.
    let after = vterm.row_text(long_screen_row);
    assert!(
        !after.contains(long_marker),
        "trailing fragment {:?} survived at row {}: {:?}\ndump:\n{}",
        long_marker,
        long_screen_row,
        after,
        vterm.dump()
    );
    // Also: cells past the short row's content should be SPACE.
    let cell_at_right_edge = vterm.cell_at(long_screen_row, (w - 5) as usize);
    assert_eq!(
        cell_at_right_edge.ch,
        ' ',
        "right-edge cell at row {} col {} should be blank, got {:?}\ndump:\n{}",
        long_screen_row,
        w - 5,
        cell_at_right_edge,
        vterm.dump()
    );
}

/// Auto-copy is OFF by default: a completed code block must NOT hijack the
/// clipboard nor emit the "copied" hint unless the user opted in. The gate
/// short-circuits BEFORE consuming the code-block source, so the source is
/// left untouched — a deterministic, clipboard-independent proof no copy was
/// attempted. Regression guard for the #699 auto-copy that silently clobbered
/// the user's clipboard on every code-block reply.
#[test]
fn auto_copy_off_by_default_makes_no_copy_attempt() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.md_state.last_code_block_source = Some("cargo build --release".into());
    assert!(
        r.maybe_auto_copy_hint().is_none(),
        "auto-copy OFF by default → no hint"
    );
    assert!(
        r.md_state.last_code_block_source.is_some(),
        "OFF must not even consume the source — no clipboard write attempted"
    );
}

/// End-to-end companion to `auto_copy_fires_for_single_code_block_reply`:
/// the SAME single-block reply that WOULD be copy-eligible must produce NO
/// copy when auto-copy is off (the default). This is the exact user-reported
/// scenario — a single-block reply silently clobbering the clipboard — now
/// suppressed by default.
#[test]
fn auto_copy_off_by_default_single_block_not_copied() {
    let (mut r, _buf) = new_capturing(80, 24);
    // No set_auto_copy_enabled → default OFF.
    let stream = "here is the snippet:\n\
                      ```\nthe only block\n```\n\
                      thanks\n";
    r.render(UiLine::AssistantText(stream.into()));
    r.render(UiLine::TurnComplete);
    assert_eq!(
        copy_hint_count(&r),
        0,
        "default-OFF must not auto-copy even a single-block reply"
    );
}

// (The "enabled → single block copies" case is covered end-to-end by
// `auto_copy_fires_for_single_code_block_reply` below, which opts in first.)

/// Defense-in-depth: no cell in a Java code block (after the full
/// `AssistantText` → `flush_assistant_remainder` →
/// `push_markdown_body` → `parse_markdown_to_cells` pipeline) may
/// carry `style.reverse == true`. This is the guard against any
/// future change that lets reverse-video bleed onto syntax-
/// highlighted code (the "green background blocks" symptom the user
/// reported when a stray SGR 7 from earlier output couldn't be
/// cleared by the historical `theme::RESET = "\x1b[23;39m"` — that
/// only cleared italic + fg, not reverse. `RESET` has since been
/// promoted to a full SGR 0 reset; see
/// `markdown_stream_does_not_leak_reverse_across_tokens` below for
/// the unit-level proof.).
///
/// Current code already passes this — none of the syntect, markdown,
/// or render paths emit SGR 7 onto body cells; the test exists as
/// a regression net so any future addition of `\x1b[7m` upstream
/// of `parse_markdown_to_cells` trips here instead of silently
/// rendering reverse-video on every code-block cell.
// Auto-copy should fire ONLY when the whole reply is essentially a SINGLE
// fenced code block. A long answer that happens to contain several
// illustrative ``` blocks must NOT auto-copy: each per-block copy clobbers
// the system clipboard (last block wins) and spams a "代码块已复制" hint —
// the user-reported side-effect. The copy tier tries arboard first (so OSC52
// is not always emitted); the locale-independent signal that a copy DID
// happen is the "📋" hint row pushed into the body on success (both the zh
// and en `CodeBlockCopied` strings start with 📋).
fn copy_hint_count(r: &RetainedRenderer<CapturingSink>) -> usize {
    r.body_lines
        .iter()
        .filter(|row| row.iter().any(|c| c.ch == '📋'))
        .count()
}

#[test]
fn auto_copy_skips_multi_code_block_reply() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.set_auto_copy_enabled(true); // opt-in, so this tests the block-COUNT gate
    let stream = "intro\n\
                      ```\nblock one\n```\n\
                      middle\n\
                      ```\nblock two\n```\n\
                      end\n\
                      ```\nblock three\n```\n";
    r.render(UiLine::AssistantText(stream.into()));
    r.render(UiLine::TurnComplete);
    assert_eq!(
        copy_hint_count(&r),
        0,
        "a reply with 3 fenced code blocks must NOT auto-copy any of them"
    );
}

#[test]
fn auto_copy_fires_for_single_code_block_reply() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.set_auto_copy_enabled(true); // opt-in (#699: auto-copy is OFF by default)
    let stream = "here is the snippet:\n\
                      ```\nthe only block\n```\n\
                      thanks\n";
    r.render(UiLine::AssistantText(stream.into()));
    r.render(UiLine::TurnComplete);
    assert_eq!(
        copy_hint_count(&r),
        1,
        "a reply with exactly ONE fenced code block must auto-copy it exactly once"
    );
}

#[test]
fn auto_copy_skips_unclosed_code_block() {
    // Latent bug: an unclosed fence (model never wrote the closing ```), or a
    // block prematurely finalized mid-stream (tool interleave), must NOT be
    // auto-copied — it's incomplete. Only a properly-CLOSED fence counts.
    let (mut r, _buf) = new_capturing(80, 24);
    r.set_auto_copy_enabled(true); // opt-in, so this tests the CLOSED-fence gate
    let stream = "text\n```\nunclosed block content\n";
    r.render(UiLine::AssistantText(stream.into()));
    r.render(UiLine::TurnComplete);
    assert_eq!(
        copy_hint_count(&r),
        0,
        "an unclosed (incomplete) code block must NOT auto-copy"
    );
}

#[test]
fn retained_java_code_block_has_no_reverse_video_cells() {
    let (mut r, _buf) = new_capturing(80, 24);
    let stream = "Here is some Java:\n\
                     \n\
                     ```java\n\
                     int[] arr = {0, 1, 4, 3};\n\
                     String s = null;\n\
                     void foo(int x, Object y) { return null; }\n\
                     ```\n\
                     \n\
                     Closing prose.\n";
    r.render(UiLine::AssistantText(stream.into()));
    r.render(UiLine::AssistantLineBreak);

    let mut reverse_cells: Vec<(usize, usize, char)> = Vec::new();
    for (row_idx, row) in r.body_lines.iter().enumerate() {
        for (col_idx, cell) in row.iter().enumerate() {
            if cell.style.reverse {
                reverse_cells.push((row_idx, col_idx, cell.ch));
            }
        }
    }
    assert!(
        reverse_cells.is_empty(),
        "no body cell from a syntax-highlighted code block may carry \
             reverse-video — found {:?}. The class of bug this guards: \
             SGR 7 leaks in from earlier output and the highlighter's \
             RESET (`\\x1b[23;39m`) doesn't clear reverse, so the entire \
             code block renders with swapped fg/bg (green-on-default for \
             string tokens, etc.).",
        reverse_cells,
    );
}

/// Unit-level regression for the `theme::RESET` under-clearing bug.
///
/// Pre-fix `RESET` was `\x1b[23;39m` (italic-off + default-fg only).
/// When upstream UI chrome (footer approval chip, top-rule session
/// pill, etc.) emitted `\x1b[7m` and never explicitly disabled it
/// with SGR 27, the working `style` inside `parse_markdown_to_cells`
/// carried `reverse=true` across token boundaries. The highlighter's
/// per-token RESET could not clear it, so subsequent token cells
/// (Number, String, etc.) were baked with `style.reverse == true` —
/// rendering as solid coloured blocks on Terminal.app (Terminal.app
/// honours SGR state more strictly than iTerm2, which is why the
/// bug was Terminal.app-specific even though the bytes were wrong
/// everywhere).
///
/// This test directly drives `parse_markdown_to_cells` with the
/// exact pattern that triggered the leak: turn reverse ON, write
/// some text, hit the highlighter's `RESET`, then write a tinted
/// Number token. Post-fix (`RESET = "\x1b[0m"`), the Number cell
/// must have `style.reverse == false`. Pre-fix, this assertion
/// trips because reverse=true leaks past the partial RESET.
#[test]
fn markdown_stream_does_not_leak_reverse_across_tokens() {
    // Pattern: reverse-ON, "Y", theme::RESET, then a Number token
    // wrapped with truecolor open + theme::RESET close — mirrors how
    // a footer approval chip's reverse state could leak into a
    // syntect-highlighted code block.
    let stream = format!(
        "\x1b[7mY{reset}\x1b[38;2;209;154;102m42{reset}",
        reset = crate::highlight::theme::RESET,
    );

    let lines = parse_markdown_to_cells(&stream);
    assert_eq!(lines.len(), 1, "expected single line, got {:?}", lines);
    let row = &lines[0];

    // Find the Number-token cells (chars '4' and '2').
    let number_cells: Vec<&Cell> = row.iter().filter(|c| c.ch == '4' || c.ch == '2').collect();
    assert_eq!(
        number_cells.len(),
        2,
        "expected the two Number-token cells, got row: {:?}",
        row,
    );

    for cell in &number_cells {
        assert!(
            !cell.style.reverse,
            "Number-token cell {:?} must NOT carry reverse=true — \
                 the highlighter's RESET must fully clear SGR state \
                 (including SGR 7 reverse) emitted upstream. If this \
                 fires, `theme::RESET` likely regressed back to a partial \
                 close like `\\x1b[23;39m` that only clears italic + fg.",
            cell,
        );
    }

    // Sanity: the leading "Y" cell DOES carry reverse — confirms the
    // SGR 7 actually took effect and the test isn't trivially green
    // because reverse never made it into the style stream.
    let y_cell = row
        .iter()
        .find(|c| c.ch == 'Y')
        .expect("expected the leading reverse-Y cell, got row: {:?}");
    assert!(
        y_cell.style.reverse,
        "control: the upstream `Y` cell must carry reverse=true so we \
             know the SGR 7 entered the style stream. If THIS fires, the \
             test setup is broken — not the fix.",
    );
}

/// Regression: end-of-turn burst over the overflow boundary used to
/// duplicate every overflow-pushed row on the physical terminal.
///
/// Real-world repro (user screenshot):
///   "以上就是 Java 语法高亮的完整速查……"   ← duplicated
///   "以上就是 Java 语法高亮的完整速查……"
///   "✓ Done · 1 轮 · 0 工具 · …"           ← duplicated
///   "✓ Done · 1 轮 · 0 工具 · …"
///
/// Mechanism: `emit_body_line_inner` direct-wrote the new body row
/// at row `footer_top_1idx = cap + 1` (one row BELOW where the body
/// tail should actually live after the bottom-LF scroll shifted the
/// footer up by 1). The follow-up `paint_frame` cell-diff then
/// painted the same row at row `cap` (correct). The ghost write at
/// `cap + 1` survived because successive overflow pushes shifted it
/// up into the visible body region, and the cell-diff couldn't
/// erase the ghost glyphs at columns where `prev_cells` (post
/// `shift_prev_up`) and `cells` (post `paint_body_into_cells`)
/// both held blanks — the bug class `850a8a47` flagged for blank-
/// cell diff suppression, applied here to "stale glyph from earlier
/// emit's wrong-row write" instead of "stale reverse-video bit".
///
/// Test: simulate the burst (final assistant paragraph + 3-row
/// TurnSeparator), confirm each marker text appears EXACTLY once
/// in the visible body region. Pre-fix this asserts at 2x; post-
/// fix it stays at 1x.
#[test]
fn retained_overflow_burst_does_not_duplicate_tail_rows() {
    let w: u16 = 80;
    let h: u16 = 12;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    let cap = (h as usize).saturating_sub(r.current_footer_rows());

    // Fill body exactly to cap with filler so the upcoming burst
    // is guaranteed to ride the overflow branch every push.
    for i in 0..cap {
        r.render(UiLine::AssistantText(format!("filler {}\n", i)));
    }
    r.flush_deferred();
    buf.lock().unwrap().clear();

    // Burst: final paragraph chunk (line-terminated so it flushes
    // inside `flush_assistant_lines`) + TurnSeparator (which pushes
    // three rows: blank spacer / rule_with_label / blank spacer).
    // No `flush_deferred` between pushes so the cell-diff sees the
    // accumulated `shift_prev_up`/`invalidate_rows_from` state ALL
    // AT ONCE — exactly how a real end-of-turn burst arrives.
    r.render(UiLine::AssistantText("ENDPARA_UNIQUE\n".into()));
    r.render(UiLine::TurnSeparator {
        label: "DONE_LABEL_UNIQUE".into(),
        duration: None,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Count occurrences on the entire screen (body + footer). The
    // duplicate ghost lands in the body region, never on a footer
    // row — but we scan the whole screen so a regression that
    // displaces the dup elsewhere still trips this test.
    let count = |needle: &str| -> usize {
        (0..h as usize)
            .filter(|&row_0idx| vterm.row_text(row_0idx).contains(needle))
            .count()
    };
    let occ_para = count("ENDPARA_UNIQUE");
    let occ_label = count("DONE_LABEL_UNIQUE");
    assert_eq!(
        occ_para,
        1,
        "ENDPARA_UNIQUE must appear EXACTLY once after end-of-turn \
             overflow burst (found {}). Pre-fix this was 2 — the \
             overflow direct-write landed at row cap+1 (one below the \
             body tail) and the follow-up cell-diff painted the same \
             row at cap; the ghost at cap+1 then got shifted up into \
             the visible body region by successive overflow pushes.\ndump:\n{}",
        occ_para,
        vterm.dump()
    );
    assert_eq!(
        occ_label,
        1,
        "DONE_LABEL_UNIQUE must appear EXACTLY once after end-of-turn \
             overflow burst (found {}). See ENDPARA_UNIQUE assertion \
             above for the mechanism.\ndump:\n{}",
        occ_label,
        vterm.dump()
    );
}

/// Regression: `/resume` replay calls `reset()` then direct-writes
/// historical rows via `emit_body_line_inner` BEFORE the next
/// `paint_frame` tick. Pre-fix, `reset()` rebuilt `screen` with a
/// fresh blank `prev_cells` AND blank `cells` but left
/// `physical_dirty = false`, so the first post-reset render_diff
/// skipped the cold-start CUP+EL preamble. Stale-column glyphs
/// from the replay direct-writes then survived in the physical
/// terminal — the cell-diff saw `prev_blank == new_blank` at
/// trailing columns and emitted no patch — and the next streaming
/// overflow burst ghosted those fragments into the visible body,
/// producing duplicated tail rows ONLY after `/resume` (never
/// after `/new`, whose `body_lines` starts empty so no replay
/// direct-writes have populated the physical terminal).
///
/// Fix: `reset()` ends with `screen.invalidate()` so the next
/// `render_diff` begins with the cold-start preamble (per-row
/// CUP+EL across every row) and wipes everything before patches
/// land. From that point on `prev_cells` correctly mirrors
/// physical and the existing db346457 overflow-target fix works
/// for resumed sessions the same way it does for fresh ones.
///
/// We test the contract at the byte-stream level: after `reset()`,
/// the next `render_diff` MUST emit the per-row CUP+EL preamble.
/// This mirrors `screen::tests::invalidate_prepends_per_row_clear_on_next_diff`
/// but at the renderer boundary (the public reset API), so a
/// future refactor that drops the `invalidate()` call here can't
/// silently regress the contract by relying on Screen-internal
/// invariants the renderer never enforced.
#[test]
fn retained_post_reset_replay_then_burst_does_not_duplicate_tail() {
    let w: u16 = 40;
    let h: u16 = 8;
    let (mut r, buf) = new_capturing(w, h);

    // Warm the renderer: push some body content + paint so
    // `prev_cells` is NOT all-blank when reset() runs. Without
    // this the bug is hidden — Screen::new() already starts with
    // blank prev_cells, so a "no invalidate" reset wouldn't show
    // any difference on the FIRST post-reset diff. Real-world
    // /resume always runs against a populated prev_cells (the
    // pre-resume session painted something), so the warm-up is
    // load-bearing for reproducing the bug class.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("pre-resume content\n".into()));
    r.flush_deferred();
    buf.lock().unwrap().clear();

    // /resume hard reset. Pre-fix this rebuilt Screen with
    // `physical_dirty = false`; post-fix it ends with
    // `screen.invalidate()` so the next diff cold-starts.
    r.reset();

    // Simulate replay phase: push one body row + render the
    // prompt so paint_frame has something to draw. The exact
    // content doesn't matter for the cold-start assertion — we
    // just need to reach `flush_deferred → paint_frame →
    // render_diff` so the first post-reset diff actually runs.
    r.set_suppress_auto_copy(true);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("replay row 0\n".into()));

    // Snapshot the buffer right before the first post-reset
    // paint so we can isolate render_diff's output (the
    // direct-write emits from `emit_body_line_inner` above also
    // live in `buf` but we want to assert only on what
    // render_diff produces — that's where the cold-start
    // preamble must appear).
    let pre_paint_len = buf.lock().unwrap().len();

    // First post-reset paint tick.
    r.flush_deferred();

    // Inspect the bytes emitted by the first post-reset
    // render_diff. Pre-fix, `physical_dirty` was false so
    // render_diff skipped its cold-start preamble and produced
    // ONLY cell-diff patches. Post-fix, every row must be
    // preceded by `CUP(row,1) + EL` somewhere in the output.
    let post_paint = {
        let g = buf.lock().unwrap();
        g[pre_paint_len..].to_vec()
    };
    let post_paint_str = String::from_utf8_lossy(&post_paint);

    // The cold-start preamble emits per-row CUP+EL for every row
    // from 1..=h. Asserting on all of them makes the test robust
    // against a partial regression (e.g. someone replacing the
    // loop with a `\x1b[2J` would fail this just like dropping
    // invalidate() entirely would).
    for row in 1..=(h as usize) {
        let needle = format!("\x1b[{};1H\x1b[K", row);
        assert!(
            post_paint_str.contains(&needle),
            "first render_diff after reset() must emit cold-start CUP+EL \
                 for row {} (pre-fix: physical_dirty=false → preamble skipped \
                 → stale replay direct-write glyphs survive → next overflow \
                 ghosts them into visible body as duplicated tail).\nbytes: {:?}",
            row,
            post_paint_str
        );
    }
}

/// REGRESSION (`/resume` flicker): replaying a session re-emits the
/// whole transcript through the append-only direct-stdout path —
/// `reset()` blanks the screen, then every historical row goes out via
/// `emit_body_line_inner` (CUP+EL+cells+LF), LF-scrolling rows into
/// native scrollback. Each overflow scroll also makes the render
/// worker repaint the footer (`take_pending_scroll_flush` →
/// `flush_deferred`). Pre-fix, the `reset()` blank flushed entirely
/// OUTSIDE any DECSET 2026 envelope, and every one of those footer
/// repaints emitted its OWN `?2026h…?2026l` — so the terminal visibly
/// blanked and then re-scrolled the history (the user-reported flash).
///
/// Fix: `replay_session` brackets the whole sequence in ONE
/// synchronized envelope via `begin_sync()` / `end_sync()`, and while
/// that batch is open `render_diff` SUPPRESSES its per-frame envelope
/// (a nested `?2026l` would end the batch early). Contract, asserted at
/// the byte-stream level: across a full replay — including viewport
/// overflow and per-row footer repaints — the output contains EXACTLY
/// ONE `?2026h` (at the very start, so nothing paints before it) and
/// EXACTLY ONE `?2026l` (at the very end, after the final frame lands).
#[test]
fn replay_sync_batch_emits_single_2026_envelope_even_with_overflow() {
    let w: u16 = 40;
    let h: u16 = 8;
    let (mut r, buf) = new_capturing(w, h);

    // Warm prev_cells so reset() + the first diff have real work
    // (mirrors a populated pre-resume session — see
    // `retained_post_reset_replay_then_burst_does_not_duplicate_tail`).
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("pre-resume content\n".into()));
    r.flush_deferred();
    buf.lock().unwrap().clear();

    // Drive the same call shape `replay_session` uses: one synchronized
    // batch around reset() + the body re-emit + the trailing prompt.
    // 16 rows on an 8-row terminal guarantees viewport overflow, so
    // `emit_body_line_inner` LF-scrolls and the per-row footer repaint
    // (`flush_deferred` after each row, mimicking the worker) runs —
    // the exact multi-envelope failure mode.
    r.begin_sync();
    r.set_suppress_auto_copy(true);
    r.reset();
    for i in 0..16 {
        r.render(UiLine::AssistantText(format!("replay row {i}\n")));
        r.flush_deferred();
    }
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    r.end_sync();

    let out = {
        let g = buf.lock().unwrap();
        String::from_utf8_lossy(&g).into_owned()
    };
    let opens = out.matches("\x1b[?2026h").count();
    let closes = out.matches("\x1b[?2026l").count();
    assert_eq!(
        opens, 1,
        "replay must open exactly ONE synchronized envelope (no nested \
             per-frame BSU), got {opens}.\nbytes: {:?}",
        out
    );
    assert_eq!(
        closes, 1,
        "replay must close exactly ONE synchronized envelope, got {closes}.\nbytes: {:?}",
        out
    );
    // The single envelope must bracket EVERYTHING: BSU is the very
    // first byte (nothing — not even reset()'s blank — paints before
    // it) and ESU is the very last (emitted after the final frame).
    assert!(
        out.starts_with("\x1b[?2026h"),
        "stream must open with BSU so the reset() blank never shows: {:?}",
        out
    );
    assert!(
        out.ends_with("\x1b[?2026l"),
        "stream must close with ESU after the final paint: {:?}",
        out
    );
}

#[test]
fn initial_history_replay_emits_only_bounded_tail_but_keeps_full_model() {
    let (mut r, buf) = new_capturing(40, 12);
    buf.lock().unwrap().clear();
    r.set_history_replay_max_rows(Some(3));

    r.begin_initial_history_replay();
    for i in 0..10 {
        r.render(UiLine::CommandOutput(format!("history-row-{i}")));
    }
    assert!(buf.lock().unwrap().is_empty());
    r.end_initial_history_replay();

    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(!out.contains("history-row-0"), "old prefix leaked: {out:?}");
    assert!(out.contains("history-row-9"), "newest row missing: {out:?}");
    assert!(r.body_lines.len() > 3, "retained model must stay complete");
    let semantic_text = r
        .body_log
        .iter()
        .filter_map(|line| match line {
            UiLine::CommandOutput(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert!(semantic_text.contains("history-row-0"));
    assert!(semantic_text.contains("history-row-9"));
    assert_eq!(r.body_lines.len().saturating_sub(r.scrolled_off), 3);
}

#[test]
fn resize_reuses_history_replay_cap_instead_of_replaying_full_prefix() {
    let (mut r, buf) = new_capturing(40, 12);
    r.set_history_replay_max_rows(Some(3));
    for i in 0..10 {
        r.render(UiLine::User(format!("resize-history-{i}")));
    }
    r.flush_deferred();
    buf.lock().unwrap().clear();

    r.on_resize(41, 12);

    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(
        !out.contains("resize-history-0"),
        "old prefix leaked: {out:?}"
    );
    assert!(
        out.contains("resize-history-9"),
        "newest row missing: {out:?}"
    );
    assert_eq!(r.body_lines.len().saturating_sub(r.scrolled_off), 3);
}

/// Windows resize footer-duplication regression: `on_resize` must call
/// `screen.invalidate()` after rebuilding the Screen so the repaint
/// cold-starts with a per-row CUP+EL preamble — like `reset()` and
/// `resume_from_external()` already do.
///
/// REGRESSION (resize flicker — sibling of the `/resume` fix): `on_resize`
/// wipes the screen and re-emits the visible body tail via direct stdout
/// writes (`retained.rs` wipe + `emit`), all OUTSIDE the DECSET 2026
/// envelope, before a final synchronized `paint_frame`. Pre-fix the
/// terminal visibly blanked then re-stamped the body unsynchronized on
/// every resize. Fix: bracket the whole `on_resize` body in ONE outer 2026
/// envelope and suppress the inner `render_diff`'s own envelope so it can't
/// nest. Contract: the resize byte stream opens with EXACTLY ONE `?2026h`
/// (the very first byte, before the wipe) and closes with EXACTLY ONE
/// `?2026l` (the very last, after the final paint).
#[test]
fn on_resize_emits_single_2026_envelope() {
    let (mut r, buf) = new_capturing(40, 10);
    // Populate body + paint so the resize has real content to re-emit.
    for i in 0..6 {
        r.render(UiLine::AssistantText(format!("line {i}\n")));
    }
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    buf.lock().unwrap().clear();

    // Height change → real resize work (wipe + body re-emit + paint).
    r.on_resize(40, 8);

    let out = {
        let g = buf.lock().unwrap();
        String::from_utf8_lossy(&g).into_owned()
    };
    let opens = out.matches("\x1b[?2026h").count();
    let closes = out.matches("\x1b[?2026l").count();
    assert_eq!(
        opens, 1,
        "resize must open exactly ONE envelope (no nested per-frame BSU), \
             got {opens}.\nbytes: {:?}",
        out
    );
    assert_eq!(
        closes, 1,
        "resize must close exactly ONE envelope, got {closes}.\nbytes: {:?}",
        out
    );
    assert!(
        out.starts_with("\x1b[?2026h"),
        "resize must open with BSU so the wipe never shows unsynchronized: {:?}",
        out
    );
    assert!(
        out.ends_with("\x1b[?2026l"),
        "resize must close with ESU after the final paint: {:?}",
        out
    );
}

#[test]
fn retained_resize_does_not_duplicate_partial_assistant_line() {
    let (mut r, _buf) = new_capturing(40, 10);

    r.render(UiLine::AssistantText("partial".into()));

    r.on_resize(42, 10);
    r.on_resize(44, 10);

    assert_eq!(r.body_log.len(), 1, "unexpected body_log: {:?}", r.body_log);
    let UiLine::AssistantText(text) = &r.body_log[0] else {
        panic!("expected AssistantText entry, got {:?}", r.body_log);
    };
    assert_eq!(
        text, "partial",
        "resize must not append assistant_line_buf into body_log again; \
             AssistantText chunks are already logged before they enter the line buffer"
    );
}

/// A streaming reply that never emits a newline (hung keep-alive / one giant
/// single line) must not grow `assistant_line_buf` without bound — that was an
/// OOM → `panic=abort` (Windows "stack-based buffer overrun"). The >1 MiB cap
/// force-flushes the partial, keeping the buffer bounded.
#[test]
fn assistant_line_buf_capped_on_newlineless_stream() {
    let (mut r, _buf) = new_capturing(40, 10);
    let chunk = "x".repeat(100 * 1024); // 100 KiB, NO newline
    for _ in 0..30 {
        r.render(UiLine::AssistantText(chunk.clone())); // ~3 MiB total, no '\n'
    }
    assert!(
        r.assistant_line_buf.len() <= ASSISTANT_LINE_BUF_MAX + chunk.len(),
        "assistant_line_buf must stay bounded (cap+one chunk), got {}",
        r.assistant_line_buf.len()
    );
}

#[test]
fn stream_chunk_extracts_complete_prefix_and_keeps_partial_tail() {
    let mut buffer = "prefix".repeat(1024);
    let original = buffer.clone();

    assert!(append_stream_chunk(&mut buffer, "-tail").is_none());
    let completed = append_stream_chunk(&mut buffer, "\nsecond\npartial").unwrap();

    assert_eq!(completed, format!("{original}-tail\nsecond\n"));
    assert_eq!(buffer, "partial");
}

#[test]
fn stream_chunk_preserves_empty_complete_lines() {
    let mut buffer = "first".to_string();

    let completed = append_stream_chunk(&mut buffer, "\n\nthird\nrest").unwrap();

    assert_eq!(completed, "first\n\nthird\n");
    assert_eq!(buffer, "rest");
}

/// Regression (long-session resize duplication): once `body_log` evicts its
/// oldest entries (`body_log_truncated`), on_resize MUST still clear native
/// scrollback (`\x1b[3J`). The reflow below re-appends the whole RETAINED
/// transcript; if the wipe is skipped, the previous copy stays stranded and every
/// font-zoom step stacks another duplicate (the reported "一直重复输出" on big
/// sessions). We trade the already-evicted, un-reflowable prefix for no duplication.
#[test]
fn on_resize_clears_scrollback_even_after_truncation() {
    let (mut r, buf) = new_capturing(40, 10);
    for i in 0..6 {
        r.render(UiLine::AssistantText(format!("line {i}\n")));
    }
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    // Simulate a long session whose oldest body_log entries were evicted.
    r.body_log_truncated = true;
    buf.lock().unwrap().clear();

    r.on_resize(40, 8); // real height change → resize work

    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(
        out.contains("\x1b[3J"),
        "a truncated session must STILL clear scrollback (3J) to avoid stacking \
             duplicate transcripts on resize: {:?}",
        out
    );
}

/// Legacy conhost uses ED2 for the resize wipe. The final diff must not
/// add a second full-screen per-row CUP+EL cold-start afterward.
#[test]
fn on_resize_legacy_conhost_avoids_second_full_screen_clear() {
    let w: u16 = 40;
    let h: u16 = 12;
    let (mut r, buf) = new_capturing(w, h);
    r.caps.legacy_conhost = true;

    // Warm: paint footer + a body line so prev_cells is populated, like a
    // live session right before the user drags the window.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::AssistantText("pre-resize content\n".into()));
    r.flush_deferred();
    buf.lock().unwrap().clear();

    let new_h: u16 = h - 3;
    r.on_resize(w, new_h);

    let out_bytes = buf.lock().unwrap().clone();
    let out = String::from_utf8_lossy(&out_bytes);
    assert!(
        out.contains("\x1b[2J\x1b[H"),
        "legacy resize must use ED2: {out:?}"
    );
    let cleared_rows = (1..=(new_h as usize))
        .filter(|row| {
            let needle = format!("\x1b[{};1H\x1b[K", row);
            out.contains(&needle)
        })
        .count();
    assert!(
        cleared_rows < new_h as usize,
        "legacy resize must not append a second full-screen CUP+EL clear: {out:?}"
    );
    assert!(
        out.contains("pre-resize") && out.contains("content"),
        "the final viewport repaint must preserve transcript content: {out:?}"
    );
}

#[test]
fn on_resize_legacy_conhost_caps_scrollback_replay_rows() {
    let (mut r, buf) = new_capturing(40, 12);
    r.caps.legacy_conhost = true;
    let mut transcript = String::new();
    for i in 0..(LEGACY_CONHOST_REFLOW_MAX_ROWS + 100) {
        use std::fmt::Write;
        let _ = writeln!(transcript, "ROW{i:04}");
    }
    r.render(UiLine::CommandOutput(transcript));
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    buf.lock().unwrap().clear();

    r.on_resize(41, 12);

    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    let replayed_rows = out.matches("\x1b[K").count();
    assert!(
        replayed_rows <= LEGACY_CONHOST_REFLOW_MAX_ROWS,
        "legacy resize emitted {replayed_rows} row clears, cap is {}",
        LEGACY_CONHOST_REFLOW_MAX_ROWS
    );
    assert!(
        !out.contains("ROW0000"),
        "rows older than the bounded suffix must not be replayed"
    );
    assert!(
        out.contains("ROW1099"),
        "the newest transcript row must remain in the replay"
    );
}

#[test]
fn on_resize_with_modal_overlay_preserves_transcript_and_drops_stale_overlay() {
    // Regression: resizing while a `/view` or `/diff` panel is open must NOT
    // wipe the conversation ("从大屏到小屏之后就会丢失上面的内容"). The
    // event-loop resize handler used to call `clear_screen()` (= `reset()`,
    // which drops `body_log`) before `on_resize()`, so the reflow replayed an
    // EMPTY log and the whole transcript vanished. The fix removes that
    // `clear_screen()` and has `on_resize` drop only its stale modal overlay
    // (the caller rebuilds it via `m.draw()`), preserving `body_log` so the
    // reflow rebuilds the transcript.
    let (mut r, buf) = new_capturing(60, 20);
    for i in 0..5 {
        r.render(UiLine::AssistantText(format!("transcript line {i}\n")));
    }
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    // Open a `/diff`-style panel (sets `modal_overlay` + `diff_overlay_active`).
    let title = DiffPanelRow::new(vec![
        DiffPanelSpan::new("Diff", DiffPanelTone::Default).bold()
    ]);
    let panel_rows = vec![DiffPanelRow::new(vec![DiffPanelSpan::new(
        "a.rs",
        DiffPanelTone::Default,
    )])];
    r.render(UiLine::DiffPanel {
        title,
        rows: panel_rows,
        footer: "Esc close".into(),
        win_width: 60,
        win_height: 15,
    });
    r.flush_deferred();
    assert!(r.modal_overlay.is_some(), "panel should install an overlay");
    let logged = r.body_log.len();
    assert!(
        logged > 0,
        "transcript must be logged before resize: {logged}"
    );
    buf.lock().unwrap().clear();

    // Shrink the terminal while the panel is open.
    r.on_resize(60, 12);

    // Root-cause guard: the transcript log survives (the old `clear_screen()`
    // path would have emptied it → 0).
    assert!(
        r.body_log.len() >= logged,
        "resize must preserve the transcript log (was {logged}, now {})",
        r.body_log.len()
    );
    // …and the reflow re-emitted it into the shrunk viewport.
    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(
        out.contains("transcript line 4"),
        "reflow must repaint the transcript after resize: {out:?}"
    );
    // Stale overlay dropped so `on_resize` can't stamp it at the old geometry
    // (the #1158 duplication); the caller's `m.draw()` rebuilds it fresh.
    assert!(
        r.modal_overlay.is_none(),
        "resize must drop the stale modal overlay so it isn't painted twice"
    );
}

#[test]
fn tool_output_while_modal_overlay_active_never_bleeds_through_and_keeps_transcript() {
    let (mut r, buf) = new_capturing(60, 18);
    r.render(UiLine::User("hi".into()));
    r.flush_deferred();

    let title = DiffPanelRow::new(vec![
        DiffPanelSpan::new("Tasks", DiffPanelTone::Warning).bold()
    ]);
    let panel_rows = vec![DiffPanelRow::new(vec![DiffPanelSpan::new(
        "pty output line",
        DiffPanelTone::Default,
    )])];
    r.render(UiLine::PtyPanel {
        title,
        rows: panel_rows,
        composer: crate::render::ModalComposerBox {
            text: "ls".into(),
            cursor_char: Some(2),
            locked: false,
        },
        status: DiffPanelRow::new(vec![DiffPanelSpan::new("[User]", DiffPanelTone::Add)]),
        win_width: 60,
        win_height: 15,
    });
    r.flush_deferred();
    buf.lock().unwrap().clear();

    // Main-agent tool calls arriving while the modal is open must stay buffered in
    // body_lines without writing raw terminal bytes over the active overlay.
    r.render(UiLine::ToolCall {
        name: "Wait".into(),
        detail: String::new(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "1 line".into(),
        diff_stats: None,
        expanded: false,
    });
    let during_modal = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(
        !during_modal.contains("Wait"),
        "tool rows must not write directly over an open modal overlay: {during_modal:?}"
    );
    assert!(
        r.body_lines.iter().any(|row| {
            let line: String = row.iter().map(|c| c.ch).collect();
            line.contains("Wait")
        }),
        "buffered tool output must remain in body_lines for when the modal closes"
    );

    // Closing the modal repaints the buffered transcript cleanly.
    r.render(UiLine::ModalOverlayClear);
    r.flush_deferred();
    let after_close: String = r
        .screen
        .prev_cells_for_test()
        .iter()
        .map(|row| {
            row.iter()
                .filter(|c| c.ch != '\0')
                .map(|c| c.ch)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        after_close.contains("Wait"),
        "closing the modal must reveal buffered tool output: {after_close}"
    );
}

#[test]
fn pty_panel_renders_composer_box_above_status_and_hides_cursor_when_locked() {
    let (mut r, buf) = new_capturing(32, 14);
    let mut vterm = crate::test_term::VirtualTerminal::new(32, 14);
    let chevron = r.caps.prompt_chevron().to_string();
    let title = DiffPanelRow::new(vec![
        DiffPanelSpan::new("Attach", DiffPanelTone::Warning).bold()
    ]);
    let rows = vec![DiffPanelRow::new(vec![DiffPanelSpan::new(
        "output",
        DiffPanelTone::Default,
    )])];
    r.render(UiLine::PtyPanel {
        title: title.clone(),
        rows: rows.clone(),
        composer: crate::render::ModalComposerBox {
            text: "1+2".into(),
            cursor_char: Some(3),
            locked: false,
        },
        status: DiffPanelRow::new(vec![DiffPanelSpan::new("[User] plain", DiffPanelTone::Add)]),
        win_width: 32,
        win_height: 12,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let overlay_user = r.modal_overlay.as_ref().expect("overlay present");
    let row_str = |overlay: &crate::render::retained::ModalOverlayState, idx: usize| -> String {
        overlay.cells[idx]
            .iter()
            .filter(|c| c.ch != '\0')
            .map(|c| c.ch)
            .collect()
    };
    let h = overlay_user.cells.len();
    assert!(
        row_str(overlay_user, h - 4).starts_with('─'),
        "top rule above composer"
    );
    assert_eq!(
        overlay_user.cells[h - 4][0].style,
        r.style_for(Role::InputBorder),
        "unlocked composer top rule must reuse Role::InputBorder"
    );
    let input_row = row_str(overlay_user, h - 3);
    assert!(
        input_row.starts_with(&format!("{chevron}1+2")),
        "composer row must reuse main prompt chevron: {input_row:?}"
    );
    assert!(
        !input_row.contains('|'),
        "composer row must use hardware cursor instead of software '|': {input_row:?}"
    );
    assert_eq!(
        overlay_user.cells[h - 2][0].style,
        r.style_for(Role::InputBorder),
        "unlocked composer bottom rule must reuse Role::InputBorder"
    );
    assert!(
        row_str(overlay_user, h - 1).contains("[User] plain"),
        "status row below bottom rule: {:?}",
        row_str(overlay_user, h - 1)
    );
    let expected_row = (overlay_user.y as usize + (h - 3) + 1) as u16;
    assert_eq!(
        r.screen.peek_cursor(),
        Some((expected_row, 6)),
        "hardware cursor must sit right after '{chevron}1+2'"
    );
    assert!(
        vterm.cursor_visible(),
        "unlocked PTY composer must show the real terminal hardware cursor"
    );

    // Multi-line input wraps and expands upward, showing `+N more lines` when overflowing.
    let long_input = "x".repeat(30 * 7 + 5);
    r.render(UiLine::PtyPanel {
        title: title.clone(),
        rows: rows.clone(),
        composer: crate::render::ModalComposerBox {
            text: long_input.clone(),
            cursor_char: Some(long_input.len()),
            locked: false,
        },
        status: DiffPanelRow::new(vec![DiffPanelSpan::new("[User] wrap", DiffPanelTone::Add)]),
        win_width: 32,
        win_height: 14,
    });
    r.flush_deferred();
    let overlay_wrap = r.modal_overlay.as_ref().expect("wrapped overlay present");
    let wh = overlay_wrap.cells.len();
    assert!(
        row_str(overlay_wrap, wh - 2).contains("more lines"),
        "overflowing wrapped composer must show '+N more lines': {:?}",
        row_str(overlay_wrap, wh - 2)
    );
    assert!(
        row_str(overlay_wrap, wh - 3).starts_with("  x"),
        "continuation row must use the main composer 2-col indent: {:?}",
        row_str(overlay_wrap, wh - 3)
    );

    // Locked (Agent-owned / exited) state hides text, dims border, and hides hardware cursor.
    r.render(UiLine::PtyPanel {
        title,
        rows,
        composer: crate::render::ModalComposerBox {
            text: "secret".into(),
            cursor_char: None,
            locked: true,
        },
        status: DiffPanelRow::new(vec![DiffPanelSpan::new("[Agent]", DiffPanelTone::Warning)]),
        win_width: 32,
        win_height: 12,
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let overlay_agent = r.modal_overlay.as_ref().expect("overlay present");
    let ah = overlay_agent.cells.len();
    let locked_input = row_str(overlay_agent, ah - 3);
    assert!(locked_input.starts_with(&chevron));
    assert_eq!(
        overlay_agent.cells[ah - 4][0].style,
        r.style_for(Role::Muted),
        "locked composer border must be muted"
    );
    assert!(
        !locked_input.contains('|') && !locked_input.contains("secret"),
        "locked composer must hide text and cursor: {locked_input:?}"
    );
    assert!(
        !vterm.cursor_visible(),
        "locked PTY composer must hide the terminal hardware cursor"
    );
}

#[test]
fn on_resize_preserves_transcript_under_menu_picker_modal() {
    // The transcript-loss-on-resize bug hit EVERY modal, not just /view and
    // /diff: the handler's `clear_screen()` fired for any `active_modal`. The
    // menu pickers (/model, /resume, /provider, /proxy, …) render via
    // `InputPrompt` into the footer of the Screen model — NOT the separate
    // `modal_overlay` — so they never had the #1158 duplication and removing
    // `clear_screen()` is safe for them, while it fixes their transcript loss
    // too. This pins both halves.
    let (mut r, buf) = new_capturing(60, 20);
    for i in 0..5 {
        r.render(UiLine::AssistantText(format!("history row {i}\n")));
    }
    // A /model-style picker: input box + a selection menu in the footer.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: Some(MenuPayload {
            items: vec![("glm-5".into(), "".into()), ("deepseek".into(), "".into())],
            selected: 0,
            kind: crate::render::MenuKind::SlashCommand,
        }),
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    // A menu picker never installs the diff overlay.
    assert!(
        r.modal_overlay.is_none(),
        "menu pickers must not use the diff modal_overlay path"
    );
    buf.lock().unwrap().clear();

    r.on_resize(60, 12);

    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    assert!(
        out.contains("history row 4"),
        "resize under a menu picker must preserve+repaint the transcript: {out:?}"
    );
}

/// Regression for the reasoning-text SGR-in-cells corruption: when
/// `UiLine::ReasoningText` arrived, the handler wrapped the payload
/// in `\x1b[2m...\x1b[0m` and routed it through `push_body_text` →
/// `push_str_cells`, which has no SGR awareness. The 4 ESC/[/2/m
/// bytes ended up as 4 width-1 cells, but the terminal consumes
/// them as SGR without advancing the cursor — so cell index N+4
/// landed at visual column N on screen, and subsequent cell-diff
/// CUP patches addressed cells by model-column, overshooting their
/// visual target by 4. Symptom: words like "Now let me start"
/// rendered as "Now let letsmerstart", spaces became letters from
/// the next flush's content.
///
/// This test pins the invariant: no row produced by ReasoningText
/// may contain the ESC byte (0x1b), `[`, `2`, `m`, or `0` as a
/// trailing-SGR cell. The faint attribute belongs in `CellStyle`,
/// not in the cell payload.
#[test]
fn retained_reasoning_text_does_not_embed_sgr_bytes_as_cells() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, _buf) = new_capturing(w, h);
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.render(UiLine::ReasoningText(
        "Now let me start executing the 11 steps in order.\n".into(),
    ));
    r.flush_deferred();

    // Walk every body row's cells and assert none of them contain
    // the ESC byte as a glyph. Pre-fix the row built as
    // `[pad, pad, ESC, [, 2, m, N, o, w, ...]` would fail here on
    // the third cell (`ch == '\x1b'`).
    for (row_idx, row) in r.body_lines.iter().enumerate() {
        for (col_idx, cell) in row.iter().enumerate() {
            assert_ne!(
                cell.ch, '\x1b',
                "row {} col {}: ESC byte leaked into a cell — \
                     reasoning SGR is being injected as text instead of \
                     CellStyle.faint",
                row_idx, col_idx
            );
        }
    }

    // Bonus check: the row that actually contains the reasoning
    // text should mark its content cells with `faint = true` so
    // the visual dim style still renders.
    let has_faint_text = r
        .body_lines
        .iter()
        .any(|row| row.iter().any(|c| c.style.faint && c.ch != ' '));
    assert!(
        has_faint_text,
        "no faint reasoning cells found — the dim style was lost \
             when the SGR string approach was removed"
    );
}

#[test]
fn retained_reasoning_header_aligns_with_tool_call_at_col_0() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::ReasoningHeader("检查工具结果".into()));
    r.render(UiLine::ToolCall {
        name: "bash".into(),
        detail: "ls -la".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let thought_row = (0..24usize)
        .find(|&row| vterm.row_text(row).contains("Thought"))
        .unwrap_or_else(|| panic!("thinking header missing:\n{}", vterm.dump()));
    let tool_row = (0..24usize)
        .find(|&row| vterm.row_text(row).contains("bash"))
        .unwrap_or_else(|| panic!("tool call row missing:\n{}", vterm.dump()));
    assert_eq!(
        vterm.cell_at(thought_row, 0).ch,
        '+',
        "thinking header glyph must land at col 0 like tool calls; row: {:?}\n{}",
        vterm.row_text(thought_row),
        vterm.dump()
    );
    assert_eq!(
        vterm.cell_at(tool_row, 0).ch,
        '●',
        "tool-call glyph baseline changed; dump:\n{}",
        vterm.dump()
    );
    assert!(
        vterm.row_text(thought_row).starts_with("+ Thought"),
        "thinking header must be flush-left: {:?}",
        vterm.row_text(thought_row)
    );
}

/// Thinking sits as its own paragraph: one blank row above it (same gap as
/// after the user echo) and one blank row below it before a tool batch.
#[test]
fn retained_reasoning_header_has_blank_breathing_room_above_and_below() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::User("hi-from-user".into()));
    r.render(UiLine::ReasoningHeader("最新思考行".into()));
    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "● Running 4 tools in parallel".into(),
        children: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let rows: Vec<String> = (0..vterm.height() as usize)
        .map(|i| vterm.row_text(i))
        .collect();
    let user_row = rows
        .iter()
        .position(|row| row.contains("hi-from-user"))
        .unwrap_or_else(|| panic!("user row missing:\n{}", vterm.dump()));
    let thought_row = rows
        .iter()
        .position(|row| row.contains("Thought"))
        .unwrap_or_else(|| panic!("thinking header missing:\n{}", vterm.dump()));
    let tool_row = rows
        .iter()
        .position(|row| row.contains("Running 4 tools"))
        .unwrap_or_else(|| panic!("tool batch header missing:\n{}", vterm.dump()));
    assert_eq!(
        thought_row,
        user_row + 2,
        "expected exactly one blank row between user echo and thinking:\n{}",
        vterm.dump()
    );
    assert_eq!(
        tool_row,
        thought_row + 2,
        "expected exactly one blank row between thinking and tool batch:\n{}",
        vterm.dump()
    );
}

/// A thinking block that follows a tool result gets its own leading blank
/// row, and the next tool block gets the matching trailing blank row.
#[test]
fn retained_reasoning_header_gets_gap_after_tool_result_and_before_next_tool() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "ls".into(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "first-result.txt".into(),
        diff_stats: None,
        expanded: false,
    });
    r.render(UiLine::ReasoningHeader("继续思考".into()));
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "pwd".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let rows: Vec<String> = (0..vterm.height() as usize)
        .map(|i| vterm.row_text(i))
        .collect();
    let result_row = rows
        .iter()
        .position(|row| row.contains("first-result.txt"))
        .unwrap_or_else(|| panic!("tool result row missing:\n{}", vterm.dump()));
    let thought_row = rows
        .iter()
        .position(|row| row.contains("Thought"))
        .unwrap_or_else(|| panic!("thinking header missing:\n{}", vterm.dump()));
    let second_tool_row = rows
        .iter()
        .position(|row| row.contains("● Bash(pwd)"))
        .unwrap_or_else(|| panic!("second tool row missing:\n{}", vterm.dump()));
    assert_eq!(
        thought_row,
        result_row + 2,
        "expected one blank row between tool result and thinking:\n{}",
        vterm.dump()
    );
    assert_eq!(
        second_tool_row,
        thought_row + 2,
        "expected one blank row between thinking and next tool:\n{}",
        vterm.dump()
    );
}

#[test]
fn retained_reasoning_preview_updates_header_row_in_place() {
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);
    r.render(UiLine::ReasoningHeader("第一步思考".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    // Wide-glyph continuation cells are blanks in the vterm grid, so compare
    // after stripping spaces (`第 一 步 思 考` -> `第一步思考`).
    let screen_has = |vterm: &crate::test_term::VirtualTerminal, needle: &str| {
        let needle = needle.replace(' ', "");
        vterm.any_row(|row| row.replace(' ', "").contains(&needle))
    };
    assert!(screen_has(&vterm, "+Thought:第一步思考"));

    r.render(UiLine::ReasoningPreview("第二步思考进行中".into()));
    r.render(UiLine::ReasoningPreview("第三步最新思考".into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert_eq!(
        r.body_lines.len(),
        1,
        "preview refreshes must update the existing header row, not append rows"
    );
    let text: String = r.body_lines[0]
        .iter()
        .filter(|c| c.width != 0)
        .map(|c| c.ch)
        .collect();
    assert!(text.contains("+ Thought: 第三步最新思考"), "{text}");
    assert!(
        !text.contains("第一步思考"),
        "stale preview retained: {text}"
    );
    assert!(
        screen_has(&vterm, "+Thought:第三步最新思考"),
        "updated preview not painted:\n{}",
        vterm.dump()
    );
    assert!(
        !screen_has(&vterm, "第一步思考"),
        "stale preview still visible:\n{}",
        vterm.dump()
    );
    assert_eq!(
        r.body_log.len(),
        1,
        "preview refreshes must not grow body_log"
    );
    assert!(
        matches!(&r.body_log[0], UiLine::ReasoningHeader(h) if h == "第三步最新思考"),
        "reflow log must hold the latest preview: {:?}",
        r.body_log
    );
}

#[test]
fn retained_reasoning_preview_without_header_is_noop() {
    let (mut r, _buf) = new_capturing(80, 24);
    r.render(UiLine::ReasoningPreview("no header yet".into()));
    r.flush_deferred();
    assert!(r.body_lines.is_empty());
    assert!(r.body_log.is_empty());
}

#[test]
fn retained_reasoning_preview_updates_below_rows_and_survives_reflow() {
    let (mut r, _buf) = new_capturing(80, 24);
    let row_text = |row: &Vec<Cell>| {
        row.iter()
            .filter(|c| c.width != 0)
            .map(|c| c.ch)
            .collect::<String>()
    };
    r.render(UiLine::ReasoningHeader("旧预览".into()));
    r.render(UiLine::SystemEventCard {
        text: "↻ 后台定时进度巡检".into(),
        tone: crate::render::SystemEventTone::Pulse,
    });
    // The header row is no longer the last body row, but still inside the
    // visible window: same-round interleaved reasoning must refresh it in
    // place instead of appending another `+ Thought:` row.
    r.render(UiLine::ReasoningPreview("新预览".into()));
    r.flush_deferred();
    assert_eq!(r.body_lines.len(), 2);
    assert!(
        row_text(&r.body_lines[0]).contains("+ Thought: 新预览"),
        "{}",
        row_text(&r.body_lines[0])
    );

    r.on_resize(100, 24);
    assert_eq!(r.body_lines.len(), 2);
    assert!(
        row_text(&r.body_lines[0]).contains("+ Thought: 新预览"),
        "resize reflow must replay the latest preview: {}",
        row_text(&r.body_lines[0])
    );
    assert!(!row_text(&r.body_lines[0]).contains("旧预览"));
}

#[test]
fn retained_reasoning_header_stays_single_row_when_truncated() {
    let (mut r, _buf) = new_capturing(40, 24);
    let long = "这是一个非常长的思考预览内容".repeat(5);
    r.render(UiLine::ReasoningHeader(long.clone()));
    r.render(UiLine::ReasoningPreview(format!("{long} 更新")));
    r.flush_deferred();
    assert_eq!(
        r.body_lines.len(),
        1,
        "collapsed thinking header must stay one row"
    );
    let text: String = r.body_lines[0]
        .iter()
        .filter(|c| c.width != 0)
        .map(|c| c.ch)
        .collect();
    assert!(text.contains("+ Thought: "), "{text}");
    assert!(
        text.contains('…'),
        "overlong preview must be ellipsized: {text}"
    );
}

#[test]
fn retained_reasoning_header_does_not_split_partial_assistant_line() {
    let (mut r, _buf) = new_capturing(80, 24);
    // Same-round interleaved stream: reasoning -> partial assistant text ->
    // reasoning -> rest of the same assistant line. The header must not flush
    // the partial line, otherwise the body gets cut in half around it.
    r.render(UiLine::ReasoningHeader("检查后台任务".into()));
    r.render(UiLine::AssistantText("进度检查".into()));
    r.render(UiLine::ReasoningHeader("继续等待".into()));
    r.render(UiLine::AssistantText("：三条任务已运行。\n".into()));
    r.flush_deferred();

    let rows: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| {
            row.iter()
                .filter(|c| c.width != 0)
                .map(|c| c.ch)
                .collect::<String>()
        })
        .collect();
    assert!(
        rows.iter()
            .any(|row| row.contains("进度检查：三条任务已运行。")),
        "assistant line must stay contiguous across the header\n{rows:#?}"
    );
    assert!(
        !rows.iter().any(|row| row.trim() == "进度检查"),
        "partial assistant fragment must not be emitted alone\n{rows:#?}"
    );
}

#[test]
fn retained_reasoning_text_line_buffering() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, _buf) = new_capturing(w, h);

    // 1. Send text without a newline, it should be buffered and not render as a row yet.
    r.render(UiLine::ReasoningText("Step 1: thinking".into()));
    assert_eq!(
        r.body_lines.len(),
        0,
        "should buffer reasoning without newline"
    );

    // 2. Send a newline, it should flush the complete line.
    r.render(UiLine::ReasoningText("\n".into()));
    assert_eq!(
        r.body_lines.len(),
        1,
        "should flush complete line on newline"
    );
    assert!(r.body_lines[0].iter().any(|c| c.style.faint && c.ch == 'S'));

    // 3. Send more text, and then a TurnComplete. The remainder should flush.
    r.render(UiLine::ReasoningText("Step 2: almost done".into()));
    assert_eq!(r.body_lines.len(), 1, "remainder should stay buffered");
    r.render(UiLine::TurnComplete);
    assert_eq!(
        r.body_lines.len(),
        2,
        "remainder should flush on TurnComplete"
    );
}

#[test]
fn retained_command_output_coalescing() {
    let w: u16 = 80;
    let h: u16 = 24;
    let (mut r, _buf) = new_capturing(w, h);

    r.render(UiLine::CommandOutput("hello ".into()));
    r.render(UiLine::CommandOutput("world\n".into()));

    // check body log
    assert_eq!(
        r.body_log.len(),
        1,
        "consecutive command outputs must be coalesced"
    );
    if let UiLine::CommandOutput(text) = &r.body_log[0] {
        assert_eq!(text, "hello world\n");
    } else {
        panic!("expected CommandOutput line in body log");
    }
}

/// Repro of the real-world `/whoami after big turn` corruption:
/// when `current_footer_rows()` grows between two body pushes
/// (slash menu opens as the user types `/whoami`, footer grows
/// from 4→7 rows, cap shrinks 64→61), the next emit_body_line_inner
/// finds `visible_len = 64 > cap = 61`. The pre-fix single-LF path
/// only promoted ONE row to scrollback, so subsequent pushes
/// computed `target_1idx = visible_len + 1 = 64` and direct-wrote
/// body rows OVER the footer/prompt area. Visible artifact: the
/// `cuizk@csdn.net` body row leaked into the user-echo line,
/// rendering as `❯ /whoami@csdn.net` (per the BPUSH/BEMIT trace
/// the user captured: `cap=61 visible_len=64 overflow=true` on
/// every /whoami push, never converging).
///
/// The catch-up `while visible_len >= cap` loop converges in one
/// emit by LFing the exact excess (4 rows in this scenario).
#[test]
fn retained_footer_grow_then_push_catches_up_no_footer_overlap() {
    let w: u16 = 92;
    let h: u16 = 68; // mirrors the user's terminal geometry
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    // Establish footer4 (no menu): top_rule + input + bot_rule + status.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_before = (h as usize).saturating_sub(r.current_footer_rows());

    // Fill body to exactly `cap_before` visible rows so visible_len = cap.
    for i in 0..(cap_before + 10) {
        r.render(UiLine::AssistantText(format!("filler-{:03}\n", i)));
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Now open the slash menu (3 items + extra footer rows) — same as
    // typing `/w` in the live binary. This grows footer rows WITHOUT
    // pushing any body row, so `scrolled_off` stays put while `cap`
    // shrinks. Mirrors the trace's footer4 → footer7 transition.
    let menu = Some(crate::render::MenuPayload {
        items: vec![
            ("whoami".into(), "Show current user".into()),
            ("wiki".into(), "Open wiki".into()),
            ("watch".into(), "Watch mode".into()),
        ],
        selected: 0,
        kind: crate::render::MenuKind::SlashCommand,
    });
    r.render(UiLine::InputPrompt {
        buf: "/w".into(),
        cursor_byte: 2,
        menu: menu.clone(),
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_after = (h as usize).saturating_sub(r.current_footer_rows());
    assert!(
        cap_after < cap_before,
        "menu open did not shrink cap (cap_before={}, cap_after={})",
        cap_before,
        cap_after
    );

    // A footer-only geometry change must leave the physical body as a
    // continuous projection starting at `scrolled_off`. The next permanent
    // push advances `scrolled_off` by emitting bottom-row LFs, so any
    // head+tail compaction here would make those LFs promote different
    // physical rows than the logical rows being acknowledged.
    for screen_row in 0..cap_after {
        let expected: String = r.body_lines[r.scrolled_off + screen_row]
            .iter()
            .map(|cell| cell.ch)
            .collect();
        assert_eq!(
            vterm.row_text(screen_row).trim_end(),
            expected.trim_end(),
            "footer growth broke the body/scrolled_off projection at screen row {screen_row}"
        );
    }

    // User hits Enter → /whoami runs. Menu stays in state at push
    // time (the InputPrompt that clears it doesn't fire until AFTER
    // CommandOutput; see the BPUSH trace). Each push must catch up
    // the (cap_before - cap_after) excess rows to scrollback so the
    // direct write never overshoots into the footer region.
    let whoami_text =
        "  TheoCui (saulcy)\n  cuizk@csdn.net\n  auth: /Users/theo/.jeikcode/auth.toml\n";
    r.render(UiLine::User("/whoami".into()));
    r.render(UiLine::CommandOutput(whoami_text.into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // The bug's signature: cells from the body's tail end up in the
    // footer region (rows >= cap). Scan the footer band for any
    // /whoami payload — if any whoami chars land there, the push
    // wrote past `cap`.
    let leak_check = |needle: &str| {
        // Footer occupies rows >= cap_after when the menu is open at
        // emit time. After /whoami's InputPrompt re-render the menu
        // clears, but the LEAKED cells (from direct writes done while
        // cap was 61) persist as ghost glyphs at those rows.
        (cap_after..h as usize).any(|row| vterm.row_text(row).contains(needle))
    };
    // The most diagnostic payload — the email — is what leaked in
    // the screenshot. Other whoami rows would also be a leak.
    assert!(
        !leak_check("@csdn.net"),
        "body row leaked into footer region (@csdn.net found in rows {}+).\n\nGrid:\n{}",
        cap_after,
        vterm.dump()
    );
    assert!(
        !leak_check("TheoCui"),
        "TheoCui row leaked into footer region.\n\nGrid:\n{}",
        vterm.dump()
    );
    assert!(
        !leak_check("auth:"),
        "auth: row leaked into footer region.\n\nGrid:\n{}",
        vterm.dump()
    );

    // End-to-end user-visible invariant: after the catch-up LFs, every
    // pre-existing body row lives in exactly one place across native
    // scrollback and the current viewport. A projection mismatch would
    // promote tail rows while advancing `scrolled_off` over different
    // logical rows, leaving duplicates and gaps when the user scrolls.
    let terminal_rows = vterm
        .scrollback_texts()
        .into_iter()
        .chain((0..h as usize).map(|row| vterm.row_text(row)))
        .collect::<Vec<_>>();
    for i in 0..(cap_before + 10) {
        let marker = format!("filler-{i:03}");
        let count = terminal_rows
            .iter()
            .filter(|row| row.contains(&marker))
            .count();
        assert_eq!(
            count, 1,
            "{marker} must occur exactly once across scrollback and viewport"
        );
    }
}

#[test]
fn request_user_input_footer_keeps_latest_transcript_tail_visible() {
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;

    const W: u16 = 80;
    const H: u16 = 24;
    let (mut r, buf) = new_capturing(W, H);
    let mut vterm = crate::test_term::VirtualTerminal::new(W, H);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let normal_capacity = (H as usize).saturating_sub(r.current_footer_rows());
    for i in 0..normal_capacity {
        let mut row = Vec::new();
        push_str_cells(
            &mut row,
            &format!("transcript-{i:02}"),
            &CellStyle::default(),
        );
        r.push_body_row(row);
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let scrolled_before = r.scrolled_off;

    let mut modal_status = status.clone();
    modal_status.user_input = Some(crate::render::UserInputPanelView {
        header: "Choose".into(),
        question: "How should I continue?".into(),
        mode: UserInputMode::Single,
        options: vec![
            ("First".into(), Some("first description".into())),
            ("Second".into(), Some("second description".into())),
        ],
        cursor: 0,
        checked: vec![false; 3],
        text: String::new(),
        custom_text: String::new(),
        custom: true,
        scroll_offset: 0,
        batch: None,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: modal_status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(r.user_input_tail_compacted);
    assert_eq!(
        r.scrolled_off, scrolled_before,
        "display-only compaction must not advance native scrollback ownership"
    );
    assert!(
        vterm.any_row(|row| row.contains(&format!("transcript-{:02}", normal_capacity - 1))),
        "the newest model output must remain visible above the question panel\n{}",
        vterm.dump()
    );

    // Closing the panel is a pure layout change. The normal viewport can
    // show the complete body again and must not replay any row.
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(!r.user_input_tail_compacted);
    assert_eq!(r.scrolled_off, scrolled_before);
    assert!(vterm.any_row(|row| row.contains(&format!("transcript-{:02}", normal_capacity - 1))));
}

#[test]
fn permanent_append_restores_user_input_projection_before_scrolling() {
    use jeikcode_capabilities::tools::request_user_input::UserInputMode;

    const W: u16 = 80;
    const H: u16 = 20;
    let (mut r, buf) = new_capturing(W, H);
    let mut vterm = crate::test_term::VirtualTerminal::new(W, H);
    let status = status_basic();
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    let normal_capacity = (H as usize).saturating_sub(r.current_footer_rows());
    for i in 0..normal_capacity {
        let mut row = Vec::new();
        push_str_cells(&mut row, &format!("owned-{i:02}"), &CellStyle::default());
        r.push_body_row(row);
    }
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let mut modal_status = status;
    modal_status.user_input = Some(crate::render::UserInputPanelView {
        header: "Choose".into(),
        question: "Continue?".into(),
        mode: UserInputMode::Text,
        options: Vec::new(),
        cursor: 0,
        checked: Vec::new(),
        text: String::new(),
        custom_text: String::new(),
        custom: false,
        scroll_offset: 0,
        batch: None,
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: modal_status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(r.user_input_tail_compacted);

    let before = r.scrolled_off;
    let mut row = Vec::new();
    push_str_cells(&mut row, "after-answer", &CellStyle::default());
    r.push_body_row(row);
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    assert!(
        r.scrolled_off > before,
        "the append must make forward progress"
    );
    let terminal_rows = vterm
        .scrollback_texts()
        .into_iter()
        .chain((0..H as usize).map(|y| vterm.row_text(y)))
        .collect::<Vec<_>>();
    for i in 0..normal_capacity {
        let marker = format!("owned-{i:02}");
        let count = terminal_rows
            .iter()
            .filter(|line| line.contains(&marker))
            .count();
        assert_eq!(
            count,
            1,
            "{marker} must exist exactly once\n{}",
            vterm.dump()
        );
    }
    assert_eq!(
        terminal_rows
            .iter()
            .filter(|line| line.contains("after-answer"))
            .count(),
        1,
        "new output must exist exactly once\n{}",
        vterm.dump()
    );
}

/// Repro: user runs `/whoami` AFTER the body has already overflowed
/// once (screen full from a previous large response). The command
/// output is a single `UiLine::CommandOutput` whose payload is a
/// 3-line `\n`-separated string ending in `\n`. `push_body_text_sgr`
/// splits on `\n` which yields 4 chunks (3 content + 1 trailing
/// empty), and each chunk goes through `push_body_row` →
/// `emit_body_line_inner`. With body already at `cap`, every push
/// triggers an overflow LF.
///
/// Each of the 3 visible content lines must appear EXACTLY ONCE
/// across (visible grid + scrollback). The user-reported screenshot
/// showed e.g. `auth: ...` twice and `TheoCui (saulcy)` rendered in
/// the wrong slot — this test pins that invariant.
#[test]
fn retained_whoami_after_screen_fill_renders_each_line_exactly_once() {
    let w: u16 = 67;
    let h: u16 = 41;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap = (h as usize).saturating_sub(r.current_footer_rows());

    // Fill body well past cap so several overflow LFs have already
    // happened — this is what makes `scrolled_off > 0` when the
    // whoami output starts streaming. Interleave a spinner tick
    // (mimics the real session's StreamingBox + Spinner cadence).
    for i in 0..(cap + 10) {
        r.render(UiLine::AssistantText(format!("filler-bullet-{:03}\n", i)));
        if i % 4 == 0 {
            r.render(UiLine::Spinner {
                frame: "⠋".into(),
                label: "Pondering…".into(),
            });
        }
    }
    // Mimic real turn-end: line-break + TurnSeparator. The separator
    // pushes 3 rows (blank, rule, blank) which themselves may cause
    // additional overflow LFs.
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::TurnSeparator {
        label: "5 轮 · 6 工具 · 1696 tokens".into(),
        duration: Some("26.4s".into()),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // User types `/whoami`. The event loop echoes the user input
    // BEFORE running the command — render that too so the body
    // state matches the real screenshot.
    let whoami_text =
        "  TheoCui (saulcy)\n  cuizk@csdn.net\n  auth: /Users/theo/.jeikcode/auth.toml\n";
    r.render(UiLine::User("/whoami".into()));
    r.render(UiLine::CommandOutput(whoami_text.into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // Second invocation — mimics the screenshot showing the bug
    // surfaced across BOTH /whoami runs.
    r.render(UiLine::User("/whoami".into()));
    r.render(UiLine::CommandOutput(whoami_text.into()));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let lines = [
        "TheoCui (saulcy)",
        "cuizk@csdn.net",
        "auth: /Users/theo/.jeikcode/auth.toml",
    ];
    for line in lines {
        let scrollback_count = vterm
            .scrollback_texts()
            .iter()
            .filter(|row| row.contains(line))
            .count();
        let visible_count = (0..h as usize)
            .filter(|i| vterm.row_text(*i).contains(line))
            .count();
        let total = scrollback_count + visible_count;
        // Two /whoami invocations × 1 occurrence per line = 2.
        assert_eq!(
            total,
            2,
            "line {:?} should appear exactly once after /whoami \
                 (visible={}, scrollback={})\n\nvisible grid:\n{}\n\n\
                 scrollback tail:\n{}",
            line,
            visible_count,
            scrollback_count,
            vterm.dump(),
            vterm
                .scrollback_texts()
                .iter()
                .rev()
                .take(20)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// A ToolCall that follows assistant text must have at least one blank row
/// between the last assistant-text row and the `● Bash` header row.
#[test]
fn tool_block_has_leading_blank_after_assistant_text() {
    let (mut r, buf) = new_capturing(60, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(60, 24);
    r.render(UiLine::AssistantText("refine spacing further now".into()));
    r.render(UiLine::AssistantLineBreak);
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "ls".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let rows: Vec<String> = (0..vterm.height() as usize)
        .map(|i| vterm.row_text(i))
        .collect();
    let text_idx = rows
        .iter()
        .position(|r| r.contains("refine spacing further"))
        .unwrap_or_else(|| {
            panic!(
                "assistant text row not found\nvterm dump:\n{}",
                vterm.dump()
            )
        });
    let bash_idx = rows
        .iter()
        .position(|r| r.contains("● Bash"))
        .expect("bash header row");
    assert!(
        bash_idx > text_idx + 1,
        "≥1 blank line between text and tool block: text@{text_idx} bash@{bash_idx}\n{}",
        vterm.dump()
    );
    assert!(
        rows[text_idx + 1..bash_idx]
            .iter()
            .any(|r| r.trim().is_empty()),
        "a blank row exists between them\n{}",
        vterm.dump()
    );
}

/// Two consecutive ToolCall blocks (separated only by a ToolResult) must
/// NOT have a blank row between them — tool chains stay compact.
#[test]
fn tool_block_no_blank_between_consecutive_tool_calls() {
    let (mut r, buf) = new_capturing(60, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(60, 24);
    // First tool call + result (no assistant text in between)
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "ls".into(),
    });
    r.render(UiLine::ToolResult {
        success: true,
        summary: "file.txt".into(),
        diff_stats: None,
        expanded: false,
    });
    // Second tool call — previous mark was a ToolResult, NOT assistant text
    r.render(UiLine::ToolCall {
        name: "Bash".into(),
        detail: "pwd".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let rows: Vec<String> = (0..vterm.height() as usize)
        .map(|i| vterm.row_text(i))
        .collect();
    // Find the two `● Bash` header rows
    let bash_positions: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.contains("● Bash"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        bash_positions.len(),
        2,
        "expected two ● Bash rows\n{}",
        vterm.dump()
    );
    let first_bash = bash_positions[0];
    let second_bash = bash_positions[1];
    // The rows between first_bash and second_bash (exclusive) should have
    // no entirely-blank row — they should all contain the result text or
    // be adjacent (i.e. second_bash == first_bash + 1 or +2 for result).
    let blank_between = rows[first_bash + 1..second_bash]
        .iter()
        .any(|r| r.trim().is_empty());
    assert!(
        !blank_between,
        "consecutive tool calls must NOT have a blank row between them: \
             first_bash@{first_bash} second_bash@{second_bash}\n{}",
        vterm.dump()
    );
}

// ── Step 2: approval replaces input box + hides status row ──────────────

/// When an approval panel is pending:
///  - the input box (middle "❯ " / "> " line) must NOT appear
///  - the status row (model name) must NOT appear
///  - the approval option rows (1. / 2. / 3.) MUST appear
///  - the hint row MUST appear
///  - exactly ONE horizontal rule is above the first option row
#[test]
fn approval_active_hides_input_box_and_status() {
    const W: u16 = 80;
    let (mut r, buf) = new_capturing(W, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(W, 24);

    let mut status = status_basic(); // sets model = "glm-5", cwd = "~/project/jeikcode"
    status.approval = Some(crate::render::ApprovalPanelView {
        tool: "Bash".into(),
        detail: "rm -rf /tmp/x".into(),
        options: vec![
            "Allow once".into(),
            "Always allow Bash (this session)".into(),
            "Deny".into(),
        ],
        selected: 0,
    });

    r.render(UiLine::InputPrompt {
        buf: "some typed text that would normally show in input box".into(),
        cursor_byte: 4,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();
    let h = vterm.height() as usize;

    // Input box middle row must NOT be present:
    // The input middle row contains "> " or "❯ " followed by input text.
    // We look for the typed text in the middle row specifically.
    let input_text_visible = vterm.any_row(|row| row.contains("some typed text"));
    assert!(
        !input_text_visible,
        "input box middle row must be hidden during approval\n{dump}"
    );

    // Status row (model name) must NOT appear.
    let status_visible = vterm.any_row(|row| row.contains("glm-5"));
    assert!(
        !status_visible,
        "status row (model name 'glm-5') must be hidden during approval\n{dump}"
    );

    // Approval options MUST appear.
    assert!(
        vterm.any_row(|row| row.contains("1. ")),
        "option 1 prefix must be on screen\n{dump}"
    );
    assert!(
        vterm.any_row(|row| row.contains("2. ")),
        "option 2 prefix must be on screen\n{dump}"
    );
    assert!(
        vterm.any_row(|row| row.contains("3. ")),
        "option 3 prefix must be on screen\n{dump}"
    );
    assert!(
        vterm.any_row(|row| row.contains("Allow once")),
        "Allow once must be on screen\n{dump}"
    );
    assert!(
        vterm.any_row(|row| row.contains("Deny")),
        "Deny must be on screen\n{dump}"
    );

    // Hint row MUST appear.
    let hint_visible = vterm
        .any_row(|row| row.contains("select") || row.contains("选择") || row.contains("Enter"));
    assert!(
        hint_visible,
        "hint row with keyboard hint text must appear\n{dump}"
    );

    // Exactly ONE horizontal rule above the first option row.
    // A rule row is a row where every non-space char is the rule char (─ or -).
    let row_of =
        |needle: &str| -> Option<usize> { (0..h).find(|&i| vterm.row_text(i).contains(needle)) };
    let option1_row = row_of("1. ").expect("option 1 row must exist");
    // There should be a rule row at option1_row - 2 (since row - 1 is the header).
    let row_above_header = option1_row
        .checked_sub(2)
        .expect("option 1 must not be at row 0/1");
    let rule_text = vterm.row_text(row_above_header);
    let is_rule =
        !rule_text.trim().is_empty() && rule_text.chars().all(|c| c == '─' || c == '-' || c == ' ');
    assert!(
        is_rule,
        "row above header must be a horizontal rule; got: {:?}\n{dump}",
        rule_text
    );

    // No second rule immediately above the rule row (no bot_rule).
    if let Some(two_above) = row_above_header.checked_sub(1) {
        let two_above_text = vterm.row_text(two_above);
        let is_also_rule = !two_above_text.trim().is_empty()
            && two_above_text
                .chars()
                .all(|c| c == '─' || c == '-' || c == ' ');
        // two_above should NOT be a rule (would mean bot_rule still drawn)
        assert!(
                !is_also_rule,
                "bot_rule must not appear during approval; row {} looks like a second rule: {:?}\n{dump}",
                two_above, two_above_text
            );
    }
}

/// Without an approval panel, the input box and status row are still present
/// (regression guard — normal mode must not be disturbed).
#[test]
fn no_approval_keeps_input_box_and_status() {
    const W: u16 = 80;
    let (mut r, buf) = new_capturing(W, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    let mut vterm = crate::test_term::VirtualTerminal::new(W, 24);

    let status = status_basic(); // model="glm-5", no approval

    r.render(UiLine::InputPrompt {
        buf: "hello world".into(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let dump = vterm.dump();

    // Input box must be visible (the text we typed).
    assert!(
        vterm.any_row(|row| row.contains("hello world")),
        "input text must appear without approval\n{dump}"
    );

    // Status row (model name) must be visible.
    assert!(
        vterm.any_row(|row| row.contains("glm-5")),
        "status row (model='glm-5') must appear without approval\n{dump}"
    );

    // No approval options.
    assert!(
        !vterm.any_row(|row| row.contains("1. ")),
        "no option prefix without approval\n{dump}"
    );
}

#[test]
fn empty_input_renders_next_prompt_as_faint_ghost_text() {
    let (mut r, _counter) = new_counting(80, 24);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;

    let row = r.build_ghost_middle_row("继续审计代码改动", true);
    let chevron_cells = r.caps.prompt_chevron().chars().count();
    let ghost_cells = &row[chevron_cells..];

    assert_eq!(
        ghost_cells
            .iter()
            .filter(|cell| cell.width > 0)
            .map(|cell| cell.ch)
            .collect::<String>(),
        "继续审计代码改动"
    );
    assert!(
        ghost_cells
            .iter()
            .filter(|cell| cell.width > 0)
            .all(|cell| cell.style.faint),
        "recommendation text must use terminal-theme-aware faint styling"
    );
}

/// The footer height reported by `current_footer_rows()` must equal the
/// height that `paint_footer` actually uses — the critical mirror invariant.
///
/// Strategy: for a known minimal setup (todo=0, menu=0, goal=0,
/// attachment=0, 3 options + hint → approval_rows=4) with approval active,
/// the approval-active formula yields:
///   1 (top_rule) + 0 (middle) + 0 (bot_rule) + 0+0+0+0 + 4 (approval) + 0 (status)
///   = 5
/// We assert `current_footer_rows()` returns 5 and that after painting,
/// the body row above the footer is NOT overwritten by footer content.
#[test]
fn footer_height_mirrors_match_during_approval() {
    let _locale = crate::i18n::test_lock();
    crate::i18n::set_locale(crate::i18n::Locale::En);
    const W: u16 = 80;
    const H: u16 = 24;
    let (mut r, buf) = new_capturing(W, H);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;

    // 3 options + 1 hint = approval_rows=4.
    let mut status = StatusLine {
        provider: String::new(),
        todo_scroll: 0,
        tasks_scroll: 0,
        model: String::new(), // no status row (has_status=false → status_rows=0)
        cwd: String::new(),
        history: None,
        search: None,
        command_output: None,
        ctx_used: 0,
        ctx_window: 0,
        hint: None,
        mode_indicator: None,
        bypass_indicator: None,
        session_name: None,
        reasoning_effort: None,
        goal: None,
        todo: None,
        tasks: None,
        subtasks: None,
        approval: None,
        user_input: None,
        pending_messages: Vec::new(),
        next_prompt_suggestion: None,
        round_cap_panel: None,
    };
    status.approval = Some(crate::render::ApprovalPanelView {
        tool: "Bash".into(),
        detail: "cmd".into(),
        options: vec!["Allow once".into(), "Always allow".into(), "Deny".into()],
        selected: 0,
    });

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();

    // approval_rows = 1 header + 3 opts + 1 hint = 5; formula = 1 + 5 = 6.
    let expected_footer_rows = 6usize;
    assert_eq!(
        r.current_footer_rows(),
        expected_footer_rows,
        "current_footer_rows() must equal 1 (top_rule) + 5 (approval) = 6 during approval"
    );

    // Paint and confirm the layout: with no body lines, the bottom-docked
    // footer starts at row H - expected_footer_rows (18 for H=24, rows=6).
    let mut vterm = crate::test_term::VirtualTerminal::new(W, H);
    drain_into_vterm(&buf, &mut vterm);
    let footer_top = (H as usize).saturating_sub(expected_footer_rows);
    let top_rule_row_text = vterm.row_text(footer_top);
    let is_rule = !top_rule_row_text.trim().is_empty()
        && top_rule_row_text
            .chars()
            .all(|c| c == '─' || c == '-' || c == ' ');
    assert!(
        is_rule,
        "row {footer_top} must be a top rule; got: {:?}",
        top_rule_row_text
    );
    let header_row = vterm.row_text(footer_top + 1);
    assert!(
        header_row.contains("Allow"),
        "row {} must be the header row; got: {:?}",
        footer_top + 1,
        header_row
    );
    let option_row = vterm.row_text(footer_top + 2);
    assert!(
        option_row.contains("1. "),
        "row {} must be the first approval option; got: {:?}",
        footer_top + 2,
        option_row
    );
    // Everything above the bottom-docked footer is blank with an empty body.
    for row in 0..footer_top {
        assert!(
            vterm.row_text(row).trim().is_empty(),
            "row {row} above the footer must be blank; got: {:?}",
            vterm.row_text(row)
        );
    }
}

// helper: collect body_lines chars, skipping wide-glyph continuation cells
// (width==0) so CJK "上手提示" doesn't become "上 手 提 示".
fn body_text(r: &RetainedRenderer<CountingSink>) -> String {
    r.body_lines
        .iter()
        .flatten()
        .filter(|c| c.width != 0)
        .map(|c| c.ch)
        .collect()
}

// helper: extract "/xxx" tokens from the rendered welcome body
fn tip_cmds(r: &RetainedRenderer<CountingSink>) -> Vec<String> {
    body_text(r)
        .split_whitespace()
        .filter(|w| w.starts_with('/'))
        .map(|w| w.to_string())
        .collect()
}

#[test]
fn welcome_banner_starts_at_top_without_leading_blank_gap() {
    let (mut r, buf) = new_capturing(100, 30);
    let mut vterm = crate::test_term::VirtualTerminal::new(100, 30);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    r.caps.modern_emulator = true;
    r.render(UiLine::Welcome {
        model: "GLM-5.2".into(),
        working_dir: "~/proj".into(),
    });
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status_basic(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    let grid = vterm.dump();
    assert!(
        vterm.row_text(0).contains("JeikCode"),
        "welcome header must start at row 0 (no large blank gap above the logo):\n{grid}"
    );
    assert!(
        vterm.any_row(|row| row.contains('█') || row.contains('▀') || row.contains('▄')),
        "blue J logo must render in the welcome banner:\n{grid}"
    );
}

#[test]
fn welcome_wide_has_mascot_and_pinned_provider() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    r.caps.modern_emulator = true; // half-block+bg art needs a bg-capable emulator
    r.push_welcome("GLM-5.2", "~/proj");
    let text = body_text(&r);
    assert!(text.contains('▀'), "mascot half-blocks must be present");
    assert!(
        text.contains("/provider"),
        "pinned /provider must be present"
    );
    assert!(
        text.contains("Tips for getting started") || text.contains("上手提示"),
        "tips heading present"
    );
}

#[test]
fn welcome_wide_uses_multi_tip_columns_with_curated_recommendations() {
    let (mut r, _c) = new_counting(140, 40);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    r.caps.modern_emulator = true;
    r.push_welcome("GLM-5.2", "~/proj");
    let rows: Vec<String> = r
        .body_lines
        .iter()
        .map(|row| {
            row.iter()
                .filter(|c| c.width != 0)
                .map(|c| c.ch)
                .collect::<String>()
        })
        .collect();
    let joined = rows.join("\n");
    for cmd in [
        "/provider",
        "/modelsadd",
        "/tokens",
        "/webui",
        "/new",
        "/sessions",
        "/language",
        "Ctrl+T",
        "PageUp/Down",
        "Ctrl+PgUp/PgDn",
    ] {
        assert!(
            joined.contains(cmd),
            "missing welcome tip {cmd} in:\n{joined}"
        );
    }
    // The second column reuses the right-hand space beside the mascot/tips.
    let provider_row = rows
        .iter()
        .find(|row| row.contains("/provider"))
        .expect("provider tip row");
    assert!(
        provider_row.contains("/new"),
        "second tip column should share the /provider row at 140 cols: {provider_row:?}"
    );
    assert!(
        provider_row.contains("PageUp/Down"),
        "third tip column should share the /provider row at 140 cols: {provider_row:?}"
    );
    let models_row = rows
        .iter()
        .find(|row| row.contains("/modelsadd"))
        .expect("modelsadd tip row");
    assert!(
        models_row.contains("/sessions"),
        "second tip column should share the /modelsadd row: {models_row:?}"
    );
    assert!(
        models_row.contains("Ctrl+PgUp/PgDn"),
        "third tip column second row should share the /modelsadd row: {models_row:?}"
    );
    let tokens_row = rows
        .iter()
        .find(|row| row.contains("/tokens"))
        .expect("tokens tip row");
    assert!(
        tokens_row.contains("/language"),
        "second tip column should share the /tokens row: {tokens_row:?}"
    );
    let webui_row = rows
        .iter()
        .find(|row| row.contains("/webui"))
        .expect("webui tip row");
    assert!(
        webui_row.contains("Ctrl+T"),
        "second tip column should share the /webui row: {webui_row:?}"
    );
    // The bracket-free blue "J" uses a refined blue palette (no bright
    // sky-blue / cyan / old orange avatar pixels).
    assert!(
        r.build_mascot_rows().iter().flatten().any(|c| {
            matches!(c.ch, '█' | '▀' | '▄')
                && c.style.fg == Some(crossterm::style::Color::AnsiValue(68))
        }),
        "welcome mascot must use the refined JeikCode blue J palette"
    );
    assert!(
        !r.build_mascot_rows().iter().flatten().any(|c| matches!(
            c.style.fg,
            Some(crossterm::style::Color::AnsiValue(51))
                | Some(crossterm::style::Color::AnsiValue(75))
                | Some(crossterm::style::Color::AnsiValue(105))
                | Some(crossterm::style::Color::AnsiValue(141))
                | Some(crossterm::style::Color::AnsiValue(202))
        )),
        "old bright sky-blue / orange mascot pixels must be gone"
    );
}

#[test]
fn welcome_colors_off_omits_mascot() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = false;
    r.push_welcome("GLM-5.2", "~/proj");
    let text = body_text(&r);
    assert!(!text.contains('▀'), "no mascot when colors are disabled");
    assert!(
        text.contains("/provider"),
        "tips still present without color"
    );
}

#[test]
fn welcome_fg_only_mascot_renders_on_non_modern_emulator() {
    // FinalShell-like: colours + unicode present, but NOT a modern emulator
    // (no WT_SESSION / TERM_PROGRAM, e.g. bare SSH). Such terminals may drop
    // per-cell backgrounds, but the J logo is foreground-only block art
    // (█/▀/▄, one colour per cell), so it must still render.
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    r.caps.modern_emulator = false;
    r.caps.jediterm = false;
    r.push_welcome("GLM-5.2", "~/proj");
    let text = body_text(&r);
    assert!(
        text.contains('█') || text.contains('▀') || text.contains('▄'),
        "foreground-only J mascot must render on non-modern emulators"
    );
    assert!(text.contains("/provider"), "tips still present");
}

#[test]
fn jediterm_input_wrap_reserves_last_column() {
    // A CJK line exactly filling the normal budget (width-2 cols) must wrap
    // to one MORE row on JediTerm (budget width-3): the last column is
    // reserved so no glyph reaches the edge and triggers JediTerm's own
    // soft-wrap, which duplicated/garbled the row (DevEco Studio report).
    let (mut r, _c) = new_counting(100, 30);
    r.input_buf = "中".repeat(49); // 49 wide chars = 98 cols = width(100) - 2
    r.input_cursor_byte = 0;
    r.caps.jediterm = false;
    let normal = r.current_footer_rows();
    r.caps.jediterm = true;
    let jedi = r.current_footer_rows();
    assert!(
            jedi > normal,
            "JediTerm must reserve the last column → one extra wrapped row; normal={normal} jedi={jedi}"
        );
}

#[test]
fn welcome_rows_never_exceed_width() {
    // With the wider (13-cell) mascot, the two-column tips layout must only
    // engage when the widest tip fits: NO composed row may exceed the
    // terminal width, or the emulator hard-wraps it and the column
    // fragments. Check a range of widths (narrow → wide, both stacked and
    // two-column regimes) with the mascot shown.
    for w in [50usize, 60, 72, 80, 100, 120] {
        let (mut r, _c) = new_counting(w as u16, 40);
        r.caps.colors = true;
        r.caps.unicode_symbols = true;
        r.caps.modern_emulator = true;
        let rows = r.build_welcome_rows("GLM-5.2", "~/some/project/path", &[0, 1, 2, 3]);
        for (i, row) in rows.iter().enumerate() {
            let rw: usize = row.iter().map(|c| c.width as usize).sum();
            assert!(
                rw <= w,
                "width {w}: welcome row {i} is {rw} cols (> {w}) — would wrap"
            );
        }
    }
}

#[test]
fn welcome_reflow_keeps_same_tips() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = true;
    r.push_welcome("GLM-5.2", "~/proj");
    let before: Vec<String> = tip_cmds(&r);
    r.reflow_welcome_prefix();
    let after: Vec<String> = tip_cmds(&r);
    assert_eq!(before, after, "reflow must not re-roll the random tips");
}

/// The REAL resize path is `reflow_body_to_current_width` (it clears
/// `welcome_banner` and replays `body_log`, re-emitting `UiLine::Welcome`),
/// NOT `reflow_welcome_prefix`. A resize must not re-roll the random tips.
#[test]
fn welcome_resize_via_body_replay_keeps_same_tips() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = true;
    r.render(UiLine::Welcome {
        model: "GLM-5.2".into(),
        working_dir: "~/proj".into(),
    });
    let before = tip_cmds(&r);
    r.reflow_body_to_current_width();
    let after = tip_cmds(&r);
    assert_eq!(
        before, after,
        "resize (body_log replay) must not re-roll tips"
    );
    assert!(
        before.iter().any(|c| c == "/provider"),
        "pinned /provider present"
    );
}

/// A cell whose TOP pixel is transparent but bottom is coloured must use the
/// lower-half block `▄` (colour on fg, transparent bg), NOT `▀` with a `None`
/// fg — the latter paints the top half in the terminal's default foreground
/// (a dark bar on a light background / wrong colour), which is the mascot
/// "dark bar across the ears" bug.
#[test]
fn build_mascot_rows_transparent_top_uses_lower_half_block() {
    use super::mascot_cell;
    let blue = crate::render::mascot::mascot_color(b'B');
    // Branch logic (mascot-independent): a transparent-top + coloured-bottom
    // pixel MUST render as lower-half `▄` (colour on fg), never `▀` with a
    // None fg (which paints the top half in the default fg — the dark-bar bug).
    let c = mascot_cell(None, blue);
    assert_eq!(
        c.ch, '\u{2584}',
        "transparent-top pixel must render as lower-half '▄'"
    );
    assert!(
        c.style.fg.is_some(),
        "'▄' carries the bottom colour on its fg"
    );
    assert_eq!(mascot_cell(blue, None).ch, '\u{2580}'); // top-only → '▀'
    let full = mascot_cell(blue, blue);
    assert_eq!(full.ch, '\u{2588}'); // same colour → foreground-only '█'
    assert!(
        full.style.bg.is_none(),
        "same-colour cell needs no background"
    );
    let mixed = mascot_cell(blue, Some(Color::AnsiValue(62)));
    assert_eq!(mixed.ch, '\u{2580}');
    assert!(
        mixed.style.bg.is_some(),
        "mixed-colour cell uses bg fallback"
    );
    assert_eq!(mascot_cell(None, None), Cell::blank()); // both transparent → blank

    // And the actual mascot never emits the buggy `▀`-with-None-fg cell and
    // never requires cell-background support.
    let (r, _c) = new_counting(80, 24);
    assert!(
        r.build_mascot_rows()
            .iter()
            .flatten()
            .all(|c| !(c.ch == '\u{2580}' && c.style.fg.is_none())),
        "'▀' with no fg paints the top half as the terminal default fg"
    );
    assert!(
        r.build_mascot_rows()
            .iter()
            .flatten()
            .all(|c| c.style.bg.is_none()),
        "foreground-only J art must never require per-cell backgrounds"
    );
}

/// On a terminal that can't render half-block glyphs (classic Windows
/// console → `unicode_symbols = false`), the mascot must be omitted rather
/// than downgraded to a `#`-soup. Tips still render.
#[test]
fn welcome_no_unicode_omits_mascot() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = true;
    r.caps.unicode_symbols = false;
    r.push_welcome("GLM-5.2", "~/proj");
    let text = body_text(&r);
    assert!(
        !text.contains('#'),
        "mascot must be omitted, not '#'-downgraded"
    );
    assert!(!text.contains('\u{2580}') && !text.contains('\u{2584}') && !text.contains('\u{2588}'));
    assert!(
        text.contains("/provider"),
        "tips still present without a mascot"
    );
}

/// When the tips column is TALLER than the mascot (e.g. the 4-row mascot vs
/// a 5-row tips block), the overflow tips must NOT land on the cwd/model
/// rows. Regression: a `/tip` was merged onto the cwd bullet
/// (`∙ proj/goal   set a goal…`). cwd/model must render BELOW the two-column
/// block, never zipped into it.
#[test]
fn welcome_tall_tips_do_not_merge_into_cwd_row() {
    let (mut r, _c) = new_counting(120, 30);
    r.caps.colors = true;
    r.caps.unicode_symbols = true;
    // slash-free cwd/model so any '/' on the cwd row can only be a leaked tip
    r.push_welcome("glm", "proj");
    let cwd_row: String = r
        .body_lines
        .iter()
        .find(|row| {
            row.iter()
                .map(|c| c.ch)
                .collect::<String>()
                .contains("proj")
        })
        .expect("cwd row present")
        .iter()
        .map(|c| c.ch)
        .collect();
    assert!(
        !cwd_row.contains('/'),
        "a tip leaked onto the cwd row: {cwd_row:?}"
    );
}

/// With colours disabled the mascot is omitted, so the welcome must STACK
/// (tips below path/model), never render a two-column layout that would
/// staircase the tips onto the cwd/model rows.
#[test]
fn welcome_colors_off_stacks_tips_below_not_beside() {
    let (mut r, _c) = new_counting(100, 30);
    r.caps.colors = false;
    r.push_welcome("GLM-5.2", "~/proj");
    let collides = r.body_lines.iter().any(|row| {
        let s: String = row.iter().map(|c| c.ch).collect();
        s.contains("GLM-5.2") && s.contains("/provider")
    });
    assert!(
        !collides,
        "colors-off must stack tips below path/model, not beside them"
    );
}

#[test]
fn retained_pending_footer_grow_then_diff_push_restores_covered_tool_rows() {
    use crate::render::ToolGroupChild;
    let w: u16 = 92;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let mut status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_before = (h as usize).saturating_sub(r.current_footer_rows());
    for i in 0..cap_before.saturating_sub(3) {
        r.render(UiLine::AssistantText(format!("filler-{i:02}\n")));
    }
    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "● Running 2 tools".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Editing(calculator.py)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ RunCommand calculator.py --demo".into(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // 模拟工具执行途中发来 steer：临时 pending 面板向上盖住最后两行工具名。
    status.pending_messages = vec!["你先弄一个会自动换行的程序".into()];
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // 连续推入多行 diff，逼迫之前被盖住的工具名行进入 scrollback。
    let mut diff = String::from("@@ -1,12 +1,12 @@\n");
    for i in 1..=12 {
        diff.push_str(&format!("-old line {i}\n+new line {i}\n"));
    }
    r.render(UiLine::EditDiffBlock(
        crate::render::diff::parse_unified_diff(&diff, 120),
    ));
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let mut all_lines = vterm.scrollback_texts();
    for row in 0..h as usize {
        all_lines.push(vterm.row_text(row));
    }
    let joined = all_lines.join("\n");
    let scrollback = vterm.scrollback_texts().join("\n");
    assert!(
        joined.contains("Editing(calculator.py)"),
        "covered edit child row disappeared:\n{joined}"
    );
    assert!(
        joined.contains("RunCommand calculator.py --demo"),
        "covered command child row disappeared:\n{joined}"
    );
    assert!(
        !scrollback.contains("你先弄一个会自动换行的程序"),
        "transient steer preview leaked into scrollback:\n{scrollback}"
    );
}

#[test]
fn tool_group_settle_replaces_running_rows_with_inline_diff_blocks() {
    use crate::render::{ToolGroupChild, ToolGroupSettledItem};
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b1".into(),
        header: "● Running 2 tools".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Editing(one.rs)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ RunCommand echo ok".into(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);
    assert!(vterm.dump().contains("Editing(one.rs)"));

    let diff_entries =
        crate::render::diff::parse_unified_diff("@@ -1,1 +1,1 @@\n-old\n+new\n", 120);
    r.render(UiLine::ToolGroupSettle {
        batch_id: "b1".into(),
        items: vec![
            ToolGroupSettledItem {
                success: true,
                summary: "Edit(one.rs)".into(),
                child_text: "  └ Edit(one.rs) (+1 -1)".into(),
                diff_stats: Some((1, 1)),
                diff_entries,
            },
            ToolGroupSettledItem {
                success: true,
                summary: "RunCommand echo ok".into(),
                child_text: "  └ RunCommand echo ok → 1 line".into(),
                diff_stats: None,
                diff_entries: Vec::new(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    assert!(
        !dump.contains("Editing(one.rs)"),
        "running label should be replaced on settle:\n{dump}"
    );
    let edit_pos = dump
        .find("Edit(one.rs) (+1 -1)")
        .expect("settled edit header missing");
    let diff_pos = dump.find("1 - old").expect("diff row missing");
    let cmd_pos = dump
        .find("RunCommand echo ok → 1 line")
        .expect("sibling command row missing");
    assert!(
        edit_pos < diff_pos && diff_pos < cmd_pos,
        "diff must sit directly below its Edit row and before sibling:\n{dump}"
    );
}

#[test]
fn tool_group_settle_after_steer_cover_preserves_header_and_diff_order() {
    use crate::render::{ToolGroupChild, ToolGroupSettledItem};
    let w: u16 = 92;
    let h: u16 = 24;
    let (mut r, buf) = new_capturing(w, h);
    let mut vterm = crate::test_term::VirtualTerminal::new(w, h);
    let mut status = status_basic();

    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status: status.clone(),
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let cap_before = (h as usize).saturating_sub(r.current_footer_rows());
    for i in 0..cap_before.saturating_sub(3) {
        r.render(UiLine::AssistantText(format!("line-{i:02}\n")));
    }
    r.render(UiLine::ToolGroupRender {
        batch_id: "b2".into(),
        header: "● Running 2 tools".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Editing(calculator.py)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ RunCommand calculator.py --demo".into(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    status.pending_messages = vec!["测试 steer 覆盖".into()];
    r.render(UiLine::InputPrompt {
        buf: String::new(),
        cursor_byte: 0,
        menu: None,
        status,
        attachments: Vec::new(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let mut diff = String::from("@@ -1,10 +1,10 @@\n");
    for i in 1..=10 {
        diff.push_str(&format!("-before {i}\n+after {i}\n"));
    }
    let diff_entries = crate::render::diff::parse_unified_diff(&diff, 120);
    r.render(UiLine::ToolGroupSettle {
        batch_id: "b2".into(),
        items: vec![
            ToolGroupSettledItem {
                success: true,
                summary: "Edit(calculator.py)".into(),
                child_text: "  └ Edit(calculator.py) (+10 -10)".into(),
                diff_stats: Some((10, 10)),
                diff_entries,
            },
            ToolGroupSettledItem {
                success: true,
                summary: "RunCommand calculator.py --demo".into(),
                child_text: "  └ RunCommand calculator.py --demo → 2 lines".into(),
                diff_stats: None,
                diff_entries: Vec::new(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let mut all_lines = vterm.scrollback_texts();
    for row in 0..h as usize {
        all_lines.push(vterm.row_text(row));
    }
    let joined = all_lines.join("\n");
    let scrollback = vterm.scrollback_texts().join("\n");
    let hdr_pos = joined
        .find("● Running 2 tools")
        .expect("batch header missing");
    let edit_pos = joined
        .find("Edit(calculator.py) (+10 -10)")
        .expect("edit row missing");
    let diff_pos = joined.find("1 - before 1").expect("diff row missing");
    let cmd_pos = joined
        .find("RunCommand calculator.py --demo → 2 lines")
        .expect("command row missing");
    assert!(
        hdr_pos < edit_pos && edit_pos < diff_pos && diff_pos < cmd_pos,
        "unexpected transcript order:\n{joined}"
    );
    assert!(
        !scrollback.contains("测试 steer 覆盖"),
        "transient steer leaked into scrollback:\n{scrollback}"
    );
}

#[test]
fn tool_group_settle_fallback_keeps_header_when_group_frozen() {
    use crate::render::{ToolGroupChild, ToolGroupSettledItem};
    let (mut r, buf) = new_capturing(80, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(80, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b3".into(),
        header: "● Editing 1 file".into(),
        children: vec![ToolGroupChild {
            call_id: "c1".into(),
            text: "  └ Editing(one.rs)".into(),
        }],
    });
    r.render(UiLine::AssistantText("interleaved output\n".into()));
    let diff_entries =
        crate::render::diff::parse_unified_diff("@@ -1,1 +1,1 @@\n-old\n+new\n", 120);
    r.render(UiLine::ToolGroupSettle {
        batch_id: "b3".into(),
        items: vec![ToolGroupSettledItem {
            success: true,
            summary: "Edit(one.rs)".into(),
            child_text: "  └ Edit(one.rs) (+1 -1)".into(),
            diff_stats: Some((1, 1)),
            diff_entries,
        }],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    let interleaved_pos = dump
        .find("interleaved output")
        .expect("interleaved output missing");
    let edit_pos = dump
        .find("Edit(one.rs) (+1 -1)")
        .expect("fallback header missing");
    let diff_pos = dump.find("1 - old").expect("diff row missing");
    assert!(
        interleaved_pos < edit_pos && edit_pos < diff_pos,
        "frozen fallback must still keep tool header above diff:\n{dump}"
    );
}

#[test]
fn tool_group_child_settle_expands_finished_diff_while_sibling_keeps_updating() {
    use crate::render::{ToolGroupChild, ToolGroupSettledItem};
    let (mut r, buf) = new_capturing(92, 24);
    let mut vterm = crate::test_term::VirtualTerminal::new(92, 24);

    r.render(UiLine::ToolGroupRender {
        batch_id: "b4".into(),
        header: "● Running 2 tools".into(),
        children: vec![
            ToolGroupChild {
                call_id: "c1".into(),
                text: "  └ Editing(a.py)".into(),
            },
            ToolGroupChild {
                call_id: "c2".into(),
                text: "  └ Running pytest".into(),
            },
        ],
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    // c1 先完成并立即展开 diff，c2 仍保持运行中并继续刷新进度。
    let diff_entries =
        crate::render::diff::parse_unified_diff("@@ -1,1 +1,1 @@\n-old_a\n+new_a\n", 120);
    r.render(UiLine::ToolGroupChildSettle {
        batch_id: "b4".into(),
        call_id: "c1".into(),
        item: ToolGroupSettledItem {
            success: true,
            summary: "Edit(a.py)".into(),
            child_text: "  └ Edit(a.py) (+1 -1)".into(),
            diff_stats: Some((1, 1)),
            diff_entries,
        },
    });
    r.render(UiLine::ToolGroupChildUpdate {
        batch_id: "b4".into(),
        call_id: "c2".into(),
        new_text: "  └ Running pytest · 12 passed".into(),
    });
    r.flush_deferred();
    drain_into_vterm(&buf, &mut vterm);

    let dump = vterm.dump();
    assert!(
        !dump.contains("Editing(a.py)"),
        "c1 should switch to Edit:\n{dump}"
    );
    let edit_pos = dump.find("Edit(a.py) (+1 -1)").expect("c1 summary missing");
    let diff_pos = dump.find("1 - old_a").expect("c1 diff missing");
    let sib_pos = dump
        .find("Running pytest · 12 passed")
        .expect("c2 live progress missing");
    assert!(
        edit_pos < diff_pos && diff_pos < sib_pos,
        "c1 diff must sit above live c2 progress:\n{dump}"
    );
}
