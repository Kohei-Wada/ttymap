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
            let (mut solid, mut solids) = (0u8, [Color::NONE; 8]);
            for y in 0..4 {
                for x in 0..2 {
                    let i = (row * 4 + y) * dots.w + col * 2 + x;
                    built += usize::from(dots.id[i] != 0);
                    if sky.is_some() {
                        open += u32::from(dots.sky(i, row * 4 + y));
                        hard |= dots.hard[i];
                    }
                    if dots.mnear[i] > 0.0 {
                        solid |= BRAILLE_MAP[y][x];
                        solids[y * 2 + x] = dots.mface[i];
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
                let r = sky.row(col, (dots.row0 + row * 4) / 4);
                cell.bg = sky.bg(r, open, bg);
                if open == 8
                    && bits | fill | marked | solid == 0
                    && let Some([up, down]) = sky.halves(r)
                {
                    cell = MapCell {
                        ch: '▀',
                        fg: up,
                        bg: down,
                    };
                }
                if open == 8
                    && bits | fill | marked | solid == 0
                    && let Some(star) = sky.star(dots.row0 / 4 + row, col)
                {
                    cell = MapCell {
                        ch: star.ch(),
                        fg: star.fg,
                        bg: sky.bg(r, open, bg),
                    };
                }
                // Roads, shores, buildings' edges, models and plugin lines keep
                // their dots.
                if sky.blocks() && (1..8).contains(&open) && marked | solid == 0 && !hard {
                    cell.ch = skyline(dots, row, col);
                    cell.fg = bg;
                }
            }
            if solid != 0 {
                model_cell(&mut cell, solid, &solids, marked, dots.sextants);
            }
            out.push(cell);
        }
    }
    out
}

/// How far from a model's dots the map's dots are cleared, in dots: at
/// most 2, which reaches no farther than the cells beside the model's.
const GAP: usize = 2;

/// Clear the map's braille dots within `GAP` of a model's `dots`
/// (canvas dots, `w` a row), so the model stands apart; the `sea`'s own
/// dots stay, or the gap would read as a shadow. The cells the model is
/// in are `model_cell`'s.
pub(super) fn halo(
    cells: &mut [MapCell],
    cols: usize,
    w: usize,
    dots: impl Iterator<Item = usize>,
    sea: Color,
) {
    let sea = sea.rgb();
    let like_sea = |c: Color| {
        let [r, g, b] = c.rgb();
        (r - sea[0]).abs() + (g - sea[1]).abs() + (b - sea[2]).abs() < 60
    };
    let rows = cells.len() / cols.max(1);
    // The model's dots, the cells they are in, and the cells that hold
    // them all.
    let mut dotted = vec![false; rows * 4 * w];
    let mut model = vec![false; cells.len()];
    let (mut r0, mut r1, mut c0, mut c1) = (rows, 0, cols, 0);
    for i in dots {
        let (r, c) = (i / w / 4, i % w / 2);
        if r < rows && c < cols {
            dotted[i] = true;
            model[r * cols + c] = true;
            (r0, r1, c0, c1) = (r0.min(r), r1.max(r + 1), c0.min(c), c1.max(c + 1));
        }
    }
    for r in r0..r1 {
        for c in c0..c1 {
            // Only a cell at the model's edge has map dots that near.
            let edge = (r.saturating_sub(1)..(r + 2).min(rows)).any(|rr| {
                (c.saturating_sub(1)..(c + 2).min(cols)).any(|cc| !model[rr * cols + cc])
            });
            if !model[r * cols + c] || !edge {
                continue;
            }
            for (y, x) in (r * 4..r * 4 + 4).flat_map(|y| [(y, c * 2), (y, c * 2 + 1)]) {
                if !dotted[y * w + x] {
                    continue;
                }
                for yy in y.saturating_sub(GAP)..(y + GAP + 1).min(rows * 4) {
                    for xx in x.saturating_sub(GAP)..(x + GAP + 1).min(cols * 2) {
                        let k = yy / 4 * cols + xx / 2;
                        let cell = &mut cells[k];
                        let (ch, dot) = (cell.ch as u32, u32::from(BRAILLE_MAP[yy % 4][xx % 2]));
                        if !model[k]
                            && (0x2800..=0x28ff).contains(&ch)
                            && ch & dot != 0
                            && !like_sea(cell.fg)
                        {
                            cell.ch = char::from_u32(ch & !dot).unwrap_or(' ');
                        }
                    }
                }
            }
        }
    }
}

/// Darken the cells models' shadows fall on, `dots` (canvas dots, `w` a
/// row, and their darkness), with `dark`: in full where they cover half
/// the cell. Cells a model shows on, its `models` dots, keep their colors.
pub(super) fn shadow(
    cells: &mut [MapCell],
    cols: usize,
    w: usize,
    dots: impl Iterator<Item = (usize, u8)>,
    models: impl Iterator<Item = usize>,
    mut dark: impl FnMut(Color, f32) -> Color,
) {
    let cell = |i: usize| i / w / 4 * cols + i % w / 2;
    let mut sums: std::collections::HashMap<usize, (u32, u8)> = std::collections::HashMap::new();
    for (i, d) in dots {
        let s = sums.entry(cell(i)).or_default();
        *s = (s.0 + u32::from(d), s.1.max(d));
    }
    for i in models {
        sums.remove(&cell(i));
    }
    for (k, (sum, most)) in sums {
        let Some(c) = cells.get_mut(k) else {
            continue;
        };
        let t = (sum as f32 / 4.0).min(f32::from(most)) / 255.0;
        for c in [&mut c.fg, &mut c.bg] {
            if *c != Color::NONE {
                *c = dark(*c, t);
            }
        }
    }
}

/// A cell a model's faces touch: they hide the map in all of it. With
/// `sextants`, a cell on the outline shows what the model covers in
/// sextants of the fill on what is behind. Otherwise, and inside, the
/// fill shows behind the model's edges where it covers half the cell or
/// more, else as dots of its own.
fn model_cell(cell: &mut MapCell, solid: u8, solids: &[Color; 8], marked: u8, sextants: bool) {
    let fill = common(solids);
    cell.ch = char::from_u32(0x2800 + u32::from(marked)).unwrap_or(' ');
    let Some(fill) = fill else {
        return;
    };
    if sextants && solid | marked != 0xff {
        cell.ch = sextant(solid | marked);
        cell.fg = fill;
    } else if marked != 0 {
        if solid.count_ones() >= 6 {
            cell.bg = fill;
        }
    } else if solid == 0xff {
        cell.bg = fill;
    } else {
        cell.ch = char::from_u32(0x2800 + u32::from(solid)).unwrap_or(' ');
        cell.fg = fill;
    }
}

/// The sextant closest to braille `dots`: each third of the cell is 4/3
/// dot rows, on where the dots under it cover half of it, so that every
/// dot row shows in some third.
fn sextant(dots: u8) -> char {
    const WEIGHT: [[f32; 4]; 3] = [
        [1.0, 1.0 / 3.0, 0.0, 0.0],
        [0.0, 2.0 / 3.0, 2.0 / 3.0, 0.0],
        [0.0, 0.0, 1.0 / 3.0, 1.0],
    ];
    let mut m = 0u32;
    for (r, w) in WEIGHT.iter().enumerate() {
        for x in [0, 1] {
            let c: f32 = (0..4)
                .filter(|&y| dots & BRAILLE_MAP[y][x] != 0)
                .map(|y| w[y])
                .sum();
            if c >= 2.0 / 3.0 {
                m |= 1 << (r * 2 + x);
            }
        }
    }
    match m {
        0 => ' ',
        21 => '▌',
        42 => '▐',
        63 => '█',
        m => char::from_u32(0x1FB00 + m - 1 - u32::from(m > 21) - u32::from(m > 42)).unwrap_or(' '),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_clears_the_maps_dots_within_two_dots_of_its_own() {
        use Color::Indexed;
        let (land, sea) = (Indexed(250), Indexed(24));
        // Three cells in a row, six dots across; the model on the dots
        // of column 3, in the middle cell.
        let row = |fg: [Color; 3], right: char| {
            let mut cells = [('⣿', fg[0]), ('⣿', fg[1]), (right, fg[2])]
                .map(|(ch, fg)| MapCell {
                    ch,
                    fg,
                    bg: Color::NONE,
                })
                .to_vec();
            halo(&mut cells, 3, 6, (0..4).map(|y| y * 6 + 3), sea);
            cells.iter().map(|c| c.ch).collect::<String>()
        };
        assert_eq!(
            row([land; 3], '⣿'),
            "⡇⣿⠀",
            "column 0, three dots away, keeps its dots; the model's cell is not the halo's"
        );
        assert_eq!(row([sea, land, sea], '⣿'), "⣿⣿⣿", "the sea keeps its dots");
        assert_eq!(row([land; 3], '▄'), "⡇⣿▄", "only braille is cleared");
    }

    #[test]
    fn every_dot_row_shows_in_a_sextant() {
        assert!((1..=255u8).all(|d| sextant(d) != ' '));
        assert_eq!(sextant(0xff), '█');
        assert_eq!(sextant(0x47), '▌');
        assert_eq!(sextant(0x09), '\u{1FB02}', "the top row: sextants 1 and 2");
    }
}
