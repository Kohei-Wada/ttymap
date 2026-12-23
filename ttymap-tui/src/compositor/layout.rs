//! Where the open windows sit over the map: a left and a right column
//! and a center spot. Pure geometry — no drawing, no focus handling.

use ratatui::layout::Rect;

use super::{Place, Size};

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

/// What a card asks for before it is measured.
pub(super) struct Want {
    pub place: Place,
    pub size: Size,
}

/// `height` includes borders. `recency`: higher = focused later, unique.
pub(super) struct Card {
    pub idx: usize,
    pub place: Place,
    pub size: Size,
    pub height: u16,
    pub recency: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Placed {
    pub idx: usize,
    pub rect: Rect,
    pub folded: bool,
}

/// Outer width a card at `place` gets when it asks for none.
pub(super) fn width(screen: &Screen, place: Place) -> u16 {
    let wanted = match place {
        Place::Left | Place::Right => screen.side_width,
        Place::Center => CENTER_WIDTH,
    };
    wanted.min(area(screen.map).width)
}

/// Outer width a side card asking for `size` gets: what it asks for, up
/// to the area less [`GAP`] or [`width`] if that is wider.
fn side_width(screen: &Screen, size: Size) -> u16 {
    let default = width(screen, Place::Left);
    match size.width {
        None => default,
        Some(w) => w.min(area(screen.map).width.saturating_sub(GAP).max(default)),
    }
}

fn center_width(screen: &Screen, size: Size) -> u16 {
    match size.width {
        None => width(screen, Place::Center),
        Some(w) => w.min(area(screen.map).width),
    }
}

/// The columns of the sides in use, from what each card asks for.
struct Columns {
    area: Rect,
    left: Rect,
    right: Rect,
    /// Only one side is drawn, in `left`.
    narrow: bool,
}

impl Columns {
    fn new(screen: &Screen, wants: &[&Want]) -> Self {
        let area = area(screen.map);
        let widest = |place| {
            wants
                .iter()
                .filter(|w| w.place == place)
                .map(|w| side_width(screen, w.size))
                .max()
        };
        let (left, right) = (widest(Place::Left), widest(Place::Right));
        let narrow = match (left, right) {
            (Some(l), Some(r)) => {
                u32::from(area.width) < u32::from(l) + u32::from(r) + u32::from(GAP)
            }
            _ => false,
        };
        Self {
            area,
            left: area,
            right: right_column(screen, area),
            narrow,
        }
    }

    /// The column a side card at `place` is stacked in.
    fn of(&self, place: Place) -> Rect {
        match place {
            Place::Right if !self.narrow => self.right,
            _ => self.left,
        }
    }
}

/// Outer rows a side card may take in a column `rows` tall.
fn side_limit(size: Size, rows: u16) -> u16 {
    let cap = (u32::from(rows) * 6 / 10).max(12) as u16;
    size.height.unwrap_or(cap).min(rows)
}

/// The outer width and the most outer rows each of `wants` can get, in
/// order.
pub(super) fn bounds(screen: &Screen, wants: &[Want]) -> Vec<(u16, u16)> {
    let all: Vec<&Want> = wants.iter().collect();
    let columns = Columns::new(screen, &all);
    let area = columns.area;
    wants
        .iter()
        .map(|w| match w.place {
            Place::Center => (
                center_width(screen, w.size),
                w.size.height.unwrap_or(area.height).min(area.height),
            ),
            side => (
                side_width(screen, w.size),
                side_limit(w.size, columns.of(side).height),
            ),
        })
        .collect()
}

/// Cards to draw, in paint order. `focused` is a card's `idx`.
pub(super) fn arrange(screen: &Screen, cards: &[Card], focused: Option<usize>) -> Vec<Placed> {
    let at = |place| -> Vec<&Card> { cards.iter().filter(|c| c.place == place).collect() };
    let (left, right) = (at(Place::Left), at(Place::Right));
    let side_focused = left.iter().chain(&right).any(|c| Some(c.idx) == focused);

    let wants: Vec<Want> = cards
        .iter()
        .map(|c| Want {
            place: c.place,
            size: c.size,
        })
        .collect();
    let columns = Columns::new(screen, &wants.iter().collect::<Vec<_>>());
    let area = columns.area;
    let width = |c: &Card| side_width(screen, c.size);

    let mut sides = if columns.narrow {
        let shown = last_focused(left.into_iter().chain(right));
        column(columns.left, Vec::from_iter(shown), |c| (area.x, width(c)))
    } else {
        let mut out = column(columns.left, left, |c| (area.x, width(c)));
        out.extend(column(columns.right, right, |c| {
            (area.right() - width(c), width(c))
        }));
        out
    };

    let center = last_focused(at(Place::Center)).map(|c| {
        let width = center_width(screen, c.size);
        let height = c
            .height
            .min(c.size.height.unwrap_or(u16::MAX))
            .min(area.height);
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

/// The rows of the right column, as wide as the area.
fn right_column(screen: &Screen, area: Rect) -> Rect {
    if screen.top_right_rows == 0 {
        return area;
    }
    let used = (screen.map.y + 1)
        .saturating_add(screen.top_right_rows)
        .saturating_sub(area.y);
    if area.height < used.saturating_add(MIN_ROWS_BELOW_TEXT) {
        return area;
    }
    Rect::new(area.x, area.y + used, area.width, area.height - used)
}

/// Stack `cards` from the top of the rows of `rect`, folding all but the
/// one focused last when they do not all fit. `x` gives a card's first
/// column and its width.
fn column(rect: Rect, mut cards: Vec<&Card>, x: impl Fn(&Card) -> (u16, u16)) -> Vec<Placed> {
    let capped = |c: &Card| c.height.min(side_limit(c.size, rect.height));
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
            let (x, width) = x(c);
            let placed = Placed {
                idx: c.idx,
                rect: Rect::new(x, y, width, height),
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
                size: Size::default(),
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
        // What the cards ask for, by card: none, wide on one side and
        // narrow on the other, huge, zero, and a mix.
        let wishes: [fn(usize) -> Size; 5] = [
            |_| Size::default(),
            |i| match i {
                1..=4 => size(Some(70), Some(30)),
                _ => size(Some(28), None),
            },
            |_| size(Some(u16::MAX), Some(u16::MAX)),
            |_| size(Some(0), Some(0)),
            |i| match i % 3 {
                0 => size(Some(50), None),
                1 => size(None, Some(25)),
                _ => Size::default(),
            },
        ];
        for wish in wishes {
            let mut all = cards(&specs);
            for c in &mut all {
                c.size = wish(c.idx);
            }
            sweep(&all);
        }
    }

    /// Check `all` at every screen up to 130x40: nothing leaves the map,
    /// side windows do not overlap, [`GAP`] columns stay free between
    /// the two sides, and no window is wider or taller than it asked.
    fn sweep(all: &[Card]) {
        for w in 1..=130 {
            for h in 1..=40 {
                for (top_right_rows, side_width) in [(0, 40), (12, 40), (0, 0), (5, u16::MAX)] {
                    let s = Screen {
                        top_right_rows,
                        side_width,
                        ..screen(w, h)
                    };
                    let out = arrange(&s, all, None);
                    assert!(!out.is_empty(), "{w}x{h}");
                    let area = area(s.map);
                    for p in &out {
                        let card = &all[p.idx - 1];
                        assert!(inside(s.map, p.rect), "{w}x{h}: {p:?}");
                        if !p.folded {
                            let tall = card.size.height.unwrap_or(u16::MAX);
                            assert!(p.rect.height <= tall, "{w}x{h}: {p:?}");
                        }
                        if card.place != Center && card.size.width.is_some() {
                            let most = area.width.saturating_sub(GAP).max(width(&s, Left));
                            assert!(p.rect.width <= most, "{w}x{h}: {p:?}");
                        }
                    }
                    let side = |place| -> Vec<Rect> {
                        out.iter()
                            .filter(|p| all[p.idx - 1].place == place)
                            .map(|p| p.rect)
                            .collect()
                    };
                    let (left, right) = (side(Left), side(Right));
                    let sides: Vec<Rect> = left.iter().chain(&right).copied().collect();
                    for (i, a) in sides.iter().enumerate() {
                        for b in &sides[i + 1..] {
                            assert!(!a.intersects(*b), "{w}x{h}: {a:?} {b:?}");
                        }
                    }
                    for l in &left {
                        for r in &right {
                            assert!(r.x >= l.right() + GAP, "{w}x{h}: {l:?} {r:?}");
                        }
                    }
                }
            }
        }
    }

    const fn size(width: Option<u16>, height: Option<u16>) -> Size {
        Size { width, height }
    }

    fn sized(place: Place, height: u16, width: Option<u16>, tall: Option<u16>) -> Card {
        Card {
            idx: 1,
            place,
            size: Size {
                width,
                height: tall,
            },
            height,
            recency: 1,
        }
    }

    #[test]
    fn a_window_gets_the_width_it_asks_for() {
        let out = arrange(&screen(128, 35), &[sized(Left, 10, Some(60), None)], None);
        assert_eq!(out[0].rect, Rect::new(3, 2, 60, 10));
        let out = arrange(&screen(128, 35), &[sized(Right, 10, Some(30), None)], None);
        assert_eq!(out[0].rect, Rect::new(127 - 30, 2, 30, 10));
        let out = arrange(&screen(128, 35), &[sized(Center, 10, Some(80), None)], None);
        assert_eq!(out[0].rect, Rect::new(25, 13, 80, 10));
    }

    #[test]
    fn a_wide_side_window_leaves_the_gap_free() {
        let out = arrange(&screen(128, 35), &[sized(Left, 10, Some(500), None)], None);
        assert_eq!(out[0].rect.width, 124 - GAP);
        // A wish never makes a window narrower than it would be without.
        let out = arrange(&screen(40, 35), &[sized(Left, 10, Some(500), None)], None);
        assert_eq!(out[0].rect.width, 40);
    }

    #[test]
    fn a_window_may_grow_past_the_cap_to_the_height_it_asks_for() {
        let out = arrange(&screen(128, 35), &[sized(Left, 200, None, Some(30))], None);
        assert_eq!(out[0].rect.height, 30);
        let out = arrange(&screen(128, 35), &[sized(Left, 200, None, Some(500))], None);
        assert_eq!(out[0].rect.height, 32, "the whole column");
        let out = arrange(&screen(128, 35), &[sized(Left, 7, None, Some(30))], None);
        assert_eq!(out[0].rect.height, 7, "a short window stays short");
        let out = arrange(&screen(128, 35), &[sized(Left, 200, None, Some(8))], None);
        assert_eq!(out[0].rect.height, 8, "or shorter than the cap");
    }

    #[test]
    fn two_widths_side_by_side() {
        let both = |w| {
            let mut c = cards(&[(Left, 10, 1), (Right, 10, 2)]);
            c[0].size.width = Some(60);
            c[1].size.width = Some(30);
            arrange(&screen(w, 35), &c, None)
        };
        let out = both(114);
        let rects: Vec<_> = out.iter().map(|p| p.rect).collect();
        assert_eq!(rects, [Rect::new(3, 2, 60, 10), Rect::new(83, 2, 30, 10)]);
        let out = both(113);
        assert_eq!(out.len(), 1, "60 + 30 + {GAP} columns do not fit in 109");
        assert_eq!(out[0].rect, Rect::new(3, 2, 30, 10));
    }

    #[test]
    fn bounds_are_the_width_and_the_rows_a_window_can_get() {
        let s = Screen {
            top_right_rows: 12,
            ..screen(128, 35)
        };
        let want = |place, width, height| Want {
            place,
            size: Size { width, height },
        };
        let wants = [
            want(Left, None, None),
            want(Right, None, None),
            want(Right, Some(50), Some(30)),
            want(Center, None, None),
            want(Center, Some(70), Some(20)),
        ];
        assert_eq!(
            bounds(&s, &wants),
            [(40, 19), (40, 12), (50, 20), (60, 32), (70, 20)]
        );
    }
}
