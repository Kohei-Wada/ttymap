//! Cells as a PNG drawn close to what a terminal shows, for `snap --png`
//! and the control socket's `screen`.

use crate::map::render::frame::MapFrame;
use crate::theme::Color;
use crate::theme::palette::xterm_rgb;

/// Pixels per cell: unifont's half-width glyphs are 8x16, and a
/// Braille cell's 2x4 dots get 4x4 pixels each.
pub const CELL_W: usize = 8;
pub const CELL_H: usize = 16;

/// The terminal's own colors where a cell has none.
pub const DEFAULT_FG: [u8; 3] = [229, 229, 229];
pub const DEFAULT_BG: [u8; 3] = [0, 0, 0];

/// One cell as it is drawn.
pub struct Cell {
    pub ch: char,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
}

impl MapFrame {
    /// The frame as an RGB PNG of `CELL_W` x `CELL_H` pixels a cell,
    /// each pixel drawn `scale` x `scale`.
    pub fn to_png(&self, scale: usize) -> Result<Vec<u8>, png::EncodingError> {
        let cols = usize::from(self.cols);
        png(cols, usize::from(self.rows), scale, |c, r| {
            let cell = &self.cells[r * cols + c];
            Cell {
                ch: cell.ch,
                fg: rgb(cell.fg, DEFAULT_FG),
                bg: rgb(cell.bg, DEFAULT_BG),
            }
        })
    }
}

/// `color` in RGB, `default` for [`Color::NONE`].
pub fn rgb(color: Color, default: [u8; 3]) -> [u8; 3] {
    match color {
        Color::NONE => default,
        Color::Indexed(i) => xterm_rgb(i).map(|c| c as u8),
        Color::Rgb(rgb) => rgb,
    }
}

/// `cols` x `rows` cells, `cell(col, row)` each, as an RGB PNG of
/// `CELL_W` x `CELL_H` pixels a cell, each pixel drawn `scale` x
/// `scale`.
pub fn png(
    cols: usize,
    rows: usize,
    scale: usize,
    cell: impl Fn(usize, usize) -> Cell,
) -> Result<Vec<u8>, png::EncodingError> {
    let (w, h) = (cols * CELL_W, rows * CELL_H);
    let mut pixels = vec![0u8; w * h * 3];
    let mut fill = |x0: usize, y0: usize, dx: usize, dy: usize, rgb: [u8; 3]| {
        for y in y0..(y0 + dy).min(h) {
            for x in x0..(x0 + dx).min(w) {
                pixels[(y * w + x) * 3..][..3].copy_from_slice(&rgb);
            }
        }
    };
    let cells = || {
        (0..rows)
            .flat_map(move |r| (0..cols).map(move |c| (c, r)))
            .map(|(c, r)| (c * CELL_W, r * CELL_H, cell(c, r)))
    };
    // Backgrounds first: a wide glyph covers the next cell too.
    for (x, y, cell) in cells() {
        fill(x, y, CELL_W, CELL_H, cell.bg);
    }
    for (x, y, Cell { ch, fg, .. }) in cells() {
        if let Some(bits) = braille(ch) {
            for (i, (dx, dy)) in BRAILLE_DOTS.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    fill(x + dx * 4, y + dy * 4, 3, 3, fg);
                }
            }
        } else if let Some(rects) = block(ch) {
            // Drawn as shapes, as a terminal that draws block elements
            // itself does.
            for (x0, y0, x1, y1) in rects {
                fill(x + x0, y + y0, x1 - x0, y1 - y0, fg);
            }
        } else if let Some(glyph) = unifont::get_glyph(ch).filter(|_| !ch.is_whitespace()) {
            for gy in 0..CELL_H {
                for gx in 0..glyph.get_width() {
                    if glyph.get_pixel(gx, gy) {
                        fill(x + gx, y + gy, 1, 1, fg);
                    }
                }
            }
        }
    }
    let scale = scale.max(1);
    if scale > 1 {
        pixels = pixels
            .chunks_exact(w * 3)
            .flat_map(|row| {
                let wide: Vec<u8> = row
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|px| px.repeat(scale))
                    .collect();
                std::iter::repeat_n(wide, scale).flatten()
            })
            .collect();
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, (w * scale) as u32, (h * scale) as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(out)
}

/// The rectangles, in pixels of the cell, of the block elements the 3D
/// sky's skyline uses: lower eighths, halves and quadrants.
fn block(ch: char) -> Option<Vec<(usize, usize, usize, usize)>> {
    let (w, h) = (CELL_W, CELL_H);
    let q = |bits: u8| {
        let mut v = Vec::new();
        for (bit, r) in [
            (1, (0, 0, w / 2, h / 2)),
            (2, (w / 2, 0, w, h / 2)),
            (4, (0, h / 2, w / 2, h)),
            (8, (w / 2, h / 2, w, h)),
        ] {
            if bits & bit != 0 {
                v.push(r);
            }
        }
        v
    };
    Some(match ch {
        '\u{2581}'..='\u{2588}' => {
            let n = (u32::from(ch) - 0x2580) as usize;
            vec![(0, h - h * n / 8, w, h)]
        }
        '▀' => q(3),
        '▌' => q(5),
        '▐' => q(10),
        '▘' => q(1),
        '▝' => q(2),
        '▖' => q(4),
        '▗' => q(8),
        '▚' => q(9),
        '▞' => q(6),
        '▛' => q(7),
        '▜' => q(11),
        '▙' => q(13),
        '▟' => q(14),
        _ => return None,
    })
}

/// Where each of a Braille cell's eight dots sits, by bit.
const BRAILLE_DOTS: [(usize, usize); 8] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (0, 3),
    (1, 3),
];

fn braille(ch: char) -> Option<u8> {
    let offset = u32::from(ch).checked_sub(0x2800)?;
    u8::try_from(offset).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::render::frame::MapCell;
    use crate::theme::Indexed;

    fn decode(bytes: &[u8]) -> (png::OutputInfo, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        (info, pixels)
    }

    fn frame(cells: &[(char, Color, Color)], cols: u16, rows: u16) -> MapFrame {
        let cells = cells
            .iter()
            .map(|&(ch, fg, bg)| MapCell { ch, fg, bg })
            .collect();
        MapFrame::new(cells, cols, rows)
    }

    #[test]
    fn block_elements_fill_their_part_of_the_cell() {
        let red = Indexed(196);
        let f = frame(&[('▃', red, Color::NONE), ('▙', red, Color::NONE)], 2, 1);
        let (_, pixels) = decode(&f.to_png(1).unwrap());
        let red = |x: usize, y: usize| pixels[(y * 16 + x) * 3..][..3] == [255, 0, 0];
        // Three eighths of 16 rows: the bottom 6.
        assert!((0..8).all(|x| (10..16).all(|y| red(x, y)) && (0..10).all(|y| !red(x, y))));
        // All but the top right quadrant.
        assert!(red(9, 2) && !red(13, 2) && red(13, 12) && red(9, 12));
    }

    #[test]
    fn the_png_has_a_cell_box_per_cell_with_dots_and_glyphs_in_their_colors() {
        let none = Color::NONE;
        let f = frame(
            &[
                ('\u{2801}', Indexed(196), none),
                ('A', Indexed(46), none),
                (' ', none, none),
                (' ', none, none),
                (' ', none, none),
                (' ', none, Color::Rgb([0, 0, 255])),
            ],
            3,
            2,
        );
        let (info, pixels) = decode(&f.to_png(1).unwrap());
        assert_eq!((info.width, info.height), (3 * 8, 2 * 16));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let at =
            |x: usize, y: usize| -> [u8; 3] { pixels[(y * 24 + x) * 3..][..3].try_into().unwrap() };
        // Dot 1 is the top-left 3x3 of the cell; dot 4 (top right) is off.
        assert_eq!(at(1, 1), [255, 0, 0]);
        assert_eq!(at(5, 1), DEFAULT_BG);
        // Some of 'A' is drawn in its color, on the default background.
        let a: Vec<_> = (0..16)
            .flat_map(|y| (8..16).map(move |x| (x, y)))
            .map(|(x, y)| at(x, y))
            .collect();
        assert!(a.contains(&[0, 255, 0]));
        assert!(a.contains(&DEFAULT_BG));
        assert_eq!(at(20, 20), [0, 0, 255]);
    }

    #[test]
    fn a_scale_draws_each_pixel_as_a_square() {
        let f = frame(&[('\u{2801}', Indexed(196), Color::NONE)], 1, 1);
        let (_, one) = decode(&f.to_png(1).unwrap());
        let (info, three) = decode(&f.to_png(3).unwrap());
        assert_eq!((info.width, info.height), (3 * 8, 3 * 16));
        for y in 0..48 {
            for x in 0..24 {
                assert_eq!(
                    three[(y * 24 + x) * 3..][..3],
                    one[(y / 3 * 8 + x / 3) * 3..][..3]
                );
            }
        }
    }
}
