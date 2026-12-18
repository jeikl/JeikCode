#!/usr/bin/env python3
"""Offline helper for the welcome-screen JeikCode "J" emblem.

Renders the bracket-free blue "J" mark (derived from `assets/jeikcode-logo.svg`
and `assets/jeikcode-avatar-github.png`) into the foreground-only half-block
const consumed by `crates/jeikcode-tuix/src/render/mascot.rs`.

The art is 12 cells wide × 6 rows (12 × 12 subpixels). Each cell uses a single
palette colour, so the renderer draws it with foreground-only `█`/`▀`/`▄`
blocks and never depends on per-cell background support.

Legend: '.' transparent, 'H' ice highlight, 'B' cobalt, 'I' indigo,
'D' deep slate. Palette (xterm-256): H=111, B=68, I=62, D=61.

Usage:
    python3 scripts/gen_mascot.py
"""

WIDTH = 12
SUBPIXEL_ROWS = 12


def filled(x: int, y: int) -> bool:
    """Subpixel mask: rounded top bar, 3-cell stem, and a left-curling hook."""
    if y == 0:
        return 3 <= x <= 10
    if y in (1, 2):
        return 2 <= x <= 11
    if y <= 8 and 6 <= x <= 8:
        return True
    if y == 7 and 0 <= x <= 1:
        return True
    if y == 8 and 0 <= x <= 2:
        return True
    if y == 9 and 0 <= x <= 8:
        return True
    if y == 10 and 1 <= x <= 8:
        return True
    if y == 11 and 2 <= x <= 7:
        return True
    return False


def cell_color(x: int, cell_row: int) -> str:
    """Refined blue gradient: ice sheen → cobalt → indigo → deep slate."""
    if cell_row == 0 and x <= 6:
        return "H"
    if cell_row <= 2:
        return "B"
    if cell_row <= 3:
        return "D" if x <= 1 else "I"
    if cell_row == 4:
        return "D" if x <= 2 else "I"
    return "I"


def main() -> None:
    rows = []
    for cy in range(SUBPIXEL_ROWS // 2):
        out = []
        for x in range(WIDTH):
            top = filled(x, cy * 2)
            bottom = filled(x, cy * 2 + 1)
            color = cell_color(x, cy)
            if top and bottom:
                out.append(color + color)
            elif top:
                out.append(color + ".")
            elif bottom:
                out.append("." + color)
            else:
                out.append("..")
        rows.append("".join(out))

    print(f"pub const MASCOT_WIDTH: usize = {WIDTH};")
    print(f"pub const MASCOT_ROWS: [&str; {SUBPIXEL_ROWS // 2}] = [")
    for row in rows:
        assert len(row) == 2 * WIDTH
        print(f'    "{row}",')
    print("];")


if __name__ == "__main__":
    main()
