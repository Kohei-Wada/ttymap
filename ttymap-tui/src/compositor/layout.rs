//! Where the open windows sit over the map: a left and a right column
//! and a center spot. Pure geometry — no drawing, no focus handling.

use ratatui::layout::Rect;

use super::Place;

const CENTER_WIDTH: u16 = 60;
/// Map columns that stay free between the two side columns.
const GAP: u16 = 20;
/// Rows the open window keeps before titles in its column are dropped.
const MIN_OPEN_ROWS: u16 = 5;
/// Rows the right column needs under `top-right` text to start there.
const MIN_ROWS_BELOW_TEXT: u16 = 8;

pub(super) struct Screen {
    pub map: Rect,
    pub top_right_rows: u16,
    pub side_width: u16,
}

/// `height` includes borders. `recency`: higher = focused later, unique.
pub(super) struct Card {
    pub idx: usize,
    pub place: Place,
    pub height: u16,
    pub recency: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Placed {
    pub idx: usize,
    pub rect: Rect,
    pub folded: bool,
}

/// Outer width a card at `place` is measured at.
pub(super) fn width(screen: &Screen, place: Place) -> u16 {
    let wanted = match place {
        Place::Left | Place::Right => screen.side_width,
        Place::Center => CENTER_WIDTH,
    };
    wanted.min(area(screen.map).width)
}

/// Outer rows the tallest card can get.
pub(super) fn height(screen: &Screen) -> u16 {
    area(screen.map).height
}

/// Cards to draw, in paint order. `focused` is a card's `idx`.
pub(super) fn arrange(screen: &Screen, cards: &[Card], focused: Option<usize>) -> Vec<Placed> {
    let at = |place| -> Vec<&Card> { cards.iter().filter(|c| c.place == place).collect() };
    let (left, right) = (at(Place::Left), at(Place::Right));
    let side_focused = left.iter().chain(&right).any(|c| Some(c.idx) == focused);

    let area = area(screen.map);
    let width = width(screen, Place::Left);
    let left_column = Rect { width, ..area };
    let narrow = u32::from(area.width) < u32::from(width) * 2 + u32::from(GAP);

    let mut sides = if narrow && !left.is_empty() && !right.is_empty() {
        let shown = last_focused(left.into_iter().chain(right));
        column(left_column, Vec::from_iter(shown))
    } else {
        let mut out = column(left_column, left);
        out.extend(column(right_column(screen, area, width), right));
        out
    };

    let center = last_focused(at(Place::Center)).map(|c| {
        let width = self::width(screen, Place::Center);
        let height = c.height.min(area.height);
        Placed {
            idx: c.idx,
            rect: Rect::new(
                area.x + (area.width - width) / 2,
                area.y + (area.height - height) / 2,
                width,
                height,
            ),
            folded: false,
        }
    });
    match center {
        Some(center) if side_focused => sides.insert(0, center),
        Some(center) => sides.push(center),
        None => {}
    }
    sides
}

/// The part of the map windows may cover: a margin where there is
/// room for one, and the row of the attribution and scale bar.
fn area(map: Rect) -> Rect {
    let mut area = if map.width >= 50 && map.height >= 14 {
        Rect::new(map.x + 2, map.y + 1, map.width - 4, map.height - 2)
    } else {
        map
    };
    if area.height > 1 {
        area.height -= 1;
    }
    area
}

fn right_column(screen: &Screen, area: Rect, width: u16) -> Rect {
    let x = area.right() - width;
    let full = Rect::new(x, area.y, width, area.height);
    if screen.top_right_rows == 0 {
        return full;
    }
    let used = (screen.map.y + 1)
        .saturating_add(screen.top_right_rows)
        .saturating_sub(area.y);
    if area.height < used.saturating_add(MIN_ROWS_BELOW_TEXT) {
        return full;
    }
    Rect::new(x, area.y + used, width, area.height - used)
}

/// Stack `cards` from the top of `rect`, folding all but the one
/// focused last when they do not all fit.
fn column(rect: Rect, mut cards: Vec<&Card>) -> Vec<Placed> {
    let cap = (u32::from(rect.height) * 6 / 10).max(12) as u16;
    let capped = |c: &Card| c.height.min(cap).min(rect.height);
    let total: u32 = cards.iter().map(|c| u32::from(capped(c))).sum();
    let folds = total > u32::from(rect.height);
    if folds {
        let fit = usize::from(rect.height.saturating_sub(MIN_OPEN_ROWS)) + 1;
        let mut recencies: Vec<usize> = cards.iter().map(|c| c.recency).collect();
        recencies.sort_unstable_by(|a, b| b.cmp(a));
        recencies.truncate(fit);
        cards.retain(|c| recencies.contains(&c.recency));
    }
    let open = last_focused(cards.iter().copied()).map(|c| c.idx);
    let room = rect.height - cards.len().saturating_sub(1).min(rect.height.into()) as u16;

    let mut y = rect.y;
    cards
        .iter()
        .map(|c| {
            let folded = folds && Some(c.idx) != open;
            let height = match (folds, folded) {
                (_, true) => 1,
                (true, false) => capped(c).min(room),
                (false, false) => capped(c),
            };
            let placed = Placed {
                idx: c.idx,
                rect: Rect::new(rect.x, y, rect.width, height),
                folded,
            };
            y += height;
            placed
        })
        .collect()
}

fn last_focused<'a>(cards: impl IntoIterator<Item = &'a Card>) -> Option<&'a Card> {
    cards.into_iter().max_by_key(|c| c.recency)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(w: u16, h: u16) -> Screen {
        Screen {
            map: Rect::new(1, 1, w, h),
            top_right_rows: 0,
            side_width: 40,
        }
    }

    /// Cards numbered from 1 in open order, from `(place, height, recency)`.
    fn cards(specs: &[(Place, u16, usize)]) -> Vec<Card> {
        specs
            .iter()
            .enumerate()
            .map(|(i, &(place, height, recency))| Card {
                idx: i + 1,
                place,
                height,
                recency,
            })
            .collect()
    }

    fn inside(outer: Rect, inner: Rect) -> bool {
        outer.intersection(inner) == inner
    }

    use Place::{Center, Left, Right};

    #[test]
    fn one_window_takes_its_content_height() {
        let out = arrange(&screen(128, 35), &cards(&[(Left, 10, 1)]), Some(1));
        assert_eq!(
            out,
            vec![Placed {
                idx: 1,
                rect: Rect::new(3, 2, 40, 10),
                folded: false
            }]
        );
    }

    #[test]
    fn tall_window_stops_at_sixty_percent() {
        let out = arrange(&screen(128, 35), &cards(&[(Left, 200, 1)]), Some(1));
        assert_eq!(out[0].rect, Rect::new(3, 2, 40, 19));
    }

    #[test]
    fn column_stacks_in_open_order() {
        for (a, b) in [(1, 2), (2, 1)] {
            let out = arrange(
                &screen(128, 35),
                &cards(&[(Left, 5, a), (Left, 6, b)]),
                None,
            );
            let rows: Vec<_> = out.iter().map(|p| (p.idx, p.rect.y)).collect();
            assert_eq!(rows, vec![(1, 2), (2, 7)]);
        }
    }

    #[test]
    fn column_folds_all_but_the_last_focused() {
        let out = arrange(
            &screen(128, 35),
            &cards(&[(Left, 19, 1), (Left, 19, 3), (Left, 19, 2)]),
            None,
        );
        let rows: Vec<_> = out
            .iter()
            .map(|p| (p.rect.y, p.rect.height, p.folded))
            .collect();
        assert_eq!(rows, vec![(2, 1, true), (3, 19, false), (22, 1, true)]);
    }

    #[test]
    fn titles_that_do_not_fit_are_dropped() {
        let specs: Vec<_> = (1..=10).map(|i| (Left, 20, i)).collect();
        let s = screen(80, 12);
        let out = arrange(&s, &cards(&specs), None);
        assert!(out.iter().all(|p| inside(s.map, p.rect)), "{out:?}");
        let open: Vec<_> = out.iter().filter(|p| !p.folded).collect();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].idx, 10);
        assert!(open[0].rect.height >= 5);
        let drawn: Vec<_> = out.iter().map(|p| p.idx).collect();
        assert!(drawn.len() < 10);
        let kept: Vec<_> = (11 - drawn.len()..=10).collect();
        assert_eq!(drawn, kept, "the least recently focused go first");
    }

    #[test]
    fn right_column_starts_below_text() {
        let s = Screen {
            top_right_rows: 12,
            ..screen(128, 35)
        };
        let out = arrange(&s, &cards(&[(Right, 5, 1)]), None);
        assert_eq!(out[0].rect, Rect::new(127 - 40, 14, 40, 5));
    }

    #[test]
    fn right_column_ignores_text_without_room() {
        let s = Screen {
            top_right_rows: 12,
            ..screen(128, 18)
        };
        let out = arrange(&s, &cards(&[(Right, 5, 1)]), None);
        assert_eq!(out[0].rect.y, 2);
    }

    #[test]
    fn narrow_shows_only_the_last_focused_side() {
        let both = cards(&[(Left, 5, 1), (Right, 5, 2)]);
        // The area is 4 columns narrower than the map.
        let out = arrange(&screen(103, 35), &both, None);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].idx, out[0].rect.x), (2, 3));
        assert_eq!(arrange(&screen(104, 35), &both, None).len(), 2);
    }

    #[test]
    fn one_used_column_is_never_narrow() {
        let out = arrange(&screen(64, 35), &cards(&[(Left, 5, 1), (Left, 5, 2)]), None);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn center_shows_the_last_focused() {
        let out = arrange(
            &screen(128, 35),
            &cards(&[(Center, 10, 2), (Center, 10, 1)]),
            None,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].idx, 1);
        assert_eq!(out[0].rect, Rect::new(35, 13, 60, 10));
    }

    #[test]
    fn focused_side_paints_over_center() {
        let both = cards(&[(Left, 5, 1), (Center, 5, 2)]);
        let order = |focused| -> Vec<usize> {
            arrange(&screen(80, 30), &both, focused)
                .iter()
                .map(|p| p.idx)
                .collect()
        };
        assert_eq!(order(Some(1)), vec![2, 1]);
        assert_eq!(order(Some(2)), vec![1, 2]);
        assert_eq!(order(None), vec![1, 2]);
    }

    #[test]
    fn width_is_capped_by_the_area() {
        assert_eq!(width(&screen(128, 35), Left), 40);
        assert_eq!(width(&screen(128, 35), Center), 60);
        assert_eq!(width(&screen(30, 10), Left), 30);
        assert_eq!(width(&screen(50, 35), Center), 46);
    }

    #[test]
    fn windows_never_overlap_or_leave_the_map() {
        let specs = [
            (Left, 20, 3),
            (Left, 8, 1),
            (Left, 30, 6),
            (Left, 4, 2),
            (Right, 25, 5),
            (Right, 3, 7),
            (Center, 40, 4),
        ];
        let all = cards(&specs);
        for w in 1..=130 {
            for h in 1..=40 {
                for (top_right_rows, side_width) in [(0, 40), (12, 40), (0, 0), (5, u16::MAX)] {
                    let s = Screen {
                        top_right_rows,
                        side_width,
                        ..screen(w, h)
                    };
                    let out = arrange(&s, &all, None);
                    assert!(!out.is_empty(), "{w}x{h}");
                    let sides: Vec<Rect> = out
                        .iter()
                        .inspect(|p| assert!(inside(s.map, p.rect), "{w}x{h}: {p:?}"))
                        .filter(|p| p.idx != 7)
                        .map(|p| p.rect)
                        .collect();
                    for (i, a) in sides.iter().enumerate() {
                        for b in &sides[i + 1..] {
                            assert!(!a.intersects(*b), "{w}x{h}: {a:?} {b:?}");
                        }
                    }
                }
            }
        }
    }
}
