//! Road names written along their roads, a character a cell.
//!
//! A terminal cell cannot turn text, so a name follows its road in
//! steps: where the road runs more across than down, one character a
//! column, each in the row the road is in at that column; else one a
//! row, each in the road's column at that row. A name goes only where
//! its road keeps on one way for the whole name and climbs at most one
//! row a column (or one column a row), so every name reads in order.
//! A word goes straight where the road keeps within a cell of its
//! middle. Wide characters (CJK) may step with the road a character at
//! a time; letters may not, so on a road too steep for their words to
//! run along, the words are stacked a row each, across the road.

use unicode_width::UnicodeWidthChar;

/// Dots along a road between two places a name is tried at.
pub(super) const STEP: f64 = 4.0;
/// Dots along a road between the end of a name and the next try at it.
pub(super) const REPEAT: f64 = 96.0;
/// Cells, rows counted twice, a name keeps from another of its own.
const SAME_NAME: f64 = 40.0;

/// Where a name's characters go: `(col, row)` of each, in reading order.
pub(super) type Glyphs = Vec<(i32, i32)>;

/// The cells names are written in this frame.
#[derive(Default)]
pub(super) struct Cells {
    cols: usize,
    rows: usize,
    taken: Vec<bool>,
    named: Vec<(String, [f64; 2])>,
}

impl Cells {
    /// Empty, for a canvas of `cols` by `rows`.
    pub(super) fn clear(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.taken.clear();
        self.taken.resize(cols * rows, false);
        self.named.clear();
    }

    /// Mark `width` cells of `row` from `col` as written.
    pub(super) fn take(&mut self, col: i32, row: i32, width: usize) {
        for c in col..col + width as i32 {
            if let Some(i) = self.index(c, row) {
                self.taken[i] = true;
            }
        }
    }

    /// Whether `text` can go in `glyphs`: every cell on the canvas,
    /// a row and two columns clear of written cells, and the name not
    /// written near.
    pub(super) fn fits(&self, text: &str, glyphs: &Glyphs) -> bool {
        let mid = middle(glyphs);
        if self
            .named
            .iter()
            .any(|(t, at)| t == text && far(*at, mid) < SAME_NAME)
        {
            return false;
        }
        text.chars().zip(glyphs).all(|(ch, &(col, row))| {
            let w = ch.width().unwrap_or(1).max(1) as i32;
            self.index(col, row).is_some()
                && self.index(col + w - 1, row).is_some()
                && (row - 1..=row + 1).all(|r| {
                    (col - 2..=col + w + 1).all(|c| self.index(c, r).is_none_or(|i| !self.taken[i]))
                })
        })
    }

    /// Mark `glyphs` of `text` as written.
    pub(super) fn write(&mut self, text: &str, glyphs: &Glyphs) {
        for (ch, &(col, row)) in text.chars().zip(glyphs) {
            self.take(col, row, ch.width().unwrap_or(1).max(1));
        }
        self.named.push((text.to_string(), middle(glyphs)));
    }

    fn index(&self, col: i32, row: i32) -> Option<usize> {
        (col >= 0 && row >= 0 && (col as usize) < self.cols && (row as usize) < self.rows)
            .then(|| row as usize * self.cols + col as usize)
    }
}

fn middle(glyphs: &Glyphs) -> [f64; 2] {
    let (c, r) = glyphs[glyphs.len() / 2];
    [f64::from(c), f64::from(r)]
}

fn far(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(2.0 * (a[1] - b[1]))
}

/// A line in dots, with how far along it each point is.
pub(super) struct Line<'a> {
    pts: &'a [[f64; 2]],
    arc: Vec<f64>,
}

impl<'a> Line<'a> {
    pub(super) fn new(pts: &'a [[f64; 2]]) -> Self {
        let mut arc = Vec::with_capacity(pts.len());
        let mut s = 0.0;
        for (i, p) in pts.iter().enumerate() {
            if i > 0 {
                s += (p[0] - pts[i - 1][0]).hypot(p[1] - pts[i - 1][1]);
            }
            arc.push(s);
        }
        Self { pts, arc }
    }

    pub(super) fn len(&self) -> f64 {
        self.arc.last().copied().unwrap_or(0.0)
    }

    /// The segment `s` dots along falls in, and the point there.
    pub(super) fn at(&self, s: f64) -> Option<(usize, [f64; 2])> {
        let i = self.arc.partition_point(|&a| a <= s).checked_sub(1)?;
        if i + 1 >= self.pts.len() {
            return None;
        }
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let len = self.arc[i + 1] - self.arc[i];
        let t = if len > 0.0 {
            (s - self.arc[i]) / len
        } else {
            0.0
        };
        Some((i, [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]))
    }

    /// The cells to write `text` in along the line from `s` dots along,
    /// and the dots of line it took; `None` where it does not run
    /// straight enough for it.
    pub(super) fn fit(&self, text: &str, s: f64) -> Option<(Glyphs, f64)> {
        if text.trim().is_empty() {
            return None;
        }
        let chars: Vec<char> = text.chars().collect();
        let widths: Vec<i32> = chars
            .iter()
            .map(|c| c.width().unwrap_or(1).max(1) as i32)
            .collect();
        let across: i32 = widths.iter().sum();
        let (i, p0) = self.at(s)?;
        // Which way the road runs over the length of the name.
        let p1 = match self.at(s + f64::from(across) * 2.0) {
            Some((_, p)) => p,
            None => *self.pts.last()?,
        };
        let start = (i, p0);
        let letters = !widths.contains(&2);
        if (p1[0] - p0[0]).abs() / 2.0 >= (p1[1] - p0[1]).abs() / 4.0 {
            self.run(&chars, &widths, start, Axis::Row).or_else(|| {
                if letters {
                    self.stack(&chars, &widths, start)
                } else {
                    self.run(&chars, &widths, start, Axis::Column)
                }
            })
        } else {
            self.run(&chars, &widths, start, Axis::Column)
                .or_else(|| self.run(&chars, &widths, start, Axis::Row))
        }
    }

    /// The line from `p0` in segment `i` until it has gone `need` dots
    /// along `axis` (0 across, 1 down), and the dots of line that took;
    /// `None` if it turns back on that axis or ends first.
    fn ahead(
        &self,
        (i, p0): (usize, [f64; 2]),
        axis: usize,
        need: f64,
    ) -> Option<(Vec<[f64; 2]>, f64)> {
        let mut sub = vec![p0];
        let mut way = 0.0;
        let mut j = i + 1;
        loop {
            let q = *self.pts.get(j)?;
            let last = *sub.last()?;
            let d = q[axis] - last[axis];
            if d != 0.0 {
                if way != 0.0 && d.signum() != way {
                    return None;
                }
                way = d.signum();
            }
            if (q[axis] - p0[axis]).abs() >= need {
                let t = (need - (last[axis] - p0[axis]).abs()) / d.abs();
                sub.push([
                    last[0] + t * (q[0] - last[0]),
                    last[1] + t * (q[1] - last[1]),
                ]);
                break;
            }
            sub.push(q);
            j += 1;
        }
        let used = sub
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum::<f64>();
        // A cell's diagonal is √5 times its width; past that it wiggles.
        (used <= need * 2.5).then_some((sub, used))
    }

    /// A character a cell along `axis`, each in the cell the road is in
    /// there. A word keeps straight where the road keeps within one cell
    /// of its middle; letters must, and the words of a name step at
    /// most one cell from each other. Wide characters may step with the
    /// road one cell a character.
    fn run(
        &self,
        chars: &[char],
        widths: &[i32],
        start: (usize, [f64; 2]),
        axis: Axis,
    ) -> Option<(Glyphs, f64)> {
        let row = axis == Axis::Row;
        let (a, need) = if row {
            (0, f64::from(widths.iter().sum::<i32>()) * 2.0)
        } else {
            (1, widths.len() as f64 * 4.0)
        };
        let (sub, used) = self.ahead(start, a, need)?;
        let lo = sub[0][a].min(sub[sub.len() - 1][a]);
        let mut glyphs = Vec::with_capacity(widths.len());
        if row {
            let mut col = (lo / 2.0).round() as i32;
            for &w in widths {
                let y = cross(&sub, 0, f64::from(2 * col + w));
                glyphs.push((col, (y / 4.0).floor() as i32));
                col += w;
            }
        } else {
            let row0 = (lo / 4.0).round() as i32;
            for (k, &w) in widths.iter().enumerate() {
                let r = row0 + k as i32;
                let x = cross(&sub, 1, f64::from(4 * r + 2));
                glyphs.push((((x - f64::from(w)) / 2.0).round() as i32, r));
            }
        }
        let minor = |g: &(i32, i32)| if row { g.1 } else { g.0 };
        let set = |g: &mut (i32, i32), m: i32| *if row { &mut g.1 } else { &mut g.0 } = m;
        let steps: Vec<i32> = glyphs
            .windows(2)
            .map(|w| minor(&w[1]) - minor(&w[0]))
            .collect();
        if steps.iter().any(|d| d.abs() > 1) || (steps.contains(&1) && steps.contains(&-1)) {
            return None;
        }
        let all = 0..glyphs.len();
        let words = if straight(&glyphs, std::slice::from_ref(&all), minor) {
            vec![all]
        } else {
            split_words(chars)
        };
        let mut last: Option<i32> = None;
        for w in &words {
            let wide = widths[w.clone()].contains(&2);
            if straight(&glyphs, std::slice::from_ref(w), minor) {
                let m = minor(&glyphs[(w.start + w.end) / 2]);
                if !wide && last.is_some_and(|l| (m - l).abs() > 1) {
                    return None;
                }
                last = Some(m);
                for g in &mut glyphs[w.clone()] {
                    set(g, m);
                }
            } else if !wide {
                return None;
            }
        }
        // A space goes after its word.
        for k in 1..glyphs.len() {
            if chars[k] == ' ' {
                let m = minor(&glyphs[k - 1]);
                set(&mut glyphs[k], m);
            }
        }
        Some((glyphs, used))
    }

    /// A word a row, read down, each across the road where it crosses
    /// that row: for letters on a road too steep to run along.
    fn stack(
        &self,
        chars: &[char],
        widths: &[i32],
        start: (usize, [f64; 2]),
    ) -> Option<(Glyphs, f64)> {
        let words = split_words(chars);
        let (sub, used) = self.ahead(start, 1, words.len() as f64 * 4.0)?;
        let lo = sub[0][1].min(sub[sub.len() - 1][1]);
        let row0 = (lo / 4.0).round() as i32;
        let mut glyphs = vec![(0, 0); chars.len()];
        for (k, w) in words.iter().enumerate() {
            let r = row0 + k as i32;
            let x = cross(&sub, 1, f64::from(4 * r + 2));
            let wide: i32 = widths[w.clone()].iter().sum();
            let mut col = ((x - f64::from(wide)) / 2.0).round() as i32;
            // The word and the space after it.
            let end = if chars.get(w.end) == Some(&' ') {
                w.end + 1
            } else {
                w.end
            };
            for c in w.start..end {
                glyphs[c] = (col, r);
                col += widths[c];
            }
        }
        Some((glyphs, used))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Row,
    Column,
}

/// The characters of each word of `chars`, a hyphen ending its word.
fn split_words(chars: &[char]) -> Vec<std::ops::Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (k, &c) in chars.iter().enumerate() {
        match (c, start) {
            (' ', Some(a)) => {
                words.push(a..k);
                start = None;
            }
            ('-', Some(a)) => {
                words.push(a..k + 1);
                start = None;
            }
            (' ', None) => {}
            (_, None) => start = Some(k),
            _ => {}
        }
    }
    if let Some(a) = start {
        words.push(a..chars.len());
    }
    words
}

/// Whether the glyphs of every range in `words` keep within one of
/// the middle one's `minor` coordinate.
fn straight(
    glyphs: &[(i32, i32)],
    words: &[std::ops::Range<usize>],
    minor: impl Fn(&(i32, i32)) -> i32,
) -> bool {
    words.iter().all(|w| {
        let m = minor(&glyphs[(w.start + w.end) / 2]);
        glyphs[w.clone()].iter().all(|g| (minor(g) - m).abs() <= 1)
    })
}

/// The other coordinate of `sub`, a line one way along `axis`, where
/// its `axis` coordinate is `v` (held to its ends).
fn cross(sub: &[[f64; 2]], axis: usize, v: f64) -> f64 {
    let o = 1 - axis;
    let first = sub[0];
    let last = sub[sub.len() - 1];
    let (lo, hi) = if first[axis] <= last[axis] {
        (first, last)
    } else {
        (last, first)
    };
    if v <= lo[axis] {
        return lo[o];
    }
    if v >= hi[axis] {
        return hi[o];
    }
    for w in sub.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (min, max) = (a[axis].min(b[axis]), a[axis].max(b[axis]));
        if (min..=max).contains(&v) && max > min {
            let t = (v - a[axis]) / (b[axis] - a[axis]);
            return a[o] + t * (b[o] - a[o]);
        }
    }
    last[o]
}

/// How early a road of `class` is named: bigger roads from farther out.
pub(super) fn min_zoom(class: &str) -> f64 {
    match class {
        "motorway" | "trunk" | "primary" => 14.0,
        "secondary" | "tertiary" | "rail" | "transit" => 15.0,
        _ => 16.0,
    }
}

/// Bigger roads claim their place first.
pub(super) fn rank(class: &str) -> u8 {
    match class {
        "motorway" => 0,
        "trunk" => 1,
        "primary" => 2,
        "secondary" => 3,
        "tertiary" => 4,
        "minor" => 5,
        "service" => 6,
        "rail" | "transit" => 8,
        _ => 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(pts: &[(f64, f64)]) -> Vec<[f64; 2]> {
        pts.iter().map(|&(x, y)| [x, y]).collect()
    }

    /// Cells, rows counted twice, from the middle of `cell` to the
    /// nearest point of `pts`.
    fn off(pts: &[[f64; 2]], (col, row): (i32, i32), w: i32) -> f64 {
        let (x, y) = (f64::from(2 * col + w), f64::from(4 * row + 2));
        pts.windows(2)
            .map(|s| {
                let (a, b) = (s[0], s[1]);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let t = (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                ((x - a[0] - t * dx) / 2.0).hypot((y - a[1] - t * dy) / 2.0)
            })
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn a_name_on_a_level_road_is_one_row_on_the_road() {
        let pts = line(&[(0.0, 41.0), (200.0, 41.0)]);
        let (g, used) = Line::new(&pts).fit("Main Street", 10.0).unwrap();
        assert_eq!(g.len(), 11);
        assert!(g.iter().all(|&(_, r)| r == 10), "{g:?}");
        assert_eq!(g[0].0, 5);
        assert!(g.windows(2).all(|w| w[1].0 == w[0].0 + 1));
        assert!((used - 22.0).abs() < 1e-9, "{used}");
    }

    #[test]
    fn a_name_on_an_upright_road_is_one_column_read_down() {
        // Drawn upward: the name still reads top to bottom.
        let pts = line(&[(31.0, 200.0), (31.0, 0.0)]);
        let (g, _) = Line::new(&pts).fit("Elm", 20.0).unwrap();
        assert_eq!(g, vec![(15, 42), (15, 43), (15, 44)]);
    }

    #[test]
    fn a_name_on_a_slope_steps_along_the_road_and_reads_left_to_right() {
        for pts in [
            line(&[(0.0, 0.0), (300.0, 100.0)]),
            line(&[(300.0, 100.0), (0.0, 0.0)]),
            line(&[(0.0, 100.0), (300.0, 0.0)]),
        ] {
            let l = Line::new(&pts);
            let (g, _) = l.fit("Broadway", 60.0).unwrap();
            assert!(g.windows(2).all(|w| w[1].0 == w[0].0 + 1), "{g:?}");
            assert!(g.windows(2).all(|w| (w[1].1 - w[0].1).abs() <= 1), "{g:?}");
            // Within a row of the road.
            assert!(g.iter().all(|&c| off(&pts, c, 1) <= 2.0), "{g:?}");
        }
    }

    #[test]
    fn on_a_diagonal_kanji_step_and_letters_go_straight_or_not_at_all() {
        let gentle = line(&[(0.0, 0.0), (300.0, 60.0)]);
        let (g, _) = Line::new(&gentle).fit("Gentle Road", 100.0).unwrap();
        assert!(g.iter().all(|&(_, r)| r == g[0].1), "{g:?}");
        // One row down a column: a cell's diagonal.
        let steep = line(&[(0.0, 0.0), (200.0, 400.0)]);
        let (g, _) = Line::new(&steep).fit("中央通り", 100.0).unwrap();
        assert!(g.windows(2).all(|w| w[1].1 == w[0].1 + 1), "{g:?}");
        assert!(g.iter().all(|&c| off(&steep, c, 2) <= 1.0), "{g:?}");
        let (g, _) = Line::new(&steep).fit("Elm St", 100.0).unwrap();
        assert_eq!(g[0].1, g[2].1, "{g:?}");
        assert!(g[4].1 > g[2].1, "{g:?}");
    }

    #[test]
    fn on_a_diagonal_the_words_of_a_name_in_letters_stack_across_the_road() {
        let steep = line(&[(0.0, 0.0), (200.0, 400.0)]);
        let text = "Harumi-dori Avenue";
        let (g, _) = Line::new(&steep).fit(text, 100.0).unwrap();
        let (row, words) = (g[0].1, [0..7, 7..11, 12..18]);
        for (k, w) in words.into_iter().enumerate() {
            let word = &g[w.clone()];
            assert!(word.iter().all(|c| c.1 == row + k as i32), "{g:?}");
            assert!(word.windows(2).all(|p| p[1].0 == p[0].0 + 1), "{g:?}");
            // Across the road at its middle.
            assert!(off(&steep, word[word.len() / 2], 1) <= 1.0, "{g:?}");
        }
    }

    #[test]
    fn on_a_road_between_the_two_each_word_goes_straight_and_the_words_step() {
        let pts = line(&[(0.0, 0.0), (600.0, 240.0)]);
        let text = "West 42nd Street";
        let (g, _) = Line::new(&pts).fit(text, 100.0).unwrap();
        let rows: Vec<i32> = g.iter().map(|c| c.1).collect();
        for w in [0..4, 5..9, 10..16] {
            assert!(rows[w.clone()].iter().all(|&r| r == rows[w.start]), "{g:?}");
        }
        assert!(rows[0] < rows[5] && rows[5] < rows[10], "{g:?}");
        assert!(g.windows(2).all(|w| w[1].0 == w[0].0 + 1), "{g:?}");
        assert!(g.iter().all(|&c| off(&pts, c, 1) <= 2.0), "{g:?}");
    }

    #[test]
    fn wide_characters_take_two_columns() {
        let pts = line(&[(0.0, 2.0), (100.0, 2.0)]);
        let (g, _) = Line::new(&pts).fit("靖国通り", 0.0).unwrap();
        assert_eq!(g, vec![(0, 0), (2, 0), (4, 0), (6, 0)]);
        let pts = line(&[(4.0, 0.0), (4.0, 100.0)]);
        let (g, _) = Line::new(&pts).fit("靖国通り", 0.0).unwrap();
        assert_eq!(g, vec![(1, 0), (1, 1), (1, 2), (1, 3)]);
    }

    #[test]
    fn no_name_where_the_road_turns_back_or_ends_first_nor_a_blank_one() {
        let hairpin = line(&[(0.0, 0.0), (20.0, 0.0), (20.0, 4.0), (0.0, 4.0)]);
        assert!(Line::new(&hairpin).fit("Long Name Road", 0.0).is_none());
        let level = line(&[(0.0, 0.0), (100.0, 0.0)]);
        assert!(Line::new(&level).fit("  ", 0.0).is_none());
        let short = line(&[(0.0, 0.0), (10.0, 0.0)]);
        assert!(Line::new(&short).fit("Long Name Road", 0.0).is_none());
        let zigzag = line(&[
            (0.0, 0.0),
            (12.0, 12.0),
            (24.0, 0.0),
            (36.0, 12.0),
            (48.0, 0.0),
        ]);
        assert!(Line::new(&zigzag).fit("ジグザグの道", 0.0).is_none());
    }

    #[test]
    fn names_keep_clear_of_written_cells_and_of_their_own_name() {
        let mut cells = Cells::default();
        cells.clear(100, 30);
        let row = |r: i32, c: i32, n: i32| (c..c + n).map(|c| (c, r)).collect::<Glyphs>();
        assert!(cells.fits("Oak", &row(5, 10, 3)));
        cells.write("Oak", &row(5, 10, 3));
        // On it, or touching it.
        assert!(!cells.fits("Ash", &row(5, 11, 3)));
        assert!(!cells.fits("Ash", &row(6, 13, 3)));
        assert!(cells.fits("Ash", &row(7, 13, 3)));
        // A column between names on a row reads as a space: two keep apart.
        assert!(!cells.fits("Ash", &row(5, 14, 3)));
        assert!(cells.fits("Ash", &row(5, 15, 3)));
        // The same name close by, and far off.
        assert!(!cells.fits("Oak", &row(15, 30, 3)));
        assert!(cells.fits("Oak", &row(15, 60, 3)));
        // Off the canvas.
        assert!(!cells.fits("Ash", &row(29, 98, 3)));
    }
}
