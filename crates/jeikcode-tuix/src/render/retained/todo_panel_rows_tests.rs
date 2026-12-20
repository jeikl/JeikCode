use super::*;
use jeikcode_capabilities::tools::todo::TodoStatus;

fn items(spec: &[(TodoStatus, &str)]) -> Vec<(TodoStatus, String)> {
    spec.iter().map(|(s, c)| (*s, c.to_string())).collect()
}

#[test]
fn header_plus_all_when_fits() {
    let it = items(&[
        (TodoStatus::Completed, "a"),
        (TodoStatus::InProgress, "b"),
        (TodoStatus::Pending, "c"),
    ]);
    let rows = todo_panel_rows(&it, 1, 1, 3, MAX_TODO_PANEL_ROWS, 0);
    // The whole list fits (3 items ≤ budget) → show EVERY item in order with its
    // real status (no fold): [Spacer, Header, Completed, InProgress, Pending] = 5 rows.
    assert_eq!(rows.len(), 5);
    assert!(matches!(rows[0], TodoPanelRow::Spacer));
    assert!(matches!(
        rows[1],
        TodoPanelRow::Header {
            completed: 1,
            in_progress: 1,
            total: 3
        }
    ));
    assert!(
        matches!(&rows[2], TodoPanelRow::Item { index: 0, status: TodoStatus::Completed, content, .. } if content == "a")
    );
    assert!(
        matches!(&rows[3], TodoPanelRow::Item { index: 1, status: TodoStatus::InProgress, content, .. } if content == "b")
    );
    assert!(
        matches!(&rows[4], TodoPanelRow::Item { index: 2, status: TodoStatus::Pending, content, .. } if content == "c")
    );
}

#[test]
fn no_fold_when_none_completed() {
    let it = items(&[(TodoStatus::InProgress, "b"), (TodoStatus::Pending, "c")]);
    let rows = todo_panel_rows(&it, 0, 1, 2, MAX_TODO_PANEL_ROWS, 0);
    // Both items fit → shown individually (in-progress + pending), no More.
    assert!(rows.iter().any(|r| matches!(
        r,
        TodoPanelRow::Item {
            status: TodoStatus::InProgress,
            ..
        }
    )));
    assert!(rows.iter().any(|r| matches!(
        r,
        TodoPanelRow::Item {
            status: TodoStatus::Pending,
            ..
        }
    )));
    assert!(!rows.iter().any(|r| matches!(r, TodoPanelRow::More { .. })));
}

#[test]
fn pending_overflow_becomes_more() {
    let it = items(&[
        (TodoStatus::InProgress, "ip"),
        (TodoStatus::Pending, "p1"),
        (TodoStatus::Pending, "p2"),
        (TodoStatus::Pending, "p3"),
        (TodoStatus::Pending, "p4"),
    ]);
    // max_rows=4: body_budget = 4-2 = 2. ip takes 1, pend_budget=1 → shown=0, hidden=4.
    // Result: [Spacer, Header, ip, More{4}] = 4 rows.
    let rows = todo_panel_rows(&it, 0, 1, 5, 4, 0);
    assert_eq!(rows.len(), 4);
    assert!(matches!(rows[0], TodoPanelRow::Spacer));
    assert!(matches!(
        rows.last().unwrap(),
        TodoPanelRow::More { hidden: 4 }
    ));
}

#[test]
fn in_progress_survives_tight_budget() {
    // body_budget = max_rows - 2 (Spacer + Header). With max_rows=3: budget=1.
    // in-progress wins the single body slot over the completed fold.
    let it = items(&[
        (TodoStatus::Completed, "done"),
        (TodoStatus::InProgress, "ip"),
    ]);
    let rows = todo_panel_rows(&it, 1, 1, 2, 3, 0);
    assert_eq!(rows.len(), 3);
    assert!(matches!(rows[0], TodoPanelRow::Spacer));
    assert!(matches!(rows[1], TodoPanelRow::Header { .. }));
    assert!(matches!(
        &rows[2],
        TodoPanelRow::Item {
            status: TodoStatus::InProgress,
            ..
        }
    ));
}

#[test]
fn never_exceeds_max_rows() {
    let mut it = items(&[(TodoStatus::InProgress, "ip"), (TodoStatus::Completed, "c")]);
    for i in 0..20 {
        it.push((TodoStatus::Pending, format!("p{i}")));
    }
    let rows = todo_panel_rows(&it, 1, 1, 22, MAX_TODO_PANEL_ROWS, 0);
    assert!(rows.len() <= MAX_TODO_PANEL_ROWS);
}

#[test]
fn mostly_done_shows_recent_window_not_a_fold() {
    // 11 completed + 1 open. The frontier (the open task) is the last item, so the
    // window is the last `body_budget` (5) items — recent completed shown INDIVIDUALLY
    // plus the open one. No fold, no `+N more` (nothing hidden after the frontier).
    let mut it: Vec<(TodoStatus, String)> = (1..=11)
        .map(|i| (TodoStatus::Completed, format!("s{i}")))
        .collect();
    it.push((TodoStatus::Pending, "final".into()));
    let rows = todo_panel_rows(&it, 11, 0, 12, MAX_TODO_PANEL_ROWS, 0); // MAX_TODO_PANEL_ROWS = 7
    assert_eq!(rows.len(), 7, "Spacer + Header + 5 items");
    assert!(
        !rows.iter().any(|r| matches!(r, TodoPanelRow::More { .. })),
        "frontier at end → no More"
    );
    // Window is items[7..12] = #8..#12, each shown with its real index + status.
    assert!(matches!(
        &rows[2],
        TodoPanelRow::Item {
            index: 7,
            status: TodoStatus::Completed,
            ..
        }
    ));
    assert!(
        matches!(&rows[6], TodoPanelRow::Item { index: 11, status: TodoStatus::Pending, content, .. } if content == "final")
    );
}

#[test]
fn tight_budget_drops_spacer_and_respects_cap() {
    // On a very short terminal (todo_panel_cap can return 1), the cosmetic
    // Spacer must be dropped so we never emit more rows than max_rows.
    let it = items(&[(TodoStatus::InProgress, "ip"), (TodoStatus::Pending, "p")]);
    // max_rows=1: header only, no spacer, no body.
    let rows = todo_panel_rows(&it, 0, 1, 2, 1, 0);
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0], TodoPanelRow::Header { .. }));
    // max_rows=2: spacer + header, no body budget left.
    let rows = todo_panel_rows(&it, 0, 1, 2, 2, 0);
    assert_eq!(rows.len(), 2);
    assert!(matches!(rows[0], TodoPanelRow::Spacer));
    assert!(matches!(rows[1], TodoPanelRow::Header { .. }));
}

#[test]
fn todo_panel_scroll_shifts_window_and_restores_auto() {
    let mut it = items(&[(TodoStatus::InProgress, "ip")]);
    for i in 0..10 {
        it.push((TodoStatus::Pending, format!("p{i}")));
    }
    let auto = todo_panel_rows(&it, 0, 1, 11, MAX_TODO_PANEL_ROWS, 0);
    let down = todo_panel_rows(&it, 0, 1, 11, MAX_TODO_PANEL_ROWS, 3);
    assert_ne!(auto, down, "scrolling must show a different item window");
    assert!(
        matches!(down.first(), Some(TodoPanelRow::Spacer)),
        "header chrome stays pinned"
    );
    let first_visible_index = |rows: &[TodoPanelRow]| {
        rows.iter().find_map(|r| match r {
            TodoPanelRow::Item { index, .. } => Some(*index),
            _ => None,
        })
    };
    assert!(
        first_visible_index(&down) > first_visible_index(&auto),
        "positive scroll moves toward later items"
    );
}

#[test]
fn build_todo_rows_draws_scrollbar_and_supports_scrolling() {
    use crate::terminal::{EnvView, TerminalCaps};
    let caps = TerminalCaps::from_env(EnvView {
        is_stdout_tty: true,
        term: Some("xterm-256color".into()),
        colorterm: Some("truecolor".into()),
        lang: Some("en_US.UTF-8".into()),
        ..Default::default()
    });
    let mut r = RetainedRenderer::with_writer(Vec::<u8>::new(), caps, 80, 24);
    let mut items = vec![(TodoStatus::InProgress, "wire it".to_string())];
    for i in 0..10 {
        items.push((TodoStatus::Pending, format!("task {i}")));
    }
    let todo = crate::render::TodoProgress {
        current: Some("wire it".into()),
        completed: 0,
        in_progress: 1,
        total: 11,
        items,
    };
    r.status.todo_scroll = 0;
    let auto = r.build_todo_rows(&todo, 40);
    let text = |cells: &Vec<Cell>| cells.iter().map(|c| c.ch).collect::<String>();
    assert!(
        auto.iter().any(|row| text(row).contains('█')),
        "overflowing todo panel must draw a scrollbar thumb: {:?}",
        auto.iter().map(text).collect::<Vec<_>>()
    );
    r.status.todo_scroll = 3;
    let scrolled = r.build_todo_rows(&todo, 40);
    let joined = |rows: &[Vec<Cell>]| rows.iter().map(text).collect::<Vec<_>>().join("\n");
    assert_ne!(
        joined(&auto),
        joined(&scrolled),
        "PageUp/PageDown scroll offset must shift the visible todo items"
    );
}

#[test]
fn build_todo_rows_header_and_inprogress() {
    use crate::terminal::{EnvView, TerminalCaps};
    use jeikcode_capabilities::tools::todo::TodoStatus;
    let caps = TerminalCaps::from_env(EnvView {
        is_stdout_tty: true,
        term: Some("xterm-256color".into()),
        colorterm: Some("truecolor".into()),
        lang: Some("en_US.UTF-8".into()),
        ..Default::default()
    });
    let r = RetainedRenderer::with_writer(Vec::<u8>::new(), caps, 80, 24);
    let todo = crate::render::TodoProgress {
        current: Some("wire it".into()),
        completed: 1,
        in_progress: 1,
        total: 3,
        items: vec![
            (TodoStatus::Completed, "done a".into()),
            (TodoStatus::InProgress, "wire it".into()),
            (TodoStatus::Pending, "later".into()),
        ],
    };
    let rows = r.build_todo_rows(&todo, 40);
    let text = |cells: &Vec<Cell>| cells.iter().map(|c| c.ch).collect::<String>();
    use crate::render::theme::Palette;
    // rows[0] is the blank Spacer row — no cells.
    assert!(rows[0].is_empty(), "first row must be the blank spacer");
    // rows[1] is the header: `Tasks` bold + `(N done, M in progress, K open)` detail.
    assert!(
        text(&rows[1]).contains("Tasks (")
            && text(&rows[1]).contains("1 done")
            && text(&rows[1]).contains("1 in progress")
            && text(&rows[1]).contains("1 open"),
        "header must be 'Tasks (1 done, 1 in progress, 1 open)', got: {:?}",
        text(&rows[1])
    );
    assert!(rows[1].iter().any(|c| c.style.bold), "header title is bold");
    assert!(
        rows[1].iter().all(|c| c.style.fg != Some(Palette::BRAND)),
        "header must carry no Brand (pink) color"
    );
    // the in-progress row: filled checkbox glyph is bold + Brand (pink),
    // the body text is bold default fg. Both are bold; only the glyph is pink.
    let ip = rows
        .iter()
        .find(|row| text(row).contains("wire it"))
        .unwrap();
    assert!(ip.iter().any(|c| c.style.bold), "in-progress task is bold");
    assert!(
        ip.iter().any(|c| c.style.fg == Some(Palette::BRAND)),
        "in-progress checkbox glyph must be Brand-coloured (filled square stands out)"
    );
    // Tasks-panel style: every item carries a `#N` positional number.
    assert!(
        text(ip).contains('#'),
        "item must show a #N number, got: {:?}",
        text(ip)
    );
}
