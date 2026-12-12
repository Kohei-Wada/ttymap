//! Dot-resolution buffers for the 3D view: faces filled with a depth test,
//! lines drawn over them, and both turned into braille cells.

use super::look::BAYER;
use crate::map::render::braille::BRAILLE_MAP;
use crate::map::render::frame::MapCell;

/// Face id of ground drawn as scattered dots.
pub(super) const STIPPLE: u32 = u32::MAX;

/// A screen-space line; `.2` of each end is its inverse depth.
pub(super) struct Edge {
    pub(super) a: (f32, f32, f32),
    pub(super) b: (f32, f32, f32),
    pub(super) color: u8,
    pub(super) id: u32,
}

#[derive(Default)]
pub(super) struct Layers {
    w: usize,
    h: usize,
    face: Vec<u8>,
    line: Vec<u8>,
    /// Plugin lines, in front of everything.
    over: Vec<u8>,
    /// Dither density of the face in eighths.
    dens: Vec<u8>,
    /// Inverse depth of the face, 0 for the ground.
    near: Vec<f32>,
    id: Vec<u32>,
    rows: Vec<Vec<f32>>,
    /// Rows above the end of the ground.
    pub(super) sky: usize,
}

impl Layers {
    pub(super) fn reset(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        for buf in [
            &mut self.face,
            &mut self.line,
            &mut self.over,
            &mut self.dens,
        ] {
            buf.clear();
            buf.resize(w * h, 0);
        }
        self.near.clear();
        self.near.resize(w * h, 0.0);
        self.id.clear();
        self.id.resize(w * h, 0);
        self.rows.resize_with(h, Vec::new);
        self.sky = 0;
    }

    /// Fill rings by the even-odd rule. `plane` gives the inverse depth
    /// as `a*x + b*y + c`; `None` paints on the ground.
    pub(super) fn fill(
        &mut self,
        rings: &[Vec<(f32, f32)>],
        plane: Option<[f32; 3]>,
        color: u8,
        dens: u8,
        id: u32,
    ) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in rings.iter().flatten() {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        // Most far faces fall between dot centers.
        if (x0 - 0.5).ceil() >= (x1 - 0.5).ceil() || (y0 - 0.5).ceil() >= (y1 - 0.5).ceil() {
            return;
        }
        let (mut top, mut bottom) = (self.h, 0);
        for ring in rings {
            let Some(&last) = ring.last() else {
                continue;
            };
            let mut prev = last;
            for &(x1, y1) in ring {
                let (x0, y0) = std::mem::replace(&mut prev, (x1, y1));
                let r0 = (y0.min(y1) - 0.5).ceil().max(0.0) as usize;
                let r1 = ((y0.max(y1) - 0.5).ceil().max(0.0) as usize).min(self.h);
                if r0 >= r1 {
                    continue;
                }
                let slope = (x1 - x0) / (y1 - y0);
                for (r, xs) in self.rows[r0..r1].iter_mut().enumerate() {
                    xs.push(x0 + ((r0 + r) as f32 + 0.5 - y0) * slope);
                }
                top = top.min(r0);
                bottom = bottom.max(r1);
            }
        }
        for r in top..bottom {
            let mut xs = std::mem::take(&mut self.rows[r]);
            xs.sort_unstable_by(f32::total_cmp);
            for &[left, right] in xs.as_chunks::<2>().0 {
                let x0 = (left - 0.5).ceil().max(0.0) as usize;
                let x1 = ((right - 0.5).ceil().max(0.0) as usize).min(self.w);
                if x0 >= x1 {
                    continue;
                }
                let (i0, i1) = (r * self.w + x0, r * self.w + x1);
                let Some([a, b, c]) = plane else {
                    if r < self.sky {
                        continue;
                    }
                    if id == STIPPLE {
                        let step = [2, 0, 4, 0][r % 4];
                        for x in (x0..x1).filter(|x| step > 0 && (x + step / 2) % 4 == 0) {
                            self.line[r * self.w + x] = color;
                        }
                        continue;
                    }
                    self.face[i0..i1].fill(color);
                    self.line[i0..i1].fill(0);
                    self.dens[i0..i1].fill(dens);
                    continue;
                };
                let mut near = a * (x0 as f32 + 0.5) + b * (r as f32 + 0.5) + c;
                for i in i0..i1 {
                    if near > self.near[i] {
                        self.near[i] = near;
                        self.face[i] = color;
                        self.line[i] = 0;
                        self.dens[i] = dens;
                        self.id[i] = id;
                    }
                    near += a;
                }
            }
            xs.clear();
            self.rows[r] = xs;
        }
    }

    /// Fill the dots inside a screen box at one inverse depth.
    pub(super) fn block(&mut self, a: (f32, f32), b: (f32, f32), near: f32, color: u8, id: u32) {
        let x0 = (a.0 - 0.5).ceil().max(0.0) as usize;
        let x1 = ((b.0 - 0.5).ceil().max(0.0) as usize).min(self.w);
        let y0 = (a.1 - 0.5).ceil().max(0.0) as usize;
        let y1 = ((b.1 - 0.5).ceil().max(0.0) as usize).min(self.h);
        for r in y0..y1 {
            for i in r * self.w + x0..r * self.w + x1 {
                if near > self.near[i] {
                    self.near[i] = near;
                    self.face[i] = color;
                    self.line[i] = 0;
                    self.dens[i] = 0;
                    self.id[i] = id;
                }
            }
        }
    }

    /// Calls `dot` with the index and the line parameter of each dot from
    /// `a` to `b` that is on the canvas.
    fn walk(&self, a: (f32, f32), b: (f32, f32), mut dot: impl FnMut(usize, f32)) {
        if self.w == 0 || self.h == 0 {
            return;
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
        for (d, lo, hi) in [
            (dx, -a.0, self.w as f32 - 0.01 - a.0),
            (dy, -a.1, self.h as f32 - 0.01 - a.1),
        ] {
            if d == 0.0 {
                if lo > 0.0 || hi < 0.0 {
                    return;
                }
                continue;
            }
            let (u, v) = (lo / d, hi / d);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
        }
        if t0.is_nan() || t1.is_nan() || t0 > t1 {
            return;
        }
        let steps = ((dx.abs().max(dy.abs()) * (t1 - t0)).ceil() as usize).clamp(1, 4096);
        for s in 0..=steps {
            let t = t0 + (t1 - t0) * s as f32 / steps as f32;
            let x = ((a.0 + dx * t).max(0.0) as usize).min(self.w - 1);
            let y = ((a.1 + dy * t).max(0.0) as usize).min(self.h - 1);
            dot(y * self.w + x, t);
        }
    }

    /// A line on the ground, under every face.
    pub(super) fn ground_line(&mut self, a: (f32, f32), b: (f32, f32), color: u8) {
        let mut line = std::mem::take(&mut self.line);
        let sky = self.sky * self.w;
        self.walk(a, b, |i, _| {
            if i >= sky {
                line[i] = color;
            }
        });
        self.line = line;
    }

    /// A line hidden where a nearer face covers it, except on its own face.
    pub(super) fn edge(&mut self, e: &Edge) {
        let mut line = std::mem::take(&mut self.line);
        self.walk((e.a.0, e.a.1), (e.b.0, e.b.1), |i, t| {
            let near = e.a.2 + (e.b.2 - e.a.2) * t;
            // Slack, so an edge on the boundary of a face does not flicker.
            if self.id[i] == e.id || near * 1.002 > self.near[i] {
                line[i] = e.color;
            }
        });
        self.line = line;
    }

    /// A plugin line, in front of everything.
    pub(super) fn mark_line(&mut self, a: (f32, f32), b: (f32, f32), color: u8) {
        let mut over = std::mem::take(&mut self.over);
        self.walk(a, b, |i, _| over[i] = color);
        self.over = over;
    }

    /// Lines, and the faces' dither under them, as braille cells.
    pub(super) fn cells(&self, bg: u8) -> Vec<MapCell> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        let mut out = Vec::with_capacity(cols * rows);
        for row in 0..rows {
            for col in 0..cols {
                let (mut bits, mut fill) = (0u8, 0u8);
                let mut built = 0;
                let mut lines = [0; 8];
                let mut faces = [0; 8];
                let (mut marked, mut marks) = (0u8, [0; 8]);
                for y in 0..4 {
                    for x in 0..2 {
                        let i = (row * 4 + y) * self.w + col * 2 + x;
                        built += usize::from(self.id[i] != 0);
                        if self.over[i] != 0 {
                            marked |= BRAILLE_MAP[y][x];
                            marks[y * 2 + x] = self.over[i];
                        }
                        if self.line[i] != 0 {
                            bits |= BRAILLE_MAP[y][x];
                            lines[y * 2 + x] = self.line[i];
                        } else if self.dens[i] > BAYER[y][x] {
                            fill |= BRAILLE_MAP[y][x];
                            faces[y * 2 + x] = self.face[i];
                        }
                    }
                }
                // Edges too close to tell apart would fill the cell.
                if built >= 4 && bits.count_ones() >= 6 {
                    bits &= 0x47;
                }
                let fg = match common(&marks).or_else(|| common(&lines)) {
                    Some(c) => c,
                    None => common(&faces).unwrap_or(0),
                };
                out.push(MapCell {
                    ch: char::from_u32(0x2800 + (bits | fill | marked) as u32).unwrap_or(' '),
                    fg,
                    bg,
                });
            }
        }
        out
    }
}

/// The most common color other than 0.
fn common(colors: &[u8; 8]) -> Option<u8> {
    let mut best = None;
    let mut most = 0;
    for &c in colors {
        if c == 0 {
            continue;
        }
        let n = colors.iter().filter(|&&o| o == c).count();
        if n > most {
            most = n;
            best = Some(c);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLANK: char = '\u{2800}';

    fn layers(w: usize, h: usize) -> Layers {
        let mut l = Layers::default();
        l.reset(w, h);
        l
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec<(f32, f32)>> {
        vec![vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]]
    }

    /// A flat plane at inverse depth `near`.
    fn flat(near: f32) -> Option<[f32; 3]> {
        Some([0.0, 0.0, near])
    }

    fn horizontal(y: f32, near: f32, id: u32) -> Edge {
        Edge {
            a: (0.0, y, near),
            b: (39.9, y, near),
            color: 250,
            id,
        }
    }

    fn row(cells: &[MapCell], r: usize) -> &[MapCell] {
        &cells[r * 20..(r + 1) * 20]
    }

    #[test]
    fn a_near_face_hides_a_far_line() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), 61, 0, 1);
        l.edge(&horizontal(9.5, 0.5, 2));
        let cells = l.cells(0);
        let r = row(&cells, 2);
        assert!(r[4..12].iter().all(|c| c.ch == BLANK), "covered span");
        assert!(r[..4].iter().all(|c| c.ch != BLANK), "left of the face");
        assert!(r[12..].iter().all(|c| c.ch != BLANK), "right of the face");
    }

    #[test]
    fn a_line_nearer_than_the_face_shows() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), 61, 0, 1);
        l.edge(&horizontal(9.5, 2.0, 2));
        let cells = l.cells(0);
        assert!(row(&cells, 2).iter().all(|c| c.ch != BLANK && c.fg == 250));
    }

    #[test]
    fn a_face_shows_its_own_edges() {
        let mut l = layers(40, 20);
        l.fill(&rect(8.0, 0.0, 24.0, 20.0), flat(1.0), 61, 0, 7);
        l.edge(&horizontal(9.5, 0.5, 7));
        let cells = l.cells(0);
        assert!(row(&cells, 2)[4..12].iter().all(|c| c.ch != BLANK));
    }

    #[test]
    fn density_eight_sets_every_dot_and_zero_none() {
        let mut l = layers(40, 20);
        l.fill(&rect(0.0, 0.0, 20.0, 20.0), flat(1.0), 61, 8, 1);
        l.fill(&rect(20.0, 0.0, 40.0, 20.0), flat(1.0), 67, 0, 2);
        let cells = l.cells(0);
        for r in 0..5 {
            for c in row(&cells, r)[..10].iter() {
                assert_eq!((c.ch, c.fg, c.bg), ('\u{28ff}', 61, 0));
            }
            assert!(row(&cells, r)[10..].iter().all(|c| c.ch == BLANK));
        }
    }

    #[test]
    fn cells_cover_the_canvas_in_braille() {
        let cells = layers(40, 20).cells(0);
        assert_eq!(cells.len(), 20 * 5);
        assert!(
            cells
                .iter()
                .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c.ch) && c.bg == 0)
        );
    }

    #[test]
    fn rings_off_the_canvas_do_not_panic() {
        let mut l = layers(40, 20);
        let ring = vec![vec![
            (-30.0, -10.0),
            (90.0, 5.0),
            (50.0, 70.0),
            (-5.0, 25.0),
        ]];
        l.fill(&ring, flat(1.0), 61, 4, 1);
        l.fill(&ring, None, 31, 2, 0);
        l.fill(&ring, None, 71, 0, STIPPLE);
        l.edge(&Edge {
            a: (-50.0, -50.0, 1.0),
            b: (100.0, 80.0, 1.0),
            color: 250,
            id: 3,
        });
        l.ground_line((-10.0, 30.0), (60.0, -4.0), 215);
        assert_eq!(l.cells(0).len(), 100);
    }

    #[test]
    fn an_empty_canvas_does_not_panic() {
        let mut l = layers(0, 0);
        l.fill(&rect(-1.0, -1.0, 3.0, 3.0), flat(1.0), 61, 4, 1);
        l.edge(&horizontal(1.0, 1.0, 2));
        l.ground_line((0.0, 0.0), (5.0, 5.0), 215);
        assert!(l.cells(0).is_empty());
    }
}
