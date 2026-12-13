//! Screen positions of a 3D frame to the ground and back, with the
//! camera and terrain the frame's plugin marks were drawn with.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::camera::{Camera, NEAR, tile_meters, tile_zoom};
use super::marks::{Ground, GroundHeight};
use super::terrain::{self, Grid};
use crate::geo::{self, LonLat};
use crate::map::tile::TileKey;
use crate::map::{View3d, Viewport};

/// Steps a ray takes across the near ground before the crossing is
/// narrowed down.
const STEPS: usize = 256;
const BISECT: usize = 20;

/// What a 3D frame was drawn on besides its view: its size in dots,
/// where its near ground ends, and the terrain under plugin marks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relief {
    pub(super) width: usize,
    pub(super) height: usize,
    /// Where the near ground ends, in camera distances.
    pub(super) far: f32,
    /// Elevation the camera turns around.
    pub(super) pivot: f32,
    /// Grids of the near tiles at the frame's tile zoom, by wrapped
    /// `(x, y)`, sorted; empty on flat ground.
    pub(super) grids: Vec<((i32, i32), Arc<Grid>)>,
}

impl Relief {
    /// Flat ground under a frame `width` by `height` dots whose near
    /// ground ends `far` camera distances away.
    pub fn new(width: usize, height: usize, far: f32, pivot: f32) -> Self {
        Relief {
            width,
            height,
            far,
            pivot,
            grids: Vec::new(),
        }
    }

    pub(super) fn add(&mut self, key: &TileKey, grid: &Arc<Grid>) {
        let k = (key.x, key.y);
        if let Err(i) = self.grids.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.grids.insert(i, (k, grid.clone()));
        }
    }

    fn grid(&self, x: i32, y: i32) -> Option<&Grid> {
        let i = self
            .grids
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        Some(&self.grids[i].1)
    }
}

/// The terrain of a [`Relief`] around the map center: flat where a grid
/// is missing, like the ground drawn there.
pub(super) struct ReliefHeight<'a> {
    pub(super) relief: &'a Relief,
    /// The map center in tile units at zoom `z`.
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) z: u32,
    pub(super) tile_m: f64,
}

impl GroundHeight for ReliefHeight<'_> {
    fn height(&self, east: f32, north: f32) -> f32 {
        if self.relief.grids.is_empty() {
            return 0.0;
        }
        let x = self.cx + f64::from(east) / self.tile_m;
        let y = self.cy - f64::from(north) / self.tile_m;
        let (tx, ty) = (x.floor(), y.floor());
        let size = geo::tile_grid_size(self.z);
        if !(tx.is_finite() && (0.0..f64::from(size)).contains(&ty)) {
            return 0.0;
        }
        let grid = self.relief.grid((tx as i32).rem_euclid(size), ty as i32);
        terrain::lift(grid, self.relief.pivot, [(x - tx) as f32, (y - ty) as f32])
    }
}

/// Maps a 3D frame's screen, in braille dots, to the ground and back.
pub struct Lens {
    cam: Camera,
    cx: f64,
    cy: f64,
    z: u32,
    tile_m: f64,
    relief: Arc<Relief>,
}

impl Lens {
    /// The lens of a frame drawn at `center` and `zoom` from `view`.
    pub fn new(center: LonLat, zoom: f64, view: View3d, relief: Arc<Relief>) -> Self {
        let (width, height) = (relief.width, relief.height);
        let vp = Viewport {
            center,
            zoom,
            width,
            height,
            heading: view.heading,
            view3d: Some(view),
        };
        let z = tile_zoom(zoom, width);
        let mut cam = Camera::new(&vp, view, width, height, z);
        cam.far = relief.far;
        let c = geo::ll2tile(center.lon, center.lat, z);
        Lens {
            cam,
            cx: c.x,
            cy: c.y,
            z,
            tile_m: tile_meters(&vp, z),
            relief,
        }
    }

    fn with_ground<T>(&self, f: impl FnOnce(&Ground<'_>) -> T) -> T {
        let height = ReliefHeight {
            relief: &self.relief,
            cx: self.cx,
            cy: self.cy,
            z: self.z,
            tile_m: self.tile_m,
        };
        f(&Ground {
            cam: &self.cam,
            height: &height,
            cx: self.cx,
            cy: self.cy,
            z: self.z,
            tile_m: self.tile_m,
        })
    }

    /// Where a point `alt` metres above the ground lands, in dots, as
    /// a plugin mark there is drawn; `None` behind the camera, past
    /// where the near ground ends or off screen.
    pub fn screen(&self, ll: LonLat, alt: f32) -> Option<(f32, f32)> {
        self.with_ground(|g| g.at(ll, alt))
    }

    /// The ground seen at a screen point in dots: where the ray through
    /// it first meets the terrain the marks stand on, ignoring
    /// buildings. `None` for the sky, and past where the near ground
    /// ends.
    pub fn ground(&self, x: f32, y: f32) -> Option<LonLat> {
        let cam = &self.cam;
        let (kx, ky) = ((x - cam.w / 2.0) / cam.f, (cam.cy - y) / cam.f);
        // The ray at depth `d`, turned: across, ahead, up.
        let at = |d: f32| {
            let a = ky * d;
            let back = d - cam.dist;
            [
                kx * d,
                a * cam.sin_p + back * cam.cos_p,
                a * cam.cos_p - back * cam.sin_p,
            ]
        };
        let height = ReliefHeight {
            relief: &self.relief,
            cx: self.cx,
            cy: self.cy,
            z: self.z,
            tile_m: self.tile_m,
        };
        let unturn = |[x, y]: [f32; 2]| {
            [
                x * cam.cos_h + y * cam.sin_h,
                -x * cam.sin_h + y * cam.cos_h,
            ]
        };
        let above = |d: f32| {
            let p = at(d);
            let [east, north] = unturn([p[0], p[1]]);
            p[2] - height.height(east, north)
        };
        let (near, far) = (cam.dist * NEAR, cam.dist * cam.far);
        if near >= far || above(near) <= 0.0 {
            return None;
        }
        let step = (far - near) / STEPS as f32;
        let mut lo = near;
        let mut hi = (1..=STEPS).map(|i| near + step * i as f32).find(|&d| {
            let hit = above(d) <= 0.0;
            if !hit {
                lo = d;
            }
            hit
        })?;
        for _ in 0..BISECT {
            let mid = (lo + hi) / 2.0;
            if above(mid) > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let p = at(hi);
        let [east, north] = unturn([p[0], p[1]]);
        let tx = self.cx + f64::from(east) / self.tile_m;
        let ty = self.cy - f64::from(north) / self.tile_m;
        let grid = f64::from(geo::tile_grid_size(self.z));
        if !(0.0..grid).contains(&ty) {
            return None;
        }
        let ll = geo::tile2ll(tx.rem_euclid(grid), ty, self.z);
        Some(ll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 400;
    const H: usize = 240;
    const CENTER: LonLat = LonLat {
        lon: 139.6917,
        lat: 35.6896,
    };

    fn lens(heading: f64, pitch: f64, zoom: f64, relief: Relief) -> Lens {
        Lens::new(CENTER, zoom, View3d { heading, pitch }, Arc::new(relief))
    }

    fn flat() -> Relief {
        Relief::new(W, H, 3.0, 0.0)
    }

    /// A ridge running north–south a little east of the center, on
    /// every tile around it, over ground 200 m below the pivot.
    fn hilly(zoom: f64) -> Relief {
        let z = tile_zoom(zoom, W);
        let c = geo::ll2tile(CENTER.lon, CENTER.lat, z);
        let mut r = Relief::new(W, H, 3.0, 300.0);
        let (bx, by) = (c.x.floor() as i32, c.y.floor() as i32);
        for ty in by - 8..=by + 8 {
            for tx in bx - 8..=bx + 8 {
                let g = Grid::from_fn(|[u, _]| {
                    let east = f64::from(tx) + f64::from(u) - c.x - 0.3;
                    100.0 + 400.0 * (-(east * east) / 0.02).exp() as f32
                });
                r.add(&TileKey::new(z, tx, ty), &Arc::new(g));
            }
        }
        r
    }

    fn close(a: (f32, f32), b: (f32, f32), dots: f32) -> bool {
        (a.0 - b.0).abs() <= dots && (a.1 - b.1).abs() <= dots
    }

    fn round_trips(lens: &Lens) -> usize {
        let mut n = 0;
        for j in 0..24 {
            for i in 0..40 {
                let (x, y) = (i as f32 * 10.0 + 5.0, j as f32 * 10.0 + 5.0);
                let Some(ll) = lens.ground(x, y) else {
                    continue;
                };
                let back = lens.screen(ll, 0.0).expect("seen ground is on screen");
                assert!(close(back, (x, y), 0.05), "{x},{y} → {ll:?} → {back:?}");
                n += 1;
            }
        }
        n
    }

    #[test]
    fn screen_to_ground_and_back_on_flat_ground() {
        for heading in [0.0, 37.0, 200.0, 315.0] {
            for pitch in [12.0, 35.0, 60.0, 90.0] {
                let n = round_trips(&lens(heading, pitch, 15.3, flat()));
                assert!(n > 300, "{heading} {pitch}: {n}");
            }
        }
    }

    #[test]
    fn screen_to_ground_and_back_on_terrain() {
        for heading in [0.0, 80.0, 250.0] {
            for pitch in [14.0, 35.0, 55.0, 90.0] {
                for zoom in [13.4, 15.0] {
                    let n = round_trips(&lens(heading, pitch, zoom, hilly(zoom)));
                    assert!(n > 200, "{heading} {pitch} {zoom}: {n}");
                }
            }
        }
    }

    #[test]
    fn the_pivot_is_the_center_and_the_sky_has_no_ground() {
        let l = lens(30.0, 35.0, 15.0, flat());
        let (x, y) = l.screen(CENTER, 0.0).expect("center");
        assert!(close((x, y), (W as f32 / 2.0, l.cam.cy), 0.01));
        let ll = l.ground(x, y).expect("ground at the center");
        assert!((ll.lon - CENTER.lon).abs() < 1e-7 && (ll.lat - CENTER.lat).abs() < 1e-7);
        let low = lens(30.0, 12.0, 15.0, flat());
        assert_eq!(
            low.ground(W as f32 / 2.0, 0.5),
            None,
            "low pitch looks at the sky"
        );
    }

    #[test]
    fn a_ridge_hides_the_ground_behind_it() {
        // Looking east at the ridge: the ray meets its near slope, not
        // the lower ground behind it that a flat ground would give.
        let zoom = 14.0;
        let hills = lens(90.0, 30.0, zoom, hilly(zoom));
        let plain = lens(90.0, 30.0, zoom, flat());
        let (x, y) = (W as f32 / 2.0, hills.cam.cy * 0.6);
        let (Some(a), Some(b)) = (hills.ground(x, y), plain.ground(x, y)) else {
            panic!("ground in sight");
        };
        assert!((a.lon - b.lon).abs() > 1e-4, "{a:?} {b:?}");
    }

    #[test]
    fn altitude_raises_and_terrain_lifts_a_point() {
        let l = lens(0.0, 35.0, 15.0, flat());
        let (_, y0) = l.screen(CENTER, 0.0).unwrap();
        let (_, y1) = l.screen(CENTER, 300.0).unwrap();
        assert!(y1 < y0 - 10.0);
        let behind = LonLat {
            lon: CENTER.lon,
            lat: CENTER.lat - 0.2,
        };
        assert_eq!(l.screen(behind, 0.0), None);
    }

    #[test]
    fn ground_wraps_the_antimeridian() {
        let center = LonLat {
            lon: 179.9999,
            lat: 10.0,
        };
        let l = Lens::new(
            center,
            15.0,
            View3d {
                heading: 90.0,
                pitch: 40.0,
            },
            Arc::new(flat()),
        );
        let ll = l.ground(W as f32 / 2.0, l.cam.cy * 0.8).expect("ground");
        assert!((-180.0..180.0).contains(&ll.lon), "{ll:?}");
        let back = l.screen(ll, 0.0).expect("on screen");
        assert!(close(back, (W as f32 / 2.0, l.cam.cy * 0.8), 0.05));
    }
}
