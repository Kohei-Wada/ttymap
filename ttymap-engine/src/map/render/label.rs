use rstar::{AABB, RTree, RTreeObject};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone)]
struct LabelEntry {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl RTreeObject for LabelEntry {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners([self.min_x, self.min_y], [self.max_x, self.max_y])
    }
}

pub struct LabelBuffer {
    tree: RTree<LabelEntry>,
    default_margin: f64,
}

impl LabelBuffer {
    pub fn new() -> Self {
        LabelBuffer {
            tree: RTree::new(),
            default_margin: 5.0,
        }
    }

    pub fn clear(&mut self) {
        self.tree = RTree::new();
    }

    pub fn write_if_possible(&mut self, text: &str, x: f64, y: f64, margin: Option<f64>) -> bool {
        if self.has_space(text, x, y, margin) {
            let entry = Self::calculate_area(text, x, y, margin.unwrap_or(self.default_margin));
            self.tree.insert(entry);
            true
        } else {
            false
        }
    }

    /// Whether nothing holds any of the box `x0..x1` by `y0..y1` (dots).
    pub fn free(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> bool {
        self.tree
            .locate_in_envelope_intersecting(AABB::from_corners([x0, y0], [x1, y1]))
            .next()
            .is_none()
    }

    /// Take the box `x0..x1` by `y0..y1` (dots) if nothing holds it yet.
    pub fn claim(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) -> bool {
        let entry = LabelEntry {
            min_x: x0,
            min_y: y0,
            max_x: x1,
            max_y: y1,
        };
        if self
            .tree
            .locate_in_envelope_intersecting(entry.envelope())
            .next()
            .is_some()
        {
            return false;
        }
        self.tree.insert(entry);
        true
    }

    fn has_space(&self, text: &str, x: f64, y: f64, margin: Option<f64>) -> bool {
        let area = Self::calculate_area(text, x, y, margin.unwrap_or(self.default_margin));
        let envelope = area.envelope();
        self.tree
            .locate_in_envelope_intersecting(envelope)
            .next()
            .is_none()
    }

    fn calculate_area(text: &str, x: f64, y: f64, margin: f64) -> LabelEntry {
        LabelEntry {
            min_x: x - margin,
            min_y: y - margin / 2.0,
            max_x: x + margin + text.width() as f64,
            max_y: y + margin / 2.0,
        }
    }
}

/// How street names are placed (spike switch `TTYMAP_ROAD_NAMES`):
/// `old` at the line's first point, `level` only where the street runs
/// level under the whole name, `follow` through the cells the street
/// crosses, one character after another, at any slope.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RoadNames {
    Old,
    Level,
    Follow,
}

pub fn road_names() -> RoadNames {
    static MODE: std::sync::OnceLock<RoadNames> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("TTYMAP_ROAD_NAMES").as_deref() {
        Ok("old") => RoadNames::Old,
        Ok("level") => RoadNames::Level,
        _ => RoadNames::Follow,
    })
}

/// Pieces of a name on screen: column, row, text.
pub type Pieces = Vec<(usize, usize, String)>;

/// What `follow` writes as one piece: a word of narrow characters, or
/// one wide character.
fn units(text: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<(String, usize)>| {
        if !word.is_empty() {
            out.push((std::mem::take(word), 0));
        }
    };
    for ch in text.chars() {
        match unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) {
            0 => {}
            _ if ch.is_whitespace() => flush(&mut word, &mut out),
            2 => {
                flush(&mut word, &mut out);
                out.push((ch.to_string(), 2));
            }
            _ => word.push(ch),
        }
    }
    flush(&mut word, &mut out);
    for u in &mut out {
        u.1 = unicode_width::UnicodeWidthStr::width(u.0.as_str());
    }
    out
}

/// The pieces (column, row, text) that write `text` along the densified
/// line `d` from its `i`th point: each word, or each wide character, in
/// the first cell the line reaches past the piece before, so a level
/// street reads as a line of text and a steep one as a stair. `None`
/// where it runs off the `cols` by `rows` screen or wanders.
pub fn follow(d: &[[f64; 4]], i: usize, text: &str, cols: usize, rows: usize) -> Option<Pieces> {
    let mut out: Vec<(usize, usize, String)> = Vec::new();
    let mut j = i;
    let mut last: Option<(usize, usize, usize)> = None;
    for (unit, w) in units(text) {
        // A space between words on one row.
        let gap = usize::from(w != 2 || last.is_some_and(|l| l.2 != 2));
        let start = j;
        loop {
            let [x, y, ..] = *d.get(j)?;
            if x < 0.0 || y < 0.0 {
                return None;
            }
            let (col, row) = ((x / 2.0) as usize, (y / 4.0) as usize);
            if col + w > cols || row >= rows {
                return None;
            }
            let free = match last {
                None => true,
                Some((_, lr, _)) if row < lr => return None,
                Some((lc, lr, lw)) => row > lr || col >= lc + lw + gap,
            };
            if free {
                out.push((col, row, unit));
                last = Some((col, row, w));
                break;
            }
            j += 1;
            if j - start > 8 * w.max(2) {
                return None;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The points of a screen polyline (dots; `[x, y, ..]` with anything
/// after carried along) at most one dot apart.
pub fn densify(line: &[[f64; 4]]) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    for pair in line.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let n = ((b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil() as usize).clamp(1, 4096);
        for k in 0..n {
            let t = k as f64 / n as f64;
            out.push(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t));
        }
    }
    out.extend(line.last().copied());
    out
}

/// Whether the densified line `d` runs along axis `ax` (0 across, 1 down)
/// for `half` dots both ways from its `i`th point, straying at most
/// `stray` dots off it the other way.
pub fn runs_along(d: &[[f64; 4]], i: usize, ax: usize, half: f64, stray: f64) -> bool {
    let other = 1 - ax;
    let limit = (half * 1.8) as usize + 2;
    let side = |step: isize| {
        let mut j = i as isize;
        loop {
            if (d[j as usize][ax] - d[i][ax]).abs() >= half {
                return true;
            }
            j += step;
            if j < 0 || j as usize >= d.len() || j.abs_diff(i as isize) > limit {
                return false;
            }
            if (d[j as usize][other] - d[i][other]).abs() > stray {
                return false;
            }
        }
    };
    side(-1) && side(1)
}

impl Default for LabelBuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_label_buffer() {
        let buf = LabelBuffer::new();
        assert_eq!(buf.default_margin, 5.0);
    }

    #[test]
    fn test_first_label_always_fits() {
        let mut buf = LabelBuffer::new();
        let result = buf.write_if_possible("Hello", 0.0, 0.0, None);
        assert!(result);
    }

    #[test]
    fn test_overlapping_labels_rejected() {
        let mut buf = LabelBuffer::new();
        let first = buf.write_if_possible("Hello", 10.0, 10.0, None);
        let second = buf.write_if_possible("Hello", 10.0, 10.0, None);
        assert!(first);
        assert!(!second);
    }

    #[test]
    fn test_distant_labels_both_fit() {
        let mut buf = LabelBuffer::new();
        let first = buf.write_if_possible("Hi", 0.0, 0.0, None);
        let second = buf.write_if_possible("Hi", 1000.0, 1000.0, None);
        assert!(first);
        assert!(second);
    }

    #[test]
    fn test_clear_allows_reuse() {
        let mut buf = LabelBuffer::new();
        buf.write_if_possible("Hello", 10.0, 10.0, None);
        buf.clear();
        let result = buf.write_if_possible("Hello", 10.0, 10.0, None);
        assert!(result);
    }

    // Regression tests for issue #104: label width must use terminal
    // cell width, not UTF-8 byte length. Bytes-as-width over-reserves
    // for non-ASCII (Cyrillic 2 bytes / 1 cell, CJK 3 bytes / 2 cells)
    // and silently drops legitimate neighbouring labels.

    #[test]
    fn cyrillic_label_uses_display_width_not_bytes() {
        // "Москва" → 6 cells (display) vs 12 bytes. Margin = 5.
        // Bytes path reserves x ∈ [-5, 17]. Display path: [-5, 11].
        // A 1-cell "X" at x = 18 → [13, 24]: collides under bytes (13 < 17),
        // fits under display width (13 > 11).
        let mut buf = LabelBuffer::new();
        assert!(buf.write_if_possible("Москва", 0.0, 0.0, None));
        assert!(
            buf.write_if_possible("X", 18.0, 0.0, None),
            "non-ASCII labels must reserve display width, not UTF-8 byte length"
        );
    }

    #[test]
    fn cjk_label_uses_terminal_cell_width() {
        // "東京都" → 6 cells (3 chars × 2) vs 9 bytes. Margin = 5.
        // Bytes: [-5, 14]. Display: [-5, 11]. "X" at x = 17 → [12, 23]:
        // collides under bytes (12 < 14), fits under display (12 > 11).
        let mut buf = LabelBuffer::new();
        assert!(buf.write_if_possible("東京都", 0.0, 0.0, None));
        assert!(
            buf.write_if_possible("X", 17.0, 0.0, None),
            "CJK labels must reserve double-width per char, not UTF-8 bytes"
        );
    }
}
