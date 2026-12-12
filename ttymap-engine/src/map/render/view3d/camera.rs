//! A perspective camera circling the map center, and which tiles it sees.

use super::scene::Bounds;
use crate::geo;
use crate::map::camera::{LOW_DIST, stand_back};
use crate::map::{View3d, Viewport};

const FOV_DEG: f64 = 45.0;
/// Depths in units of the camera's distance to the map center.
pub(super) const NEAR: f32 = 0.05;
pub(super) const NEAR_BUILDING: f32 = 0.15;
const FAR: f32 = 3.6;
/// Taller than anything: how far above the ground to look for roofs.
const SKYLINE_M: f32 = 650.0;
const MAX_TILES: usize = 24;
/// Screen row of the map center, as a fraction of the height, when the
/// camera stands back farthest.
const LOW_ROW: f64 = 0.75;

/// Only z14 tiles know how tall buildings are, so a small canvas, which
/// sees less ground, keeps using them below zoom 14.
pub(crate) fn tile_zoom(zoom: f64, width: usize) -> u32 {
    let z = geo::base_zoom(zoom);
    let max = geo::MAX_TILE_ZOOM;
    if z + 1 == max && zoom + (400.0 / width as f64).log2() >= f64::from(max) {
        max
    } else {
        z
    }
}

pub(super) fn tile_meters(vp: &Viewport, z: u32) -> f64 {
    geo::EARTH_CIRCUMFERENCE_M * vp.center.lat.to_radians().cos()
        / f64::from(geo::tile_grid_size(z))
}

pub(super) struct Camera {
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) f: f32,
    pub(super) sin_h: f32,
    pub(super) cos_h: f32,
    pub(super) sin_p: f32,
    pub(super) cos_p: f32,
    pub(super) dist: f32,
    /// Screen row of the map center.
    pub(super) cy: f32,
    /// Where the ground ends, in camera distances.
    pub(super) far: f32,
    /// Lowest and highest terrain in sight, in metres from the pivot
    /// (0 on flat ground).
    pub(super) zlo: f32,
    pub(super) zhi: f32,
}

impl Camera {
    pub(super) fn new(vp: &Viewport, view: View3d, width: usize, height: usize, z: u32) -> Self {
        let tile_m = tile_meters(vp, z);
        let f = width as f64 / 2.0 / (FOV_DEG.to_radians() / 2.0).tan();
        let heading = view.heading.to_radians();
        let pitch = view.pitch.to_radians();
        let back = stand_back(view.pitch);
        let t = (back - 1.0) / (LOW_DIST - 1.0);
        let row = 0.5 + (LOW_ROW - 0.5) * t;
        Camera {
            cy: (height as f64 * row) as f32,
            // As far in meters as before the camera stood back: ground costs time.
            far: (f64::from(FAR) / back) as f32,
            w: width as f32,
            h: height as f32,
            f: f as f32,
            sin_h: heading.sin() as f32,
            cos_h: heading.cos() as f32,
            sin_p: pitch.sin() as f32,
            cos_p: pitch.cos() as f32,
            // So that straight down matches the flat map's scale.
            dist: (back * f * tile_m / geo::tile_size_at(vp.zoom, z)) as f32,
            zlo: 0.0,
            zhi: 0.0,
        }
    }

    /// Ground coordinates turned so that +y is ahead.
    pub(super) fn turn(&self, east: f32, north: f32) -> [f32; 2] {
        [
            east * self.cos_h - north * self.sin_h,
            east * self.sin_h + north * self.cos_h,
        ]
    }

    pub(super) fn depth(&self, y: f32, z: f32) -> f32 {
        y * self.cos_p - z * self.sin_p + self.dist
    }

    pub(super) fn screen(&self, x: f32, y: f32, z: f32, depth: f32) -> (f32, f32) {
        let k = self.f / depth;
        (
            self.w / 2.0 + x * k,
            self.cy - (y * self.sin_p + z * self.cos_p) * k,
        )
    }

    /// Whether anything standing on a ground circle may be on screen.
    pub(super) fn sees(&self, [x, y]: [f32; 2], r: f32, height: f32, far: f32) -> bool {
        let d = self.depth(y, 0.0);
        if d + r < self.dist * NEAR || d - r > self.dist * far {
            return false;
        }
        let d = d + r;
        if x.abs() - r > d * self.w / 2.0 / self.f {
            return false;
        }
        let low = (y - r) * self.sin_p + self.zlo;
        let high = (y + r) * self.sin_p + height + self.zhi;
        high >= -d * (self.h - self.cy) / self.f && low <= d * self.cy / self.f
    }
}

/// Where one tile's units land on the turned ground.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub(super) east: f32,
    pub(super) north: f32,
    pub(super) scale: f32,
}

impl Placement {
    pub(super) fn ground(&self, cam: &Camera, p: [f32; 2]) -> [f32; 2] {
        cam.turn(
            self.east + p[0] * self.scale,
            self.north - p[1] * self.scale,
        )
    }

    pub(super) fn sees(&self, cam: &Camera, b: Bounds, height: f32, far: f32) -> bool {
        cam.sees(self.ground(cam, [b.x, b.y]), b.r * self.scale, height, far)
    }
}

/// Where the ground segment from `a` (at depth `da`) to `b` (at `db`)
/// crosses depth `near`.
pub(super) fn cross_near(a: [f32; 2], b: [f32; 2], da: f32, db: f32, near: f32) -> [f32; 2] {
    let t = (near - da) / (db - da);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Clip a ground ring to what lies ahead of the camera.
pub(super) fn clip_near(
    cam: &Camera,
    z: f32,
    ring: impl Iterator<Item = [f32; 2]>,
    out: &mut Vec<[f32; 2]>,
) {
    let near = cam.dist * NEAR;
    let mut first: Option<[f32; 2]> = None;
    let mut prev: Option<[f32; 2]> = None;
    let mut step = |a: [f32; 2], b: [f32; 2]| {
        let (da, db) = (cam.depth(a[1], z), cam.depth(b[1], z));
        if (da < near) != (db < near) {
            out.push(cross_near(a, b, da, db, near));
        }
        if db >= near {
            out.push(b);
        }
    };
    for p in ring {
        if let Some(a) = prev {
            step(a, p);
        }
        first.get_or_insert(p);
        prev = Some(p);
    }
    if let (Some(a), Some(b)) = (prev, first) {
        step(a, b);
    }
}

/// Tiles on screen, nearest to the map center first. `tx` is not
/// wrapped: callers take it `rem_euclid(grid)` to name the tile.
pub(super) fn visible(
    cam: &Camera,
    cx: f64,
    cy: f64,
    grid: i32,
    tile_m: f64,
) -> Vec<(i32, i32, Placement)> {
    let reach = (f64::from(cam.dist * cam.far) / tile_m).ceil().min(7.0) as i32 + 1;
    let span = f64::from(grid) + f64::from(reach);
    if !(cx.is_finite() && cy.is_finite())
        || cx.abs() > span + f64::from(grid)
        || !(-f64::from(reach)..=span).contains(&cy)
    {
        return Vec::new();
    }
    let (bx, by) = (cx.floor() as i32, cy.floor() as i32);
    let mut tiles = Vec::new();
    let rows = by.saturating_sub(reach)..=by.saturating_add(reach);
    for ty in rows.filter(|ty| (0..grid).contains(ty)) {
        for tx in bx.saturating_sub(reach)..=bx.saturating_add(reach) {
            let place = Placement {
                east: ((f64::from(tx) - cx) * tile_m) as f32,
                north: ((cy - f64::from(ty)) * tile_m) as f32,
                scale: tile_m as f32,
            };
            let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            if corner_test(cam, &corners.map(|c| place.ground(cam, c))) {
                let d = (f64::from(tx) + 0.5 - cx).hypot(f64::from(ty) + 0.5 - cy);
                tiles.push((d, tx, ty, place));
            }
        }
    }
    tiles.sort_by(|a, b| a.0.total_cmp(&b.0));
    tiles.truncate(MAX_TILES);
    tiles.into_iter().map(|(_, x, y, p)| (x, y, p)).collect()
}

/// Whether a ground quad reaches into the view, allowing for a skyline.
fn corner_test(cam: &Camera, corners: &[[f32; 2]; 4]) -> bool {
    let side = cam.w / 2.0 / cam.f;
    let up = cam.cy / cam.f;
    let down = (cam.h - cam.cy) / cam.f;
    let d = |c: &[f32; 2]| cam.depth(c[1], 0.0);
    let near = cam.dist * NEAR;
    let far = cam.dist * cam.far;
    let skyline = (SKYLINE_M + cam.zhi) * (cam.cos_p + cam.sin_p * up);
    let outside = [
        corners.iter().all(|c| d(c) < near),
        corners.iter().all(|c| d(c) > far),
        corners.iter().all(|c| c[0] > d(c) * side),
        corners.iter().all(|c| c[0] < -d(c) * side),
        corners
            .iter()
            .all(|c| c[1] * cam.sin_p + cam.zlo > d(c) * up),
        corners
            .iter()
            .all(|c| c[1] * cam.sin_p + skyline < -d(c) * down),
    ];
    !outside.contains(&true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::LonLat;

    const W: usize = 200;
    const H: usize = 120;

    fn viewport(lat: f64, zoom: f64) -> Viewport {
        Viewport {
            center: LonLat { lon: 139.69, lat },
            zoom,
            width: W,
            height: H,
            view3d: None,
        }
    }

    fn camera(lat: f64, zoom: f64, heading: f64, pitch: f64) -> (Camera, u32) {
        let vp = viewport(lat, zoom);
        let z = tile_zoom(zoom, W);
        (Camera::new(&vp, View3d { heading, pitch }, W, H, z), z)
    }

    fn project(cam: &Camera, east: f32, north: f32) -> (f32, f32) {
        let [x, y] = cam.turn(east, north);
        cam.screen(x, y, 0.0, cam.depth(y, 0.0))
    }

    #[test]
    fn map_center_lands_on_the_center_row() {
        for heading in [0.0, 37.0, 90.0, 200.0, 359.0] {
            for pitch in [12.0, 35.0, 60.0, 80.0, 90.0] {
                let (cam, _) = camera(35.69, 15.3, heading, pitch);
                let (sx, sy) = project(&cam, 0.0, 0.0);
                assert!(
                    (sx - W as f32 / 2.0).abs() < 1e-3,
                    "{heading} {pitch}: {sx}"
                );
                assert!((sy - cam.cy).abs() < 1e-3, "{heading} {pitch}: {sy}");
                assert!(cam.cy >= H as f32 / 2.0 && cam.cy < H as f32, "{pitch}");
            }
        }
    }

    #[test]
    fn the_center_row_drops_as_the_camera_tilts() {
        let row = |pitch| camera(35.69, 15.3, 0.0, pitch).0.cy;
        assert_eq!(row(90.0), H as f32 / 2.0);
        assert_eq!(row(35.0), H as f32 * 0.75);
        assert_eq!(row(12.0), H as f32 * 0.75);
        assert!(row(60.0) > row(90.0) && row(60.0) < row(35.0));
    }

    #[test]
    fn leaving_straight_down_does_not_jump() {
        let a = camera(35.69, 15.3, 30.0, 90.0).0;
        let b = camera(35.69, 15.3, 30.0, 89.9).0;
        for (east, north) in [(0.0, 0.0), (300.0, 200.0), (-150.0, -400.0)] {
            let (ax, ay) = project(&a, east, north);
            let (bx, by) = project(&b, east, north);
            assert!(
                (ax - bx).abs() < 1.0 && (ay - by).abs() < 1.0,
                "{east} {north}: ({ax}, {ay}) vs ({bx}, {by})"
            );
        }
    }

    #[test]
    fn a_634_m_tower_1_km_ahead_fits() {
        let (w, h) = crate::map::render::canvas_size(200, 60);
        let zoom = 15.0;
        let vp = Viewport {
            center: LonLat {
                lon: 139.8107,
                lat: 35.70,
            },
            zoom,
            width: w,
            height: h,
            view3d: None,
        };
        let view = View3d {
            heading: 0.0,
            pitch: 35.0,
        };
        let cam = Camera::new(&vp, view, w, h, tile_zoom(zoom, w));
        let [x, y] = cam.turn(0.0, 1000.0);
        for z in [0.0, 634.0] {
            let (sx, sy) = cam.screen(x, y, z, cam.depth(y, z));
            assert!(
                (0.0..w as f32).contains(&sx) && (0.0..h as f32).contains(&sy),
                "{z} m: ({sx}, {sy})"
            );
        }
    }

    #[test]
    fn straight_down_matches_the_flat_scale() {
        let zoom = 15.3;
        let vp = viewport(35.69, zoom);
        let (cam, z) = camera(35.69, zoom, 0.0, 90.0);
        let (sx, sy) = project(&cam, tile_meters(&vp, z) as f32, 0.0);
        let dots = 256.0 * (zoom - f64::from(z)).exp2();
        assert!(
            (f64::from(sx) - (W as f64 / 2.0 + dots)).abs() < 0.01,
            "{sx} vs {dots}"
        );
        assert!((sy - H as f32 / 2.0).abs() < 0.01);
    }

    #[test]
    fn heading_east_puts_east_up_the_screen() {
        let (cam, _) = camera(35.69, 15.0, 90.0, 90.0);
        let (sx, sy) = project(&cam, 100.0, 0.0);
        assert!((sx - W as f32 / 2.0).abs() < 1e-3, "{sx}");
        assert!(sy < H as f32 / 2.0 - 1.0, "{sy}");
    }

    #[test]
    fn clip_near_cuts_a_ring_crossing_the_near_plane() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 35.0);
        let near = cam.dist * NEAR;
        // Ground y where depth equals `near`.
        let y_near = (near - cam.dist) / cam.cos_p;
        let ring = [
            [-10.0, y_near - 50.0],
            [10.0, y_near - 50.0],
            [10.0, y_near + 50.0],
            [-10.0, y_near + 50.0],
        ];
        let mut out = Vec::new();
        clip_near(&cam, 0.0, ring.into_iter(), &mut out);
        assert_eq!(out.len(), 4, "{out:?}");
        for p in &out {
            assert!(cam.depth(p[1], 0.0) >= near - 1e-2, "{p:?}");
        }
        assert!(out.iter().any(|p| (p[1] - y_near).abs() < 1e-2));

        let behind = ring.map(|[x, y]| [x, y - 100.0]);
        let mut out = Vec::new();
        clip_near(&cam, 0.0, behind.into_iter(), &mut out);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn visible_stays_on_the_grid_and_within_budget() {
        for zoom in [0.0, 13.0, 18.0] {
            for lat in [-85.0, 0.0, 35.69, 85.0] {
                for (heading, pitch) in [(0.0, 12.0), (180.0, 12.0), (45.0, 35.0), (0.0, 90.0)] {
                    let vp = viewport(lat, zoom);
                    let z = tile_zoom(zoom, W);
                    let cam = Camera::new(&vp, View3d { heading, pitch }, W, H, z);
                    let grid = geo::tile_grid_size(z);
                    let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
                    let tiles = visible(&cam, c.x, c.y, grid, tile_meters(&vp, z));
                    let at = format!("zoom {zoom} lat {lat} heading {heading} pitch {pitch}");
                    assert!(!tiles.is_empty(), "{at}");
                    assert!(tiles.len() <= MAX_TILES, "{at}: {}", tiles.len());
                    assert!(tiles.iter().all(|t| (0..grid).contains(&t.1)), "{at}");
                }
            }
        }
    }

    #[test]
    fn visible_survives_the_pole_and_absurd_zooms() {
        for (lat, zoom) in [
            (-90.0, 15.0),
            (90.0, 15.0),
            (35.69, -1000.0),
            (-90.0, -1000.0),
        ] {
            let vp = viewport(lat, zoom);
            let z = tile_zoom(zoom, W);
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
            let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let tiles = visible(&cam, c.x, c.y, geo::tile_grid_size(z), tile_meters(&vp, z));
            assert!(tiles.len() <= MAX_TILES, "{lat} {zoom}");
        }
    }

    #[test]
    fn visible_lists_the_center_tile_first() {
        let vp = viewport(35.69, 15.0);
        let (cam, z) = camera(35.69, 15.0, 30.0, 35.0);
        let c = geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let tiles = visible(&cam, c.x, c.y, geo::tile_grid_size(z), tile_meters(&vp, z));
        assert_eq!(
            (tiles[0].0, tiles[0].1),
            (c.x.floor() as i32, c.y.floor() as i32)
        );
    }

    #[test]
    fn placement_sees_what_is_in_front_and_not_behind() {
        let (cam, _) = camera(35.69, 15.0, 0.0, 35.0);
        let place = Placement {
            east: 0.0,
            north: 0.0,
            scale: 1000.0,
        };
        let center = Bounds {
            x: 0.0,
            y: 0.0,
            r: 0.01,
        };
        assert!(place.sees(&cam, center, 0.0, cam.far));
        let behind = Bounds {
            x: 0.0,
            y: 50.0,
            r: 0.01,
        };
        assert!(!place.sees(&cam, behind, SKYLINE_M, cam.far));
    }

    #[test]
    fn small_canvases_keep_z14_tiles_at_zoom_13() {
        assert_eq!(tile_zoom(13.5, 200), 14);
        assert_eq!(tile_zoom(13.5, 1000), 13);
        assert_eq!(tile_zoom(18.0, 400), 14);
        assert_eq!(tile_zoom(12.9, 100), 12);
    }
}
