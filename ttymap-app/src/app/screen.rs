//! The painted screen for the control socket: as text, or as a PNG
//! drawn close to what a terminal shows.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use ttymap_engine::theme::palette::xterm_rgb;

/// Pixels per cell: unifont's half-width glyphs are 8x16, and a
/// Braille cell's 2x4 dots get 4x4 pixels each.
pub(super) const CELL_W: usize = 8;
pub(super) const CELL_H: usize = 16;

const DEFAULT_FG: [u8; 3] = [229, 229, 229];
const DEFAULT_BG: [u8; 3] = [0, 0, 0];

/// The screen's text, one line per row, trailing blanks trimmed.
pub(super) fn text(buffer: &Buffer) -> String {
    let area = buffer.area;
    let mut text = String::new();
    for y in area.top()..area.bottom() {
        let mut line = String::new();
        let mut skip = 0;
        for x in area.left()..area.right() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buffer[(x, y)].symbol();
            skip = sym.width().saturating_sub(1);
            line.push_str(sym);
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

/// The screen as an RGB PNG of `CELL_W` x `CELL_H` pixels a cell.
pub(super) fn png(buffer: &Buffer) -> Result<Vec<u8>, png::EncodingError> {
    let area = buffer.area;
    let (cols, rows) = (usize::from(area.width), usize::from(area.height));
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
            .map(|(c, r)| {
                let cell = &buffer[(area.x + c as u16, area.y + r as u16)];
                let (mut fg, mut bg) = (rgb(cell.fg, DEFAULT_FG), rgb(cell.bg, DEFAULT_BG));
                if cell.modifier.contains(Modifier::REVERSED) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                (c * CELL_W, r * CELL_H, cell.symbol(), fg, bg)
            })
    };
    // Backgrounds first: a wide glyph covers the next cell too.
    for (x, y, _, _, bg) in cells() {
        fill(x, y, CELL_W, CELL_H, bg);
    }
    for (x, y, sym, fg, _) in cells() {
        let Some(ch) = sym.chars().next() else {
            continue;
        };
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
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(out)
}

/// The rectangles, in pixels of the cell, of the block elements the 3D
/// view uses: lower eighths, halves, quadrants and sextants.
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
        '\u{1FB00}'..='\u{1FB3B}' => {
            let n = u32::from(ch) - 0x1FB00 + 1;
            let n = n + u32::from(n >= 21) + u32::from(n >= 41);
            let rows = [0, h * 5 / 16, h * 11 / 16, h];
            (0..6)
                .filter(|k| n & (1 << k) != 0)
                .map(|k| {
                    let (x, r) = (k % 2, k / 2);
                    (x * w / 2, rows[r], (x + 1) * w / 2, rows[r + 1])
                })
                .collect()
        }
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

fn rgb(color: Color, default: [u8; 3]) -> [u8; 3] {
    let index = match color {
        Color::Reset => return default,
        Color::Rgb(r, g, b) => return [r, g, b],
        Color::Indexed(i) => i,
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
    };
    xterm_rgb(index).map(|c| c as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    fn decode(bytes: &[u8]) -> (png::OutputInfo, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        (info, pixels)
    }

    #[test]
    fn block_elements_fill_their_part_of_the_cell() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer[(0, 0)].set_char('▃').set_fg(Color::Indexed(196));
        buffer[(1, 0)].set_char('▙').set_fg(Color::Indexed(196));
        let (_, pixels) = decode(&png(&buffer).unwrap());
        let red = |x: usize, y: usize| pixels[(y * 16 + x) * 3..][..3] == [255, 0, 0];
        // Three eighths of 16 rows: the bottom 6.
        assert!((0..8).all(|x| (10..16).all(|y| red(x, y)) && (0..10).all(|y| !red(x, y))));
        // All but the top right quadrant.
        assert!(red(9, 2) && !red(13, 2) && red(13, 12) && red(9, 12));
    }

    #[test]
    fn sextants_fill_their_thirds_of_the_cell() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 1, 1));
        // Sextants 1 and 6: the top left and bottom right thirds.
        buffer[(0, 0)]
            .set_char('\u{1FB1F}')
            .set_fg(Color::Indexed(196));
        let (_, pixels) = decode(&png(&buffer).unwrap());
        let red = |x: usize, y: usize| pixels[(y * 8 + x) * 3..][..3] == [255, 0, 0];
        assert!(red(1, 1) && red(6, 14) && !red(6, 1) && !red(1, 14) && !red(1, 7));
    }

    #[test]
    fn the_png_has_a_cell_box_per_cell_with_dots_and_glyphs_in_their_colors() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, 2));
        buffer[(0, 0)]
            .set_char('\u{2801}')
            .set_fg(Color::Indexed(196));
        buffer[(1, 0)].set_char('A').set_fg(Color::Indexed(46));
        buffer[(2, 1)].set_char(' ').set_bg(Color::Indexed(21));
        let (info, pixels) = decode(&png(&buffer).unwrap());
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
    fn the_text_skips_the_cell_a_wide_char_covers() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer.set_string(0, 0, "駅a", ratatui::style::Style::default());
        assert_eq!(text(&buffer), "駅a\n");
    }
}
