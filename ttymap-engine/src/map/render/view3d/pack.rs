//! The braille step of the 3D view: packs the dots `Layers` drew into
//! cells, one color each.

use super::layers::Dots;
use super::sky::Paint;
use crate::map::render::braille::BRAILLE_MAP;
use crate::map::render::frame::MapCell;
use crate::theme::Color;

/// Lines, and the faces' dither under them, as braille cells, on `face`
/// where buildings fill half the cell; with a `sky`, on its colors where
/// nothing stands in front of it.
pub(super) fn cells(dots: &Dots, ground: Color, face: Color, sky: Option<&Paint>) -> Vec<MapCell> {
    let (cols, rows) = (dots.w / 2, dots.h / 4);
    let mut out = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let (mut bits, mut fill) = (0u8, 0u8);
            let mut built = 0;
            let mut lines = [Color::NONE; 8];
            let mut faces = [Color::NONE; 8];
            let (mut marked, mut marks) = (0u8, [Color::NONE; 8]);
            let (mut open, mut hard) = (0, false);
            for y in 0..4 {
                for x in 0..2 {
                    let i = (row * 4 + y) * dots.w + col * 2 + x;
                    built += usize::from(dots.id[i] != 0);
                    if sky.is_some() {
                        open += u32::from(dots.sky(i, row * 4 + y));
                        hard |= dots.hard[i];
                    }
                    if dots.over[i] != Color::NONE {
                        marked |= BRAILLE_MAP[y][x];
                        marks[y * 2 + x] = dots.over[i];
                    }
                    if dots.line[i] != Color::NONE {
                        bits |= BRAILLE_MAP[y][x];
                        lines[y * 2 + x] = dots.line[i];
                    } else if let Some(face) = dots.face(i, y, x) {
                        fill |= BRAILLE_MAP[y][x];
                        faces[y * 2 + x] = face;
                    }
                }
            }
            // Edges too close to tell apart would fill the cell.
            if built >= 4 && bits.count_ones() >= 6 {
                bits &= 0x47;
            }
            let fg = match common(&marks).or_else(|| common(&lines)) {
                Some(c) => c,
                None => common(&faces).unwrap_or(Color::NONE),
            };
            let bg = if built >= 4 { face } else { ground };
            let mut cell = MapCell {
                ch: char::from_u32(0x2800 + (bits | fill | marked) as u32).unwrap_or(' '),
                fg,
                bg,
            };
            if let Some(sky) = sky {
                let r = (dots.row0 + row * 4) / 4;
                cell.bg = sky.bg(r, open, bg);
                if open == 8
                    && bits | fill | marked == 0
                    && let Some([up, down]) = sky.halves(r)
                {
                    cell = MapCell {
                        ch: '▀',
                        fg: up,
                        bg: down,
                    };
                }
                // Roads, shores, buildings' edges, models and plugin lines keep
                // their dots.
                if sky.blocks() && (1..8).contains(&open) && marked == 0 && !hard {
                    cell.ch = skyline(dots, row, col);
                    cell.fg = bg;
                }
            }
            out.push(cell);
        }
    }
    out
}

/// Sky at the top of dot column `x` in cell row `row`, in dots from 0
/// to 4, and whether everything below it is ground. Where the terrain's
/// top edge lies in the cell the dots agree with, its height to a
/// fraction of a dot, so that a turning view moves the skyline smoothly.
fn top(dots: &Dots, row: usize, x: usize) -> (f32, bool) {
    let x = x.min(dots.w - 1);
    let sky = |y: usize| dots.sky((row * 4 + y) * dots.w + x, row * 4 + y);
    let n = (0..4).take_while(|&y| sky(y)).count();
    let simple = (n..4).all(|y| !sky(y));
    let ridge = dots.ridge[x] - (dots.row0 + row * 4) as f32;
    let n = n as f32;
    if simple && (ridge - n).abs() <= 1.0 {
        (ridge.clamp(0.0, 4.0), true)
    } else {
        (n, simple)
    }
}

/// The block element closest to the cell's skyline, to draw in the
/// ground's color on the sky: on a slope a lower eighth block, so that
/// the skyline moves by eighths of a cell; else the quadrants the ground
/// fills.
fn skyline(dots: &Dots, row: usize, col: usize) -> char {
    let x = col * 2;
    let (l, l_simple) = top(dots, row, x);
    let (r, r_simple) = top(dots, row, x + 1);
    if l_simple && r_simple && (l - r).abs() <= 1.5 {
        // Sky in eighths of the cell: each dot row is two. Without the
        // terrain's edge, read between the dots from the columns beside.
        let sky = if l.fract() == 0.0 && r.fract() == 0.0 {
            let (ll, _) = top(dots, row, x.saturating_sub(1));
            let (rr, _) = top(dots, row, x + 2);
            (ll + 3.0 * l + 3.0 * r + rr) / 4.0
        } else {
            l + r
        };
        return match 8 - (sky.round() as u32).min(8) {
            0 => ' ',
            8 => '█',
            g => char::from_u32(0x2580 + g).unwrap_or(' '),
        };
    }
    // Ground in a quadrant where either of its dots is.
    let q = |x: usize, ys: [usize; 2]| {
        ys.iter()
            .any(|&y| !dots.sky((row * 4 + y) * dots.w + x, row * 4 + y))
    };
    let mask = usize::from(q(x, [0, 1]))
        | usize::from(q(x + 1, [0, 1])) << 1
        | usize::from(q(x, [2, 3])) << 2
        | usize::from(q(x + 1, [2, 3])) << 3;
    const QUADRANTS: [char; 16] = [
        ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
    ];
    QUADRANTS[mask]
}

/// The most common color other than 0.
fn common(colors: &[Color; 8]) -> Option<Color> {
    let mut best = None;
    let mut most = 0;
    for &c in colors {
        if c == Color::NONE {
            continue;
        }
        let n = colors.iter().filter(|&&o| o == c).count();
        if n > most {
            most = n;
            best = Some(c);
        }
    }
    best
}
