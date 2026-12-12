//! A perspective camera circling the map center, and which tiles it sees.

use super::scene::Bounds;
use crate::geo;
use crate::map::{View3d, Viewport};

const FOV_DEG: f64 = 45.0;
/// Depths in units of the camera's distance to the map center.
pub(super) const NEAR: f32 = 0.05;
pub(super) const NEAR_BUILDING: f32 = 0.15;
pub(super) const FAR: f32 = 3.6;
/// Taller than anything: how far above the ground to look for roofs.
const SKYLINE_M: f32 = 300.0;
const MAX_TILES: usize = 24;

/// Only z14 tiles know how tall buildings are, so a small canvas, which
/// sees less ground, keeps using them below zoom 14.
pub(crate) fn tile_zoom(zoom: f64, width: usize) -> u32 {
    let z = geo::base_zoom(zoom);
    if z == 13 && zoom + (400.0 / width as f64).log2() >= 14.0 {
        14
    } else {
        z
    }
}

pub(super) fn tile_meters(vp: &Viewport, z: u32) -> f64 {
    40_075_016.7 * vp.center.lat.to_radians().cos() / f64::from(geo::tile_grid_size(z))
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
}

impl Camera {
    pub(super) fn new(vp: &Viewport, view: View3d, width: usize, height: usize, z: u32) -> Self {
        let tile_m = tile_meters(vp, z);
        let f = width as f64 / 2.0 / (FOV_DEG.to_radians() / 2.0).tan();
        let heading = view.heading.to_radians();
        let pitch = view.pitch.to_radians();
        Camera {
            w: width as f32,
            h: height as f32,
            f: f as f32,
            sin_h: heading.sin() as f32,
            cos_h: heading.cos() as f32,
            sin_p: pitch.sin() as f32,
            cos_p: pitch.cos() as f32,
            // So that straight down matches the flat map's scale.
            dist: (f * tile_m / (256.0 * (vp.zoom - f64::from(z)).exp2())) as f32,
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
            self.h / 2.0 - (y * self.sin_p + z * self.cos_p) * k,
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
        let half = d * self.h / 2.0 / self.f;
        let low = (y - r) * self.sin_p;
        let high = (y + r) * self.sin_p + height;
        high >= -half && low <= half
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

/// Clip a ground ring to what lies ahead of the camera.
pub(super) fn clip_near(
    cam: &Camera,
    ring: impl Iterator<Item = [f32; 2]>,
    out: &mut Vec<[f32; 2]>,
) {
    let near = cam.dist * NEAR;
    let mut first: Option<[f32; 2]> = None;
    let mut prev: Option<[f32; 2]> = None;
    let mut step = |a: [f32; 2], b: [f32; 2]| {
        let (da, db) = (cam.depth(a[1], 0.0), cam.depth(b[1], 0.0));
        if (da < near) != (db < near) {
            let t = (near - da) / (db - da);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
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
    let reach = (f64::from(cam.dist * FAR) / tile_m).ceil().min(7.0) as i32 + 1;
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
    let half = cam.h / 2.0 / cam.f;
    let d = |c: &[f32; 2]| cam.depth(c[1], 0.0);
    let near = cam.dist * NEAR;
    let far = cam.dist * FAR;
    let skyline = SKYLINE_M * (cam.cos_p + cam.sin_p * half);
    let outside = [
        corners.iter().all(|c| d(c) < near),
        corners.iter().all(|c| d(c) > far),
        corners.iter().all(|c| c[0] > d(c) * side),
        corners.iter().all(|c| c[0] < -d(c) * side),
        corners.iter().all(|c| c[1] * cam.sin_p > d(c) * half),
        corners
            .iter()
            .all(|c| c[1] * cam.sin_p + skyline < -d(c) * half),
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
    fn map_center_lands_on_screen_center() {
        for heading in [0.0, 37.0, 90.0, 200.0, 359.0] {
            for pitch in [12.0, 35.0, 60.0, 80.0, 90.0] {
                let (cam, _) = camera(35.69, 15.3, heading, pitch);
                let (sx, sy) = project(&cam, 0.0, 0.0);
                assert!(
                    (sx - W as f32 / 2.0).abs() < 1e-3,
                    "{heading} {pitch}: {sx}"
                );
                assert!(
                    (sy - H as f32 / 2.0).abs() < 1e-3,
                    "{heading} {pitch}: {sy}"
                );
            }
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
        clip_near(&cam, ring.into_iter(), &mut out);
        assert_eq!(out.len(), 4, "{out:?}");
        for p in &out {
            assert!(cam.depth(p[1], 0.0) >= near - 1e-2, "{p:?}");
        }
        assert!(out.iter().any(|p| (p[1] - y_near).abs() < 1e-2));

        let behind = ring.map(|[x, y]| [x, y - 100.0]);
        let mut out = Vec::new();
        clip_near(&cam, behind.into_iter(), &mut out);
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
        assert!(place.sees(&cam, center, 0.0, FAR));
        let behind = Bounds {
            x: 0.0,
            y: 50.0,
            r: 0.01,
        };
        assert!(!place.sees(&cam, behind, SKYLINE_M, FAR));
    }

    #[test]
    fn small_canvases_keep_z14_tiles_at_zoom_13() {
        assert_eq!(tile_zoom(13.5, 200), 14);
        assert_eq!(tile_zoom(13.5, 1000), 13);
        assert_eq!(tile_zoom(18.0, 400), 14);
        assert_eq!(tile_zoom(12.9, 100), 12);
    }
}
