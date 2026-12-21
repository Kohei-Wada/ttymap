//! The painted screen for the control socket: as text, or as a PNG
//! drawn close to what a terminal shows.

use std::collections::HashMap;
use std::sync::LazyLock;

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Source, image::Image};
use swash::zeno::Format;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use ttymap_engine::theme::palette::xterm_rgb;

/// Pixels per cell: JetBrains Mono's advance is 16 at this size, and a
/// Braille cell's 2x4 dots get 8x8 pixels each.
pub(super) const CELL_W: usize = 16;
pub(super) const CELL_H: usize = 32;

const DEFAULT_FG: [u8; 3] = [229, 229, 229];
const DEFAULT_BG: [u8; 3] = [0, 0, 0];

/// Text in JetBrains Mono (OFL-1.1, `assets/fonts/OFL.txt`); what it
/// lacks, CJK among it, in unifont's bitmaps scaled to the cell.
static FONT: LazyLock<Text> = LazyLock::new(|| {
    let font = FontRef::from_index(
        include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf"),
        0,
    )
    .expect("the embedded font parses");
    let metrics = font.metrics(&[]);
    let advance = font
        .glyph_metrics(&[])
        .advance_width(font.charmap().map('0'));
    let px = CELL_W as f32 * f32::from(metrics.units_per_em) / advance;
    let line = metrics.scale(px);
    let overflow = line.ascent + line.descent - CELL_H as f32;
    Text {
        font,
        px,
        baseline: (line.ascent - overflow / 2.0).round() as i32,
    }
});

struct Text {
    font: FontRef<'static>,
    px: f32,
    baseline: i32,
}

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
pub(crate) fn png(buffer: &Buffer) -> Result<Vec<u8>, png::EncodingError> {
    let area = buffer.area;
    let (cols, rows) = (usize::from(area.width), usize::from(area.height));
    let (w, h) = (cols * CELL_W, rows * CELL_H);
    let mut pixels = vec![0u8; w * h * 3];
    // `rgb` over what is there at `alpha` of 255.
    let mut paint = |x0: usize, y0: usize, dx: usize, dy: usize, rgb: [u8; 3], alpha: u8| {
        let a = u16::from(alpha);
        for y in y0..(y0 + dy).min(h) {
            for x in x0..(x0 + dx).min(w) {
                for (c, f) in pixels[(y * w + x) * 3..][..3].iter_mut().zip(rgb) {
                    *c = ((u16::from(f) * a + u16::from(*c) * (255 - a) + 127) / 255) as u8;
                }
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
        paint(x, y, CELL_W, CELL_H, bg, 255);
    }
    let mut glyphs: HashMap<char, Option<Image>> = HashMap::new();
    let mut scale = ScaleContext::new();
    for (x, y, sym, fg, _) in cells() {
        let Some(ch) = sym.chars().next() else {
            continue;
        };
        if let Some(bits) = braille(ch) {
            let (step, dot) = (CELL_W / 2, CELL_W * 3 / 8);
            for (i, (dx, dy)) in BRAILLE_DOTS.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    paint(x + dx * step, y + dy * step, dot, dot, fg, 255);
                }
            }
        } else if let Some(rects) = block(ch) {
            // Drawn as shapes, as a terminal that draws block elements
            // itself does.
            for (x0, y0, x1, y1) in rects {
                paint(x + x0, y + y0, x1 - x0, y1 - y0, fg, 255);
            }
        } else if ch.is_whitespace() || ch.is_control() {
        } else if let Some(glyph) = glyphs
            .entry(ch)
            .or_insert_with(|| {
                let text = &*FONT;
                let id = text.font.charmap().map(ch);
                if ch.width() != Some(1) || id == 0 {
                    return None;
                }
                let mut scaler = scale.builder(text.font).size(text.px).build();
                Render::new(&[Source::Outline])
                    .format(Format::Alpha)
                    .render(&mut scaler, id)
            })
            .as_ref()
        {
            let p = glyph.placement;
            let x0 = x as i32 + p.left;
            let y0 = y as i32 + FONT.baseline - p.top;
            for (i, &a) in glyph.data.iter().enumerate() {
                let px = x0 + (i % p.width as usize) as i32;
                let py = y0 + (i / p.width as usize) as i32;
                let inside = (x as i32..(x + CELL_W) as i32).contains(&px)
                    && (y as i32..(y + CELL_H) as i32).contains(&py);
                if a > 0 && inside {
                    paint(px as usize, py as usize, 1, 1, fg, a);
                }
            }
        } else if let Some(glyph) = unifont::get_glyph(ch) {
            let k = CELL_H / 16;
            for gy in 0..16 {
                for gx in 0..glyph.get_width() {
                    if glyph.get_pixel(gx, gy) {
                        paint(x + gx * k, y + gy * k, k, k, fg, 255);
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
        let red = |x: usize, y: usize| pixels[(y * 2 * CELL_W + x) * 3..][..3] == [255, 0, 0];
        // Three eighths of the rows: the bottom 12 of 32.
        let top = CELL_H - CELL_H * 3 / 8;
        assert!(
            (0..CELL_W).all(|x| (top..CELL_H).all(|y| red(x, y)) && (0..top).all(|y| !red(x, y)))
        );
        // All but the top right quadrant.
        let (l, r, t, b) = (CELL_W + 2, 2 * CELL_W - 2, 2, CELL_H - 2);
        assert!(red(l, t) && !red(r, t) && red(r, b) && red(l, b));
    }

    #[test]
    fn sextants_fill_their_thirds_of_the_cell() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 1, 1));
        // Sextants 1 and 6: the top left and bottom right thirds.
        buffer[(0, 0)]
            .set_char('\u{1FB1F}')
            .set_fg(Color::Indexed(196));
        let (_, pixels) = decode(&png(&buffer).unwrap());
        let red = |x: usize, y: usize| pixels[(y * CELL_W + x) * 3..][..3] == [255, 0, 0];
        let (l, r, t, m, b) = (2, CELL_W - 2, 2, CELL_H / 2, CELL_H - 2);
        assert!(red(l, t) && red(r, b) && !red(r, t) && !red(l, b) && !red(l, m));
    }

    #[test]
    fn braille_dots_scale_with_the_cell() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 1, 1));
        // Dots 1 and 8: top left and bottom right.
        buffer[(0, 0)]
            .set_char('\u{2881}')
            .set_fg(Color::Indexed(196));
        let (_, pixels) = decode(&png(&buffer).unwrap());
        let red: Vec<_> = (0..CELL_W * CELL_H)
            .filter(|i| pixels[i * 3..][..3] == [255, 0, 0])
            .map(|i| (i % CELL_W, i / CELL_W))
            .collect();
        let dot = CELL_W * 3 / 8;
        assert_eq!(red.len(), 2 * dot * dot);
        assert_eq!(red.first(), Some(&(0, 0)));
        assert_eq!(
            red.last(),
            Some(&(CELL_W / 2 + dot - 1, CELL_H * 3 / 4 + dot - 1))
        );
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
        assert_eq!(
            (info.width as usize, info.height as usize),
            (3 * CELL_W, 2 * CELL_H)
        );
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let at = |x: usize, y: usize| -> [u8; 3] {
            pixels[(y * 3 * CELL_W + x) * 3..][..3].try_into().unwrap()
        };
        // Dot 1 is the top-left corner of the cell; dot 4 (top right) is off.
        assert_eq!(at(1, 1), [255, 0, 0]);
        assert_eq!(at(CELL_W / 2 + 1, 1), DEFAULT_BG);
        // 'A' is drawn in its color, antialiased, on the default background.
        let a: Vec<_> = (0..CELL_H)
            .flat_map(|y| (CELL_W..2 * CELL_W).map(move |x| (x, y)))
            .map(|(x, y)| at(x, y))
            .collect();
        assert!(a.contains(&[0, 255, 0]));
        assert!(a.contains(&DEFAULT_BG));
        assert!(a.iter().any(|p| p[1] > 0 && p[1] < 255));
        assert_eq!(at(2 * CELL_W + 4, CELL_H + 4), [0, 0, 255]);
    }

    #[test]
    fn glyphs_the_font_lacks_fall_back_to_unifont() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer.set_string(0, 0, "駅☾", ratatui::style::Style::default());
        let (_, pixels) = decode(&png(&buffer).unwrap());
        let lit = |c: std::ops::Range<usize>| {
            (0..CELL_H).any(|y| {
                c.clone()
                    .any(|x| pixels[(y * 4 * CELL_W + x) * 3..][..3] != DEFAULT_BG)
            })
        };
        assert!(lit(0..CELL_W) && lit(CELL_W..2 * CELL_W));
        assert!(lit(2 * CELL_W..3 * CELL_W));
    }

    #[test]
    fn the_text_skips_the_cell_a_wide_char_covers() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer.set_string(0, 0, "駅a", ratatui::style::Style::default());
        assert_eq!(text(&buffer), "駅a\n");
    }
}
