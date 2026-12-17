//! Command-palette popup — centered over the map. Single bordered
//! block enclosing an input line (provider prompt + query) and a
//! scrollable table driven by the current provider's items.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};

use unicode_width::UnicodeWidthStr;

use crate::compositor::window::RenderWindow;
use crate::theme::StyleKind;

use super::provider::ItemColor;

use super::PaletteComponent;

/// Hard cap on visible candidate rows. Keeps the popup compact even
/// on large terminals and turns the table into a fixed-height
/// scrollable viewport — ratatui's `Table` auto-scrolls to keep the
/// selected row in view when items overflow this window.
const MAX_VISIBLE_ROWS: u16 = 10;

const HIGHLIGHT: &str = "> ";
const HINT_WIDTH: u16 = 16;
/// Between a label and the grey word for its kind.
const KIND_GAP: &str = "  ";

pub fn render_panel(widget: &PaletteComponent, win: &mut RenderWindow) {
    let map_inner = win.area();
    if map_inner.width < 30 || map_inner.height < 6 {
        return;
    }
    let provider = &widget.provider;
    let items = provider.items();

    let popup_width = (map_inner.width * 2 / 3).max(40).min(map_inner.width - 2);
    let max_rows = map_inner
        .height
        .saturating_sub(6)
        .clamp(3, MAX_VISIBLE_ROWS);
    let loading = widget.is_loading();
    let visible = items.len() as u16 + u16::from(loading && items.is_empty());
    let rows = visible.max(1).min(max_rows);
    let popup_height = rows + 4;

    let x = map_inner.x + (map_inner.width - popup_width) / 2;
    let y = map_inner.y + 1;
    let popup_area = Rect::new(x, y, popup_width, popup_height);

    // Title carries the scroll position so users can tell at a
    // glance which slice of the candidate list they're looking at,
    // especially after the cap turned the table into a viewport.
    let title = if items.is_empty() {
        "command palette".to_string()
    } else {
        format!("command palette · {}/{}", widget.selected + 1, items.len())
    };
    let inner = win.panel(popup_area, &title);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // prompt + query
            Constraint::Length(1), // blank
            Constraint::Min(1),    // table
        ])
        .split(inner);

    let body = win.style(StyleKind::Body);
    let muted = win.style(StyleKind::Muted);
    let selected = win.style(StyleKind::Selected);

    let input_text = Paragraph::new(Line::from(Span::styled(
        format!("{}{}", provider.prompt(), widget.query),
        body,
    )))
    .style(body);
    win.frame().render_widget(input_text, chunks[0]);

    // What the label column holds beside the "> " the table keeps for
    // the selected row and the gap before the hint.
    let label_width = usize::from(
        chunks[2]
            .width
            .saturating_sub(HIGHLIGHT.len() as u16 + 1 + HINT_WIDTH),
    );
    // A list shows few colors: each is made readable once.
    let mut readable = Vec::new();
    let mut table_rows: Vec<Row<'static>> = items
        .iter()
        .map(|item| {
            let hint_cell = if item.hint.is_empty() {
                String::new()
            } else {
                format!("[{}]", item.hint)
            };
            let color = item
                .color
                .as_ref()
                .and_then(|c| match c {
                    ItemColor::Name(name) => win.named_color(name),
                    ItemColor::Value(c) => Some(*c),
                })
                .map(|c| match readable.iter().find(|(from, _)| *from == c) {
                    Some((_, to)) => *to,
                    None => {
                        let to = win.readable(c);
                        readable.push((c, to));
                        to
                    }
                });
            let mut label = vec![Span::styled(
                item.label.clone(),
                color.map_or(body, |c| body.fg(c)),
            )];
            if !item.kind.is_empty()
                && item.label.width() + KIND_GAP.len() + item.kind.width() <= label_width
            {
                label.push(Span::raw(KIND_GAP));
                label.push(Span::styled(item.kind.clone(), muted));
            }
            Row::new(vec![
                Cell::from(Line::from(label)).style(body),
                Cell::from(hint_cell).style(muted),
            ])
        })
        .collect();

    // Surface the loading state as a non-selectable row when the
    // provider hasn't returned anything yet, so the user can tell
    // their input registered. Once results arrive the row drops out.
    if loading && items.is_empty() {
        table_rows.push(Row::new(vec![
            Cell::from("…".to_string()).style(muted),
            Cell::from(String::new()).style(muted),
        ]));
    }

    let mut state = TableState::default();
    state.select(if items.is_empty() {
        None
    } else {
        Some(widget.selected)
    });

    let table = Table::new(
        table_rows,
        [Constraint::Min(10), Constraint::Length(HINT_WIDTH)],
    )
    .style(body)
    .highlight_symbol(HIGHLIGHT)
    .row_highlight_style(selected)
    .column_spacing(1);

    win.frame()
        .render_stateful_widget(table, chunks[2], &mut state);

    // Match the rail to the table chunk (not the full popup) so it
    // doesn't bleed alongside the prompt/blank rows above. The helper
    // shrinks by 1 row each side internally, so pad by 1 here.
    let table_chunk = chunks[2];
    let scrollbar_rect = Rect::new(
        popup_area.x,
        table_chunk.y.saturating_sub(1),
        popup_area.width,
        table_chunk.height + 2,
    );
    let position = (widget.selected as u16)
        .saturating_add(1)
        .saturating_sub(rows);
    win.scrollbar(scrollbar_rect, items.len() as u16, position, rows);
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::super::provider::{ItemColor, PaletteItem, PaletteProvider};
    use super::*;
    use crate::compositor::Context;
    use crate::palette::PaletteAction;
    use crate::theme::{DARK, UiTheme, ui};
    use ttymap_engine::theme::Indexed;

    struct Rows(Vec<PaletteItem>);

    impl PaletteProvider for Rows {
        fn prompt(&self) -> &str {
            "/"
        }
        fn filter(&mut self, _query: &str) {}
        fn items(&self) -> &[PaletteItem] {
            &self.0
        }
        fn execute(&mut self, _idx: usize, _ctx: &Context) -> PaletteAction {
            PaletteAction::Close
        }
    }

    fn item(label: &str, kind: &str, color: ItemColor) -> PaletteItem {
        PaletteItem {
            label: label.into(),
            hint: "1.2 km NE".into(),
            color: Some(color),
            kind: kind.into(),
        }
    }

    /// The palette drawn over a `w` columns wide map: its text rows, and
    /// the color of the first cell of `find` on its row.
    fn draw(items: Vec<PaletteItem>, w: u16, find: &str) -> (Vec<String>, Option<Color>) {
        let p = PaletteComponent::with_provider(Box::new(Rows(items)));
        let mut terminal = Terminal::new(TestBackend::new(w, 20)).unwrap();
        let theme = UiTheme::from_palette(&DARK);
        terminal
            .draw(|f| {
                let area = f.area();
                render_panel(&p, &mut RenderWindow::new(f, area, &theme));
            })
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut rows = Vec::new();
        let mut color = None;
        for y in 0..20 {
            // Each cell's text and where it starts in the row.
            let (mut row, mut starts) = (String::new(), Vec::new());
            let mut x = 0;
            while x < w {
                let cell = &buf[(x, y)];
                starts.push((row.len(), cell.fg));
                row.push_str(cell.symbol());
                x += cell.symbol().width().max(1) as u16;
            }
            if let Some(i) = row
                .find(find)
                .filter(|_| !find.is_empty() && color.is_none())
            {
                color = starts.iter().find(|(at, _)| *at == i).map(|(_, fg)| *fg);
            }
            rows.push(row);
        }
        (rows, color)
    }

    #[test]
    fn a_row_shows_its_label_in_its_color_and_what_it_is_in_grey() {
        let items = || {
            vec![
                item("新宿", "station", ItemColor::Value(Indexed(214))),
                item("Tokyo", "city", ItemColor::Name("label_city".into())),
            ]
        };
        let (rows, tokyo) = draw(items(), 120, "Tokyo");
        assert!(
            rows.iter().any(|r| r.contains("新宿  station")),
            "{rows:#?}"
        );
        assert!(
            rows.iter()
                .any(|r| r.contains("Tokyo  city") && r.contains("[1.2 km NE]"))
        );
        let city_red = DARK.place_city.readable_on(DARK.background, DARK.muted);
        assert_eq!(tokyo, Some(ui::color(city_red)));
        let (_, city) = draw(items(), 120, "city");
        let grey = StyleKind::Muted.resolve(&UiTheme::from_palette(&DARK)).fg;
        assert_eq!(city, grey);
        // The selected row reads as every selected row does.
        let (_, shinjuku) = draw(items(), 120, "新宿");
        let selected = StyleKind::Selected
            .resolve(&UiTheme::from_palette(&DARK))
            .fg;
        assert_eq!(shinjuku, selected);
        let mut below = items();
        below.reverse();
        let (_, shinjuku) = draw(below, 120, "新宿");
        assert_eq!(shinjuku, Some(Color::Indexed(214)));
    }

    #[test]
    fn a_dark_gray_label_is_lifted_clear_of_the_grey_kind() {
        let items = vec![
            item("Tokyo", "city", ItemColor::Name("label_city".into())),
            item("新宿", "station", ItemColor::Value(DARK.rail_station_label)),
        ];
        let (_, name) = draw(items, 120, "新宿");
        let grey = StyleKind::Muted.resolve(&UiTheme::from_palette(&DARK)).fg;
        assert_ne!(name, Some(ui::color(DARK.rail_station_label)));
        assert_ne!(name, grey);
        let Some(Color::Indexed(lifted)) = name else {
            panic!("{name:?}")
        };
        let lightness = |i| ttymap_engine::theme::palette::xterm_rgb(i)[0];
        assert!(lightness(lifted) > lightness(242), "{lifted}");
    }

    #[test]
    fn a_narrow_row_keeps_the_name_and_distance_and_drops_the_kind() {
        let long = "東京都新宿区西新宿二丁目八番一号";
        let items = vec![item(long, "neighbourhood", ItemColor::Value(Indexed(214)))];
        let (rows, _) = draw(items, 80, "");
        let row = rows.iter().find(|r| r.contains(long)).expect("the name");
        assert!(row.contains("[1.2 km NE]"), "{row}");
        assert!(!row.contains("neighbourhood"), "{row}");
    }
}
