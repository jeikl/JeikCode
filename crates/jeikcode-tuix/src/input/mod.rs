// crates/jeikcode-tuix/src/input/mod.rs
pub mod history;
pub mod key_action;
pub mod reader;

use crossterm::event::KeyEvent;

/// Events the input thread sends to the main async loop.
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// A key was pressed (raw mode).
    Key(KeyEvent),
    /// A bracketed-paste payload arrived.
    Paste(String),
    /// Stdin closed (reader thread exiting).
    Eof,
    /// Terminal window resized; carries the new `(cols, rows)`.
    /// The event loop forwards this to the renderer so the DECSTBM
    /// scroll region can re-flow to the new height (footer stays
    /// pinned at `[H - footer_rows + 1, H]`).
    Resize(u16, u16),
    /// Mouse scroll wheel. `delta` lines: negative = up (older
    /// content), positive = down (newer). Coordinates are 1-based.
    MouseScroll { delta: i32, column: u16, row: u16 },
    /// Left mouse button pressed at (column, row), 1-based.
    MouseDown { column: u16, row: u16 },
    /// Left mouse button dragged at (column, row), 1-based.
    MouseDrag { column: u16, row: u16 },
    /// Left mouse button released at (column, row), 1-based.
    MouseUp { column: u16, row: u16 },
}
