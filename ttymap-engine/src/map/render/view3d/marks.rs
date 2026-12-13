//! Plugin points, labels and lines, projected through the camera and
//! drawn in front of everything else.

use unicode_width::UnicodeWidthChar;

use super::camera::{Camera, NEAR};
use super::layers::Layers;
use crate::geo::{self, LonLat};
use crate::map::render::frame::MapCell;
use crate::map::render::overlay::{UserMark, UserPolyline};

/// Ground length of the pieces a line is cut into, in camera distances,
/// so it can follow ground that is not flat.
const PIECE: f32 = 0.05;
const MAX_PIECES: usize = 64;
/// How far past the sides of the screen a line is kept before it is cut.
const SIDE_SLACK: f32 = 1.05;

/// The height of the ground, in meters above the ground at the map
/// center. Marks stand this high plus their own altitude.
pub trait GroundHeight {
    /// `east` and `north` are meters from the map center, not turned.
    fn height(&self, east: f32, north: f32) -> f32;
}

/// Where world coordinates land around the map center.
pub(super) struct Ground<'a> {
    pub(super) cam: &'a Camera,
    pub(super) height: &'a dyn GroundHeight,
    /// The map center in tile units at zoom `z`.
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) z: u32,
    pub(super) tile_m: f64,
}

impl Ground<'_> {
    /// Meters east and north of the center, taking the shorter way
    /// around the world from `near_east` (meters) when given.
    pub(super) fn place(&self, ll: LonLat, near_east: Option<f64>) -> Option<[f64; 2]> {
        let t = geo::ll2tile(ll.lon, ll.lat, self.z);
        if !(t.x.is_finite() && t.y.is_finite()) {
            return None;
        }
        let grid = f64::from(geo::tile_grid_size(self.z));
        let mut east = geo::shortest_modular_dx(t.x - self.cx, grid) * self.tile_m;
        if let Some(prev) = near_east {
            let round = grid * self.tile_m;
            east += ((prev - east) / round).round() * round;
        }
        Some([east, (self.cy - t.y) * self.tile_m])
    }

    /// Screen dots of a point `up` meters above the ground at the center,
    /// or `None` behind the camera or past the far end.
    fn screen(&self, east: f32, north: f32, up: f32) -> Option<(f32, f32)> {
        let cam = self.cam;
        let [x, y] = cam.turn(east, north);
        let depth = cam.depth(y, up);
        if depth < cam.dist * NEAR || depth > cam.dist * cam.far {
            return None;
        }
        Some(cam.screen(x, y, up, depth))
    }

    pub(super) fn line(&self, line: &UserPolyline, layers: &mut Layers) {
        let alt = |i: usize| line.alts.get(i).copied().unwrap_or(0.0);
        for (i, pair) in line.coords.windows(2).enumerate() {
            // Each segment from its own nearest copy of the world, so a
            // line around the world passes the center where it should.
            let Some(a) = self.place(pair[0], None) else {
                continue;
            };
            let Some(b) = self.place(pair[1], Some(a[0])) else {
                continue;
            };
            let a = [a[0] as f32, a[1] as f32, alt(i)];
            let b = [b[0] as f32, b[1] as f32, alt(i + 1)];
            self.segment(a, b, line.color, layers);
        }
    }

    /// Cut a segment to the part in front of the camera and on screen,
    /// then draw it in pieces that follow the ground.
    fn segment(&self, a: [f32; 3], b: [f32; 3], color: u8, layers: &mut Layers) {
        let cam = self.cam;
        let ([ax, ay], [bx, by]) = (cam.turn(a[0], a[1]), cam.turn(b[0], b[1]));
        let (da, db) = (cam.depth(ay, a[2]), cam.depth(by, b[2]));
        let side = SIDE_SLACK * cam.w / 2.0 / cam.f;
        let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
        // Each bound keeps where `va + (vb - va) * t >= 0`.
        for (va, vb) in [
            (da - cam.dist * NEAR, db - cam.dist * NEAR),
            (cam.dist * cam.far - da, cam.dist * cam.far - db),
            (da * side - ax, db * side - bx),
            (da * side + ax, db * side + bx),
        ] {
            if va < 0.0 && vb < 0.0 {
                return;
            }
            if va < 0.0 {
                t0 = t0.max(va / (va - vb));
            } else if vb < 0.0 {
                t1 = t1.min(va / (va - vb));
            }
        }
        if t0.is_nan() || t1.is_nan() || t0 >= t1 {
            return;
        }
        let length = (b[0] - a[0]).hypot(b[1] - a[1]) * (t1 - t0);
        let pieces = ((length / (cam.dist * PIECE)).ceil() as usize).clamp(1, MAX_PIECES);
        let mut last = None;
        for s in 0..=pieces {
            let t = t0 + (t1 - t0) * s as f32 / pieces as f32;
            let p = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
            let up = p[2] + self.height.height(p[0], p[1]);
            let here = self.screen(p[0], p[1], up);
            if let (Some(from), Some(to)) = (last, here) {
                layers.mark_line(from, to, color);
            }
            last = here;
        }
    }

    /// Screen dots of a point `alt` meters above the ground, or `None`
    /// behind the camera, past the far end or off screen.
    pub(super) fn at(&self, ll: LonLat, alt: f32) -> Option<(f32, f32)> {
        let [east, north] = self.place(ll, None)?;
        let (east, north) = (east as f32, north as f32);
        let up = alt + self.height.height(east, north);
        let (x, y) = self.screen(east, north, up)?;
        (x >= 0.0 && y >= 0.0 && x < self.cam.w && y < self.cam.h).then_some((x, y))
    }

    /// Write a mark's text at its projected cell, cut at the right edge.
    pub(super) fn mark(&self, mark: &UserMark, cells: &mut [MapCell], cols: usize, bg: u8) {
        let Some((x, y)) = self.at(mark.at, mark.alt) else {
            return;
        };
        let row = (y / 4.0) as usize;
        let mut col = (x / 2.0) as usize + usize::from(mark.skip);
        for ch in mark.text.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if col + w > cols {
                break;
            }
            let i = row * cols + col;
            cells[i] = MapCell {
                ch,
                fg: mark.color,
                bg,
            };
            if w == 2 {
                cells[i + 1] = MapCell { ch: ' ', fg: 0, bg };
            }
            col += w;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::camera::{tile_meters, tile_zoom};
    use super::*;
    use crate::map::{View3d, Viewport};

    const W: usize = 200;
    const H: usize = 120;
    const COLS: usize = W / 2;
    const CENTER: LonLat = LonLat {
        lon: 139.6917,
        lat: 35.6896,
    };
    /// Degrees of latitude per meter, near enough.
    const DEG_PER_M: f64 = 1.0 / 111_000.0;

    struct Flat;

    impl GroundHeight for Flat {
        fn height(&self, _east: f32, _north: f32) -> f32 {
            0.0
        }
    }

    fn with_ground<T>(f: impl FnOnce(&Ground) -> T) -> T {
        let vp = Viewport {
            center: CENTER,
            zoom: 15.5,
            width: W,
            height: H,
            heading: 0.0,
            view3d: None,
        };
        let z = tile_zoom(vp.zoom, W);
        let cam = Camera::new(
            &vp,
            View3d {
                heading: 0.0,
                pitch: 35.0,
            },
            W,
            H,
            z,
        );
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        f(&Ground {
            cam: &cam,
            height: &Flat,
            cx: c.x,
            cy: c.y,
            z,
            tile_m: tile_meters(&vp, z),
        })
    }

    fn north(m: f64) -> LonLat {
        LonLat {
            lon: CENTER.lon,
            lat: CENTER.lat + m * DEG_PER_M,
        }
    }

    fn blank() -> Vec<MapCell> {
        vec![
            MapCell {
                ch: '\u{2800}',
                fg: 0,
                bg: 0,
            };
            COLS * (H / 4)
        ]
    }

    fn mark(at: LonLat, alt: f32, text: &str) -> UserMark {
        UserMark {
            at,
            alt,
            text: text.to_string(),
            color: 201,
            skip: 0,
        }
    }

    /// The cell `X` lands on, as (col, row).
    fn spot(at: LonLat, alt: f32) -> Option<(usize, usize)> {
        let mut cells = blank();
        with_ground(|g| g.mark(&mark(at, alt, "X"), &mut cells, COLS, 0));
        let i = cells.iter().position(|c| c.ch == 'X')?;
        Some((i % COLS, i / COLS))
    }

    /// Cells a line colors.
    fn line_cells(coords: Vec<LonLat>, alts: Vec<f32>) -> usize {
        let mut layers = Layers::default();
        layers.reset(W, H);
        let line = UserPolyline {
            coords,
            color: 201,
            alts,
        };
        with_ground(|g| g.line(&line, &mut layers));
        layers.cells(0).iter().filter(|c| c.fg == 201).count()
    }

    #[test]
    fn the_center_lands_where_the_camera_looks() {
        let cy = with_ground(|g| g.cam.cy);
        assert_eq!(spot(CENTER, 0.0), Some((COLS / 2, (cy / 4.0) as usize)));
    }

    #[test]
    fn altitude_raises_a_mark() {
        let (col, row) = spot(CENTER, 0.0).unwrap();
        let (high_col, high_row) = spot(CENTER, 300.0).unwrap();
        assert_eq!(high_col, col);
        assert!(high_row + 5 < row, "{high_row} vs {row}");
    }

    #[test]
    fn marks_behind_the_camera_or_off_the_side_are_dropped() {
        let behind = with_ground(|g| -2.0 * g.cam.dist / g.cam.cos_p);
        assert_eq!(spot(north(f64::from(behind)), 0.0), None);
        let side = LonLat {
            lon: CENTER.lon + 0.2,
            lat: CENTER.lat,
        };
        assert_eq!(spot(side, 0.0), None);
        assert!(spot(north(200.0), 0.0).is_some());
    }

    #[test]
    fn text_is_cut_at_the_right_edge() {
        let mut cells = blank();
        let (col, row) = spot(CENTER, 0.0).unwrap();
        let mut m = mark(
            CENTER,
            0.0,
            "東京東京東京東京東京東京東京東京東京東京東京東京東京東京",
        );
        m.skip = 1;
        with_ground(|g| g.mark(&m, &mut cells, COLS, 0));
        let line = &cells[row * COLS..(row + 1) * COLS];
        assert_eq!(line[col + 1].ch, '東');
        assert_ne!(line[COLS - 1].ch, '東', "half a character off the edge");
        assert_eq!(line[..=col].iter().filter(|c| c.fg == 201).count(), 0);
    }

    #[test]
    fn a_line_crossing_the_camera_keeps_its_front_part() {
        let behind = with_ground(|g| -2.0 * g.cam.dist / g.cam.cos_p);
        let whole = line_cells(vec![north(f64::from(behind)), north(300.0)], Vec::new());
        let front = line_cells(vec![CENTER, north(300.0)], Vec::new());
        assert!(front > 0);
        assert!(whole >= front, "{whole} vs {front}");
        let back = north(f64::from(behind) * 2.0);
        assert_eq!(
            line_cells(vec![back, north(f64::from(behind))], Vec::new()),
            0
        );
    }

    #[test]
    fn a_raised_line_is_drawn_higher() {
        let row_of = |alts: Vec<f32>| {
            let mut layers = Layers::default();
            layers.reset(W, H);
            let line = UserPolyline {
                coords: vec![
                    LonLat {
                        lon: CENTER.lon - 0.001,
                        lat: CENTER.lat,
                    },
                    LonLat {
                        lon: CENTER.lon + 0.001,
                        lat: CENTER.lat,
                    },
                ],
                color: 201,
                alts,
            };
            with_ground(|g| g.line(&line, &mut layers));
            let cells = layers.cells(0);
            cells.iter().position(|c| c.fg == 201).unwrap() / COLS
        };
        assert!(row_of(vec![300.0, 300.0]) + 5 < row_of(Vec::new()));
    }

    #[test]
    fn a_line_around_the_world_does_not_jump() {
        let around = (0..=72)
            .map(|i| LonLat {
                lon: -180.0 + f64::from(i) * 5.0,
                lat: CENTER.lat,
            })
            .collect();
        let short = vec![
            LonLat {
                lon: CENTER.lon - 0.01,
                lat: CENTER.lat,
            },
            LonLat {
                lon: CENTER.lon + 0.01,
                lat: CENTER.lat,
            },
        ];
        assert_eq!(
            line_cells(around, Vec::new()),
            line_cells(short, Vec::new())
        );
    }
}
