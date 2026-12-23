//! Compositor render orchestration — the **front side** of the
//! compositor module.
//!
//! Walks the focus stack and paints each visible component into a
//! ratatui `Buffer`. Lives in a separate module from
//! [`super::Compositor`] (state + event dispatch, no ratatui) so the
//! "core" half stays ratatui-free at the import-graph level: the
//! struct definition, [`Component`] trait surface, [`Op`] vocabulary,
//! and event/poll routing are all in `mod.rs` with zero ratatui
//! references.
//!
//! Phase 2 of GitHub issue #212 (compositor split).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::window::{RenderWindow, cover};
use super::{Compositor, Placement, layout};
use crate::theme::UiTheme;

/// Draw the open windows over `map_area`, then the palette.
///
/// `top_right_rows` is how many rows of text the map already shows in
/// its top right corner; `side_width` the width of the two columns.
pub fn paint(
    compositor: &Compositor,
    buf: &mut Buffer,
    map_area: Rect,
    top_right_rows: u16,
    side_width: u16,
    theme: &UiTheme,
) {
    if !compositor.windows_hidden {
        let screen = layout::Screen {
            map: map_area,
            top_right_rows,
            side_width,
        };
        paint_windows(compositor, buf, &screen, theme);
    }

    // At most one palette is open (`SwitchProvider` swaps in place).
    if let Some((idx, (_, c))) = compositor
        .stack
        .iter()
        .enumerate()
        .rev()
        .find(|(_, (_, c))| c.placement() == Placement::Floating)
    {
        let focused = idx == compositor.focused_idx;
        let mut win = RenderWindow::new(buf, map_area, theme).focused(focused);
        c.render(&mut win);
    }
}

fn paint_windows(
    compositor: &Compositor,
    buf: &mut Buffer,
    screen: &layout::Screen,
    theme: &UiTheme,
) {
    let windows: Vec<_> = compositor
        .stack
        .iter()
        .enumerate()
        .filter(|(_, (_, c))| c.placement() == Placement::Window)
        .collect();
    let wants: Vec<layout::Want> = windows
        .iter()
        .map(|(_, (_, c))| layout::Want {
            place: c.place(),
            size: c.size(),
        })
        .collect();
    let bounds = layout::bounds(screen, &wants);
    let cards: Vec<layout::Card> = windows
        .iter()
        .zip(wants)
        .zip(bounds)
        .filter_map(|((&(idx, (id, c)), want), (width, height))| {
            Some(layout::Card {
                idx,
                place: want.place,
                size: want.size,
                height: c.measure(width, height)?,
                recency: compositor.recent.iter().position(|r| r == id)?,
            })
        })
        .collect();

    for placed in layout::arrange(screen, &cards, Some(compositor.focused_idx)) {
        let component = &compositor.stack[placed.idx].1;
        if placed.folded {
            cover(buf, placed.rect);
            ratatui::widgets::Widget::render(theme.title_row(component.name()), placed.rect, buf);
        } else {
            let focused = placed.idx == compositor.focused_idx;
            let mut win = RenderWindow::new(buf, placed.rect, theme).focused(focused);
            component.render(&mut win);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CardId, Component, Context, Op, Place};
    use super::*;
    use crate::theme::{DARK, ThemeId};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::Paragraph;
    use ttymap_shared::key::{KeyCode, KeyEvent, KeyModifiers};

    const CTX: Context = Context {
        theme_id: ThemeId::Dark,
        cursor: None,
    };

    /// A window whose rows all read `name`; `rows: 0` takes no room.
    struct Card {
        name: &'static str,
        place: Place,
        rows: u16,
    }

    impl Component for Card {
        fn measure(&self, _width: u16, _height: u16) -> Option<u16> {
            (self.rows > 0).then_some(self.rows + 2)
        }
        fn render(&self, win: &mut RenderWindow) {
            let inner = win.panel(win.area(), self.name);
            let text = vec![ratatui::text::Line::from(self.name); inner.height.into()];
            win.render_widget(Paragraph::new(text), inner);
        }
        fn name(&self) -> &'static str {
            self.name
        }
        fn placement(&self) -> Placement {
            Placement::Window
        }
        fn place(&self) -> Place {
            self.place
        }
    }

    struct Base;
    impl Component for Base {
        fn name(&self) -> &'static str {
            "map"
        }
    }

    struct Palette;
    impl Component for Palette {
        fn render(&self, win: &mut RenderWindow) {
            let area = win.area();
            win.panel(Rect::new(area.x, area.y, area.width, 6), "palette");
        }
        fn name(&self) -> &'static str {
            "palette"
        }
    }

    fn card(name: &'static str, rows: u16) -> Box<Card> {
        let place = Place::Left;
        Box::new(Card { name, place, rows })
    }

    fn with_cards(cards: &[(&'static str, u16)]) -> (Compositor, Vec<CardId>) {
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        let ids = cards
            .iter()
            .map(|&(name, rows)| c.push(card(name, rows)))
            .collect();
        (c, ids)
    }

    /// The map area drawn on, as text rows.
    fn screen(c: &Compositor, w: u16, h: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let theme = UiTheme::from_palette(&DARK);
        terminal
            .draw(|f| {
                let area = f.area();
                paint(c, f.buffer_mut(), area, 0, 40, &theme)
            })
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    /// Names of the windows drawn open (their body rows are visible).
    fn open_windows(c: &Compositor) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for row in screen(c, 100, 24) {
            let Some(body) = row.trim().strip_prefix('│') else {
                continue;
            };
            let name = body.trim_end_matches('│').trim().to_string();
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }

    fn blank(c: &Compositor) -> bool {
        screen(c, 100, 24).iter().all(|r| r.trim().is_empty())
    }

    fn focused_name(c: &Compositor) -> &'static str {
        c.stack[c.focused_idx].1.name()
    }

    #[test]
    fn a_window_is_as_tall_as_it_measures() {
        let (c, _) = with_cards(&[("alpha", 3)]);
        let rows = screen(&c, 100, 24);
        assert_eq!(rows.iter().filter(|r| r.contains("│alpha")).count(), 3);
        assert!(rows[1].contains(" alpha "));
        assert!(rows[0].trim().is_empty());
    }

    #[test]
    fn a_window_replaces_a_wide_character_it_half_covers() {
        let (c, _) = with_cards(&[("alpha", 3)]);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let theme = UiTheme::from_palette(&DARK);
        terminal
            .draw(|f| {
                // The window starts at column 2, the second half of あ.
                f.buffer_mut()
                    .set_string(1, 1, "あい", ratatui::style::Style::default());
                let area = f.area();
                paint(&c, f.buffer_mut(), area, 0, 40, &theme);
            })
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(2, 1)].symbol(), "╭");
    }

    #[test]
    fn a_card_that_measures_nothing_takes_no_room() {
        let (c, _) = with_cards(&[("ghost", 0), ("alpha", 3)]);
        let rows = screen(&c, 100, 24);
        assert!(rows.iter().all(|r| !r.contains("ghost")));
        assert!(rows[1].contains(" alpha "));
    }

    #[test]
    fn focus_memory_survives_the_map() {
        let (mut c, _) = with_cards(&[("alpha", 50), ("beta", 50)]);
        c.cycle(false);
        assert_eq!(focused_name(&c), "alpha");
        c.cycle(false);
        assert_eq!(focused_name(&c), "map");
        assert_eq!(open_windows(&c), vec!["alpha"]);
        let rows = screen(&c, 100, 24);
        assert!(
            rows.iter().any(|r| r.contains(" beta ")),
            "beta keeps a title"
        );
    }

    #[test]
    fn focus_memory_survives_the_palette() {
        let (mut c, _) = with_cards(&[("alpha", 50), ("beta", 50)]);
        c.cycle(false);
        assert_eq!(focused_name(&c), "alpha");
        c.cycle(false);
        assert_eq!(focused_name(&c), "map");
        let palette = c.push(Box::new(Palette));
        c.close_by_id(palette);
        assert_eq!(focused_name(&c), "map", "focus returns to the map");
        assert_eq!(open_windows(&c), vec!["alpha"]);
    }

    #[test]
    fn hiding_sends_keys_to_the_map() {
        let (mut c, _) = with_cards(&[("alpha", 3), ("beta", 3)]);
        c.toggle_windows();
        assert!(blank(&c));
        assert!(c.is_base_focused());

        let palette = c.push(Box::new(Palette));
        assert!(!blank(&c), "the palette is unaffected");
        c.close_by_id(palette);
        assert!(
            c.is_base_focused(),
            "closing the palette focuses no hidden window"
        );

        c.toggle_windows();
        assert_eq!(open_windows(&c), vec!["alpha", "beta"]);
        assert!(c.is_base_focused());
    }

    #[test]
    fn cycling_or_opening_shows_again() {
        let (mut c, _) = with_cards(&[("alpha", 3)]);
        c.toggle_windows();
        let ops = c.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &CTX);
        assert!(matches!(ops[..], [Op::Command(_)]));
        c.cycle(true);
        assert_eq!(focused_name(&c), "alpha");
        assert_eq!(open_windows(&c), vec!["alpha"]);

        c.toggle_windows();
        c.push(card("beta", 3));
        assert_eq!(open_windows(&c), vec!["alpha", "beta"]);
    }

    #[test]
    fn showing_one_window_shows_all_and_focuses_it() {
        let (mut c, ids) = with_cards(&[("alpha", 3), ("beta", 3)]);
        c.toggle_windows();
        assert!(c.windows_hidden());
        c.show(ids[0]);
        assert!(!c.windows_hidden());
        assert_eq!(focused_name(&c), "alpha");
        assert_eq!(open_windows(&c), vec!["alpha", "beta"]);

        c.close_by_id(ids[0]);
        c.toggle_windows();
        c.show(ids[0]);
        assert!(blank(&c), "a closed window cannot be shown");
        assert!(c.is_base_focused());
    }

    #[test]
    fn closing_while_hidden_or_folded() {
        let (mut c, ids) = with_cards(&[("alpha", 50), ("beta", 50), ("gamma", 50)]);
        // alpha is folded: closing it leaves the focused window alone.
        assert_eq!(focused_name(&c), "gamma");
        c.close_by_id(ids[0]);
        assert_eq!(focused_name(&c), "gamma");
        assert!(screen(&c, 100, 24).iter().all(|r| !r.contains("alpha")));

        c.toggle_windows();
        c.close_by_id(ids[1]);
        assert!(c.is_base_focused());
        c.toggle_windows();
        assert_eq!(open_windows(&c), vec!["gamma"]);

        c.toggle_windows();
        c.close_by_id(ids[2]);
        assert!(c.is_base_focused());
        assert!(blank(&c));
        c.push(card("delta", 3));
        assert_eq!(open_windows(&c), vec!["delta"]);
    }

    #[test]
    fn palette_covers_windows() {
        let (mut c, _) = with_cards(&[("alpha", 3)]);
        c.push(Box::new(Palette));
        let rows = screen(&c, 100, 24);
        assert!(rows[0].contains(" palette "));
        assert!(rows.iter().all(|r| !r.contains("alpha")));
    }

    #[test]
    fn resizing_to_a_few_cells_and_back_keeps_the_windows() {
        let (mut c, _) = with_cards(&[("alpha", 3), ("beta", 50)]);
        c.push(Box::new(Card {
            name: "gamma",
            place: Place::Center,
            rows: 9,
        }));
        let before = screen(&c, 100, 24);
        for (w, h) in [(1, 1), (3, 2), (20, 6), (2, 40), (130, 1)] {
            screen(&c, w, h);
        }
        assert_eq!(screen(&c, 100, 24), before);
    }
}
