//! The braille step of the 3D view: packs the dots `Layers` drew into
//! cells, one color each.

use super::layers::Dots;
use crate::map::render::braille::BRAILLE_MAP;
use crate::map::render::frame::MapCell;
use crate::theme::Color;

/// Lines, and the faces' dither under them, as braille cells.
pub(super) fn cells(dots: &Dots, bg: Color) -> Vec<MapCell> {
    let (cols, rows) = (dots.w / 2, dots.h / 4);
    let mut out = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let (mut bits, mut fill) = (0u8, 0u8);
            let mut built = 0;
            let mut lines = [Color::NONE; 8];
            let mut faces = [Color::NONE; 8];
            let (mut marked, mut marks) = (0u8, [Color::NONE; 8]);
            for y in 0..4 {
                for x in 0..2 {
                    let i = (row * 4 + y) * dots.w + col * 2 + x;
                    built += usize::from(dots.id[i] != 0);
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
            out.push(MapCell {
                ch: char::from_u32(0x2800 + (bits | fill | marked) as u32).unwrap_or(' '),
                fg,
                bg,
            });
        }
    }
    out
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
