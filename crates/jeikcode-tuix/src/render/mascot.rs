//! Baked pixel-art JeikCode blue "J" emblem for the welcome banner.
//!
//! 9 cells wide × 4 rows. Mirrors the blue "J" logo from `assets/jeikcode-logo.svg`
//! with a cyan top-bar highlight, brand-blue body, indigo curve and purple hook.
//! Each row is `2 * MASCOT_WIDTH` chars: two chars per cell `(top, bottom)`,
//! rendered as the upper-half-block `▀` with fg=top / bg=bottom.
//! Legend: '.' transparent, 'C' cyan, 'B' brand blue, 'I' indigo, 'P' purple.

use crossterm::style::Color;

pub const MASCOT_WIDTH: usize = 9;

pub const MASCOT_ROWS: [&str; 4] = [
    "CBCBCBCBCBCBCB..C.",
    "........BBBBBI....",
    "...B.B.BBBBBII....",
    "BPBPBPBII.I.......",
];

/// Map a legend byte to its 256-color value; `.` (transparent) → None.
pub fn mascot_color(subpixel: u8) -> Option<Color> {
    match subpixel {
        b'C' => Some(Color::AnsiValue(51)),  // cyan highlight (#00f2fe)
        b'B' => Some(Color::AnsiValue(75)),  // brand sky blue (#38bdf8)
        b'I' => Some(Color::AnsiValue(105)), // indigo (#818cf8)
        b'P' => Some(Color::AnsiValue(141)), // purple hook (#c084fc)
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
                    .all(|b| matches!(b, b'.' | b'C' | b'B' | b'I' | b'P')),
                "row {i} has an illegal legend char"
            );
        }
    }

    #[test]
    fn color_map_matches_legend() {
        assert_eq!(mascot_color(b'.'), None);
        assert_eq!(mascot_color(b'C'), Some(Color::AnsiValue(51)));
        assert_eq!(mascot_color(b'B'), Some(Color::AnsiValue(75)));
        assert_eq!(mascot_color(b'I'), Some(Color::AnsiValue(105)));
        assert_eq!(mascot_color(b'P'), Some(Color::AnsiValue(141)));
    }
}
