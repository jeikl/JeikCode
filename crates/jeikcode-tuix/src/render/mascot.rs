//! Baked pixel-art blue "J" emblem for the welcome banner.
//!
//! 12 cells wide × 6 rows. A simplified, bracket-free take on the blue "J"
//! mark from `assets/jeikcode-logo.svg` / `assets/jeikcode-avatar-github.png`,
//! painted with a refined blue gradient (ice highlight → cobalt → royal indigo
//! → deep slate blue) instead of bright cyan/sky blue.
//!
//! Each row is `2 * MASCOT_WIDTH` chars: two chars per cell `(top, bottom)`.
//! Every coloured cell uses one colour, so the renderer can draw it with
//! foreground-only `█`/`▀`/`▄` blocks and never depends on per-cell background
//! support.
//! Legend: '.' transparent, 'H' ice highlight, 'B' cobalt, 'I' indigo,
//! 'D' deep slate blue.

use crossterm::style::Color;

pub const MASCOT_WIDTH: usize = 12;

pub const MASCOT_ROWS: [&str; 6] = [
    ".....HHHHHHHHHBBBBBBBB.B",
    "....B.B.B.B.BBBBBBB.B.B.",
    "............BBBBBB......",
    ".D.D........IIIIII......",
    "DDDDDD.I.I.IIIIIII......",
    "..I.IIIIIIIIIIIII.......",
];

/// Map a legend byte to its 256-color value; `.` (transparent) → None.
pub fn mascot_color(subpixel: u8) -> Option<Color> {
    match subpixel {
        b'H' => Some(Color::AnsiValue(111)), // ice-blue highlight (#87afff)
        b'B' => Some(Color::AnsiValue(68)),  // refined cobalt blue (#5f87d7)
        b'I' => Some(Color::AnsiValue(62)),  // royal indigo (#5f5fd7)
        b'D' => Some(Color::AnsiValue(61)),  // deep slate blue (#5f5faf)
        _ => None,                           // '.' transparent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_well_formed() {
        assert!(!MASCOT_ROWS.is_empty());
        for (i, row) in MASCOT_ROWS.iter().enumerate() {
            assert_eq!(row.len(), 2 * MASCOT_WIDTH, "row {i} wrong width");
            assert!(
                row.bytes()
                    .all(|b| matches!(b, b'.' | b'H' | b'B' | b'I' | b'D')),
                "row {i} has an illegal legend char"
            );
            // Every cell is foreground-only: both subpixels either share one
            // colour or at least one is transparent (no fg+bg two-tone cells).
            for cell in row.as_bytes().chunks_exact(2) {
                assert!(
                    cell[0] == b'.' || cell[1] == b'.' || cell[0] == cell[1],
                    "row {i} cell {cell:?} mixes two subpixel colours"
                );
            }
        }
    }

    #[test]
    fn color_map_matches_legend() {
        assert_eq!(mascot_color(b'.'), None);
        assert_eq!(mascot_color(b'H'), Some(Color::AnsiValue(111)));
        assert_eq!(mascot_color(b'B'), Some(Color::AnsiValue(68)));
        assert_eq!(mascot_color(b'I'), Some(Color::AnsiValue(62)));
        assert_eq!(mascot_color(b'D'), Some(Color::AnsiValue(61)));
    }
}
