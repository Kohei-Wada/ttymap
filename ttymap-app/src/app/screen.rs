//! The painted screen for the control socket: as text, or as a PNG
//! drawn close to what a terminal shows.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use ttymap_engine::map::render::pixels::{self, DEFAULT_BG, DEFAULT_FG};
pub(super) use ttymap_engine::map::render::pixels::{CELL_H, CELL_W};
use ttymap_engine::theme::palette::xterm_rgb;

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
    pixels::png(
        usize::from(area.width),
        usize::from(area.height),
        1,
        |c, r| {
            let cell = &buffer[(area.x + c as u16, area.y + r as u16)];
            let (mut fg, mut bg) = (rgb(cell.fg, DEFAULT_FG), rgb(cell.bg, DEFAULT_BG));
            if cell.modifier.contains(Modifier::REVERSED) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let ch = cell.symbol().chars().next().unwrap_or(' ');
            pixels::Cell { ch, fg, bg }
        },
    )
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

    #[test]
    fn the_text_skips_the_cell_a_wide_char_covers() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        buffer.set_string(0, 0, "駅a", ratatui::style::Style::default());
        assert_eq!(text(&buffer), "駅a\n");
    }
}
