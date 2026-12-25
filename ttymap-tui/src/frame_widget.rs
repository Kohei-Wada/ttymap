//! ratatui `Widget` adapter for [`MapFrame`].
//!
//! `MapFrame` is defined in `ttymap-engine` (which has no ratatui
//! dependency), so we can't `impl Widget for &MapFrame` directly —
//! that violates the orphan rule. The wrapper [`MapFrameWidget`]
//! is a tui-side newtype that satisfies coherence: callers use it
//! as `f.render_widget(MapFrameWidget(&frame), area)`.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::Widget;
use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::theme::Color as PaletteColor;

pub struct MapFrameWidget<'a>(pub &'a MapFrame);

impl<'a> Widget for MapFrameWidget<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let frame = self.0;
        let area = area.intersection(buf.area);
        let draw_cols = frame.cols.min(area.width);
        let draw_rows = frame.rows.min(area.height);

        for row in 0..draw_rows {
            for col in 0..draw_cols {
                let cell =
                    &frame.cells[usize::from(row) * usize::from(frame.cols) + usize::from(col)];
                let x = area.x + col;
                let y = area.y + row;
                if x < area.x + area.width && y < area.y + area.height {
                    let target = &mut buf[(x, y)];
                    target
                        .set_char(cell.ch)
                        .set_fg(xterm_to_color(cell.fg))
                        .set_bg(xterm_to_color(cell.bg));
                }
            }
        }
    }
}

fn xterm_to_color(color: PaletteColor) -> Color {
    if color == PaletteColor::NONE {
        Color::Reset
    } else {
        crate::theme::ui::color(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttymap_engine::map::render::frame::MapCell;
    use ttymap_engine::theme::Indexed;

    #[test]
    fn test_xterm_to_color() {
        assert_eq!(xterm_to_color(Indexed(0)), Color::Reset);
        assert_eq!(xterm_to_color(Indexed(1)), Color::Indexed(1));
        assert_eq!(xterm_to_color(Indexed(255)), Color::Indexed(255));
        assert_eq!(
            xterm_to_color(PaletteColor::Rgb([1, 2, 3])),
            Color::Rgb(1, 2, 3)
        );
    }

    #[test]
    fn test_map_frame_widget_render() {
        let frame = MapFrame::new(
            vec![
                MapCell {
                    ch: 'A',
                    fg: Indexed(1),
                    bg: Indexed(0),
                },
                MapCell {
                    ch: 'B',
                    fg: Indexed(2),
                    bg: Indexed(0),
                },
            ],
            2,
            1,
        );
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        MapFrameWidget(&frame).render(area, &mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "A");
        assert_eq!(buf[(1, 0)].symbol(), "B");
    }

    #[test]
    fn a_frame_of_more_than_65536_cells_draws_its_last_rows() {
        let (cols, rows) = (500, 140);
        let cells = (0..usize::from(cols) * usize::from(rows))
            .map(|i| MapCell {
                ch: if i < 70_000 - 500 { 'A' } else { 'B' },
                fg: Indexed(1),
                bg: Indexed(0),
            })
            .collect();
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        MapFrameWidget(&MapFrame::new(cells, cols, rows)).render(area, &mut buf);
        assert_eq!(buf[(0, 138)].symbol(), "A");
        assert_eq!(buf[(0, 139)].symbol(), "B");
        assert_eq!(buf[(499, 139)].symbol(), "B");
    }

    /// The terminal can shrink between composing a screen and drawing it.
    #[test]
    fn a_frame_larger_than_the_buffer_is_cut_to_it() {
        let cell = MapCell {
            ch: 'A',
            fg: Indexed(0),
            bg: Indexed(0),
        };
        let frame = MapFrame::new(vec![cell; 12], 4, 3);
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 2));
        MapFrameWidget(&frame).render(Rect::new(0, 0, 4, 3), &mut buf);
        assert_eq!(buf, Buffer::with_lines(["AAA", "AAA"]));
    }
}
