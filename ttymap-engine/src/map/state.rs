use serde::{Deserialize, Serialize};

use super::action::MapAction;
use crate::geo::{self, LonLat};

/// Snapshot of the visible map region handed to the render pipeline:
/// where the camera is pointing (`center`, `zoom`) and the canvas
/// dimensions that frame it. Produced by [`MapState::viewport`] and
/// wrapped in `RenderTask::Draw` for the render thread to consume.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Viewport {
    pub center: LonLat,
    pub zoom: f64,
    pub width: usize,
    pub height: usize,
    pub view3d: Option<View3d>,
}

/// Tilted-camera parameters in degrees. `heading` is the compass
/// direction the camera faces; `pitch` 90 looks straight down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct View3d {
    pub heading: f64,
    pub pitch: f64,
}

const TOP_DOWN: View3d = View3d {
    heading: 0.0,
    pitch: 90.0,
};
const HEADING_STEP: f64 = 5.0;
const PITCH_STEP: f64 = 3.0;
/// The range of 3D pitch, in degrees.
pub const MIN_PITCH: f64 = 12.0;
pub const MAX_PITCH: f64 = 80.0;
const FIRST_PITCH: f64 = 35.0;
/// Time constant of the camera easing, in seconds.
const EASE: f64 = 0.08;
/// Degrees under which the camera snaps onto its target.
const SNAP: f64 = 0.1;

struct Camera {
    on: bool,
    leaving: bool,
    now: View3d,
    target: View3d,
    // The pitch entering 3D eases to: the last one tilted to.
    kept_pitch: f64,
}

/// Everything `MapState` needs to boot. Built by the app from `Config`, so
/// `MapState` itself doesn't import `Config` and its tests don't need one.
pub struct MapStateOptions {
    pub initial_lon: f64,
    pub initial_lat: f64,
    pub initial_zoom: Option<f64>,
    pub zoom_step: f64,
    pub max_zoom: f64,
}

pub struct MapState {
    center: LonLat,
    zoom: f64,
    min_zoom: f64,
    width: usize,
    height: usize,
    // Remembered for `ResetPosition`.
    initial_lon: f64,
    initial_lat: f64,
    initial_zoom: Option<f64>,
    // Zoom control bounds.
    zoom_step: f64,
    max_zoom: f64,
    camera: Camera,
}

impl MapState {
    pub fn new(opts: MapStateOptions, width: usize, height: usize) -> Self {
        let min_zoom = Self::calculate_min_zoom(width);
        let zoom = opts.initial_zoom.unwrap_or(min_zoom);
        let center = LonLat {
            lon: opts.initial_lon,
            lat: opts.initial_lat,
        };

        MapState {
            center,
            zoom,
            min_zoom,
            width,
            height,
            initial_lon: opts.initial_lon,
            initial_lat: opts.initial_lat,
            initial_zoom: opts.initial_zoom,
            zoom_step: opts.zoom_step,
            max_zoom: opts.max_zoom,
            camera: Camera {
                on: false,
                leaving: false,
                now: TOP_DOWN,
                target: TOP_DOWN,
                kept_pitch: FIRST_PITCH,
            },
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn center(&self) -> LonLat {
        self.center
    }
    pub fn zoom(&self) -> f64 {
        self.zoom
    }
    pub fn zoom_step(&self) -> f64 {
        self.zoom_step
    }

    /// Process a map action. Returns true if redraw needed.
    pub fn process_action(&mut self, action: &MapAction) -> bool {
        if let Some(redraw) = self.apply_camera(action) {
            return redraw;
        }
        let before = (self.center, self.zoom);
        self.apply(action);
        // `Jump` always redraws, even onto the current centre.
        matches!(action, MapAction::Jump(_)) || (self.center, self.zoom) != before
    }

    /// Handles the camera actions; `None` for every other action.
    fn apply_camera(&mut self, action: &MapAction) -> Option<bool> {
        let cam = &mut self.camera;
        let steering = cam.on && !cam.leaving;
        let before = cam.target;
        match action {
            MapAction::Toggle3d if steering => {
                cam.leaving = true;
                cam.target = View3d {
                    heading: (cam.now.heading / 360.0).round() * 360.0,
                    pitch: 90.0,
                };
                Some(true)
            }
            MapAction::Toggle3d => {
                cam.on = true;
                cam.leaving = false;
                cam.target = View3d {
                    heading: cam.now.heading,
                    pitch: cam.kept_pitch,
                };
                Some(true)
            }
            MapAction::Rotate(dir) if steering => {
                cam.target.heading += f64::from(*dir) * HEADING_STEP;
                Some(cam.target != before)
            }
            MapAction::Tilt(dir) if steering => {
                cam.target.pitch =
                    (cam.target.pitch + f64::from(*dir) * PITCH_STEP).clamp(MIN_PITCH, MAX_PITCH);
                cam.kept_pitch = cam.target.pitch;
                Some(cam.target != before)
            }
            MapAction::Turn { heading, pitch } if steering => {
                cam.target.heading += heading;
                cam.target.pitch = (cam.target.pitch + pitch).clamp(MIN_PITCH, MAX_PITCH);
                cam.kept_pitch = cam.target.pitch;
                Some(cam.target != before)
            }
            MapAction::Rotate(_) | MapAction::Tilt(_) | MapAction::Turn { .. } => Some(false),
            _ => None,
        }
    }

    /// Whether the map is drawn in 3D, including while easing out of it.
    pub fn is_3d(&self) -> bool {
        self.camera.on
    }

    /// Whether the camera is still moving toward its target.
    pub fn easing(&self) -> bool {
        self.camera.on && (self.camera.leaving || self.camera.now != self.camera.target)
    }

    /// Ease the camera toward its target by `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        let cam = &mut self.camera;
        if !cam.on {
            return;
        }
        let k = 1.0 - (-dt / EASE).exp();
        cam.now.heading += (cam.target.heading - cam.now.heading) * k;
        cam.now.pitch += (cam.target.pitch - cam.now.pitch) * k;
        if (cam.target.heading - cam.now.heading).abs() < SNAP
            && (cam.target.pitch - cam.now.pitch).abs() < SNAP
        {
            cam.now = cam.target;
            if cam.leaving {
                cam.on = false;
                cam.leaving = false;
                cam.now = TOP_DOWN;
                cam.target = TOP_DOWN;
            }
        }
    }

    /// Turn a (right, up) screen direction into (east, north).
    fn to_world(&self, right: f64, up: f64) -> (f64, f64) {
        if !self.camera.on {
            return (right, up);
        }
        let (s, c) = self.camera.now.heading.to_radians().sin_cos();
        (right * c + up * s, up * c - right * s)
    }

    fn apply(&mut self, action: &MapAction) {
        let step = 8.0 / 2.0_f64.powf(self.zoom);
        match action {
            MapAction::PanLeft => self.pan(step, -1.0, 0.0),
            MapAction::PanRight => self.pan(step, 1.0, 0.0),
            MapAction::PanUp => self.pan(step, 0.0, 0.75),
            MapAction::PanDown => self.pan(step, 0.0, -0.75),
            MapAction::PanLeftFast => self.pan(step, -10.0, 0.0),
            MapAction::PanRightFast => self.pan(step, 10.0, 0.0),
            MapAction::PanUpHalf => self.pan(step, 0.0, 7.5),
            MapAction::PanDownHalf => self.pan(step, 0.0, -7.5),
            MapAction::ZoomBy(dir) => self.zoom_by(f64::from(*dir) * self.zoom_step),
            MapAction::ZoomToWorld => self.zoom = self.min_zoom,
            MapAction::ResetPosition => {
                self.center = LonLat {
                    lon: self.initial_lon,
                    lat: self.initial_lat,
                };
                self.zoom = self.initial_zoom.unwrap_or(self.min_zoom);
            }
            MapAction::PanCells(dx, dy) => self.pan_by_cells(*dx, *dy),
            MapAction::ZoomAt {
                anchor_dx,
                anchor_dy,
                dir,
            } => self.zoom_towards(*anchor_dx, *anchor_dy, f64::from(*dir) * self.zoom_step),
            MapAction::Jump(loc) => self.jump_to(*loc),
            MapAction::SetZoom(z) => self.zoom = z.clamp(self.min_zoom, self.max_zoom),
            MapAction::FlyTo { center, zoom } => {
                self.center = *center;
                self.zoom = zoom.clamp(self.min_zoom, self.max_zoom);
            }
            MapAction::Toggle3d
            | MapAction::Rotate(_)
            | MapAction::Tilt(_)
            | MapAction::Turn { .. } => {
                unreachable!("handled by apply_camera")
            }
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (w, h) = crate::map::render::canvas_size(cols, rows);
        self.resize_canvas(w, h);
    }

    pub fn resize_canvas(&mut self, width: usize, height: usize) {
        let w = width.max(4);
        let h = height.max(4);
        self.width = w;
        self.height = h;
        self.min_zoom = Self::calculate_min_zoom(self.width);
        self.zoom = self.zoom.clamp(self.min_zoom, self.max_zoom);
    }

    pub fn viewport(&self) -> Viewport {
        Viewport {
            center: self.center,
            zoom: self.zoom,
            width: self.width,
            height: self.height,
            view3d: self.camera.on.then_some(self.camera.now),
        }
    }

    fn pan(&mut self, step: f64, dlon: f64, dlat: f64) {
        let (dlon, dlat) = if self.camera.on {
            // Turn on the ground, where a degree of longitude is cos(lat) short.
            let k = self.center.lat.to_radians().cos();
            let (east, north) = self.to_world(dlon * k, dlat);
            (east / k, north)
        } else {
            (dlon, dlat)
        };
        self.center.lon += step * dlon;
        self.center.lat += step * dlat;
        self.center = geo::normalize(self.center);
    }

    /// Pan the map by terminal cell offsets (for mouse drag).
    /// dx/dy are in terminal cells (not pixels).
    pub fn pan_by_cells(&mut self, dx: i16, dy: i16) {
        // Each cell = 2 braille pixels wide, 4 braille pixels tall.
        // Convert cell offset to pixel offset, then to degrees.
        let tile_size = geo::tile_size_at_zoom(self.zoom);
        let z = geo::base_zoom(self.zoom);
        let n = (1u64 << z) as f64;

        // Degrees per pixel
        let lon_per_px = 360.0 / (n * tile_size);
        let lat_per_px = 360.0 / (n * tile_size) * self.center.lat.to_radians().cos();

        let (east, north) = self.to_world(-f64::from(dx) * 2.0, f64::from(dy) * 4.0);
        // The tilted camera stands back, so the ground draws smaller under the pointer.
        let k = if self.camera.on {
            crate::map::render::view3d::stand_back(self.camera.now.pitch)
        } else {
            1.0
        };
        self.center.lon += east * lon_per_px * k;
        self.center.lat += north * lat_per_px * k;
        self.center = geo::normalize(self.center);
    }

    /// Zoom in/out by a delta amount.
    pub fn zoom_by(&mut self, delta: f64) {
        self.zoom = (self.zoom + delta).clamp(self.min_zoom, self.max_zoom);
    }

    /// Zoom towards a screen position (in terminal cells relative to center).
    /// Keeps the point under the cursor fixed on screen; in 3D it zooms at
    /// the center.
    pub fn zoom_towards(&mut self, dx_cells: f64, dy_cells: f64, delta: f64) {
        let old_zoom = self.zoom;
        self.zoom_by(delta);
        if self.camera.on {
            return;
        }
        let new_zoom = self.zoom;
        if (new_zoom - old_zoom).abs() < 1e-10 {
            return;
        }

        let ratio = 1.0 - 2.0_f64.powf(old_zoom - new_zoom);
        // pan_by_cells subtracts dx (drag convention), so negate for "move towards"
        self.pan_by_cells(-(dx_cells * ratio) as i16, -(dy_cells * ratio) as i16);
    }

    /// Move the map center to the given location.
    pub fn jump_to(&mut self, location: LonLat) {
        self.center = geo::normalize(location);
    }

    fn calculate_min_zoom(width: usize) -> f64 {
        4.0 - (4096.0 / width as f64).ln() / 2.0_f64.ln()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_core() -> MapState {
        MapState::new(
            MapStateOptions {
                initial_lon: 13.4,
                initial_lat: 52.5,
                initial_zoom: None,
                zoom_step: 0.5,
                max_zoom: 14.0,
            },
            160,
            92,
        )
    }

    #[test]
    fn test_pan() {
        let mut map = default_core();
        let before = map.center.lon;
        map.process_action(&MapAction::PanRight);
        assert!(map.center.lon > before);
    }

    #[test]
    fn test_zoom_in_out() {
        let mut map = default_core();
        for _ in 0..5 {
            map.process_action(&MapAction::ZoomBy(1));
        }
        let after_in = map.zoom;
        map.process_action(&MapAction::ZoomBy(-1));
        assert!(map.zoom < after_in);
    }

    #[test]
    fn test_resize() {
        let mut map = default_core();
        map.resize(120, 40);
        let (expected_w, expected_h) = crate::map::render::canvas_size(120, 40);
        assert_eq!(map.width(), expected_w);
        assert_eq!(map.height(), expected_h);
    }

    #[test]
    fn test_reset_position() {
        let mut map = default_core();
        map.process_action(&MapAction::PanRight);
        let moved = map.center.lon;
        map.process_action(&MapAction::ResetPosition);
        assert_ne!(map.center.lon, moved);
        assert_eq!(map.center.lon, map.initial_lon);
    }

    #[test]
    fn set_zoom_clamps_into_allowed_range() {
        // SetZoom must obey the same `[min_zoom, max_zoom]` window that
        // `ZoomBy` lands in; out-of-range Lua-side requests get
        // clamped so a plugin author can pass `1e9` without the host
        // entering an undefined zoom state.
        let mut map = default_core();
        map.process_action(&MapAction::SetZoom(99.0));
        assert!((map.zoom - map.max_zoom).abs() < f64::EPSILON);
        map.process_action(&MapAction::SetZoom(-99.0));
        assert!((map.zoom - map.min_zoom).abs() < f64::EPSILON);
    }

    #[test]
    fn fly_to_sets_centre_and_zoom_atomically() {
        // FlyTo is the composite primitive: one dispatch sets both
        // centre and zoom so we don't render an intermediate
        // new-centre / old-zoom frame. The clamp behaviour mirrors
        // SetZoom.
        let mut map = default_core();
        let target = LonLat {
            lon: 139.7595,
            lat: 35.6828,
        };
        map.process_action(&MapAction::FlyTo {
            center: target,
            zoom: 99.0,
        });
        assert!((map.center.lon - target.lon).abs() < 1e-9);
        assert!((map.center.lat - target.lat).abs() < 1e-9);
        assert!((map.zoom - map.max_zoom).abs() < f64::EPSILON);
    }

    #[test]
    fn process_action_reports_whether_view_changed() {
        let mut map = default_core();
        assert!(map.process_action(&MapAction::PanRight));
        assert!(map.process_action(&MapAction::PanCells(3, -2)));
        assert!(map.process_action(&MapAction::ZoomBy(1)));
        assert!(map.process_action(&MapAction::ZoomAt {
            anchor_dx: 5.0,
            anchor_dy: 2.0,
            dir: 1,
        }));
        assert!(map.process_action(&MapAction::ResetPosition));
        assert!(!map.process_action(&MapAction::ResetPosition));
        assert!(!map.process_action(&MapAction::ZoomToWorld));
        assert!(!map.process_action(&MapAction::ZoomBy(-1)));
        assert!(!map.process_action(&MapAction::PanCells(0, 0)));
        assert!(!map.process_action(&MapAction::SetZoom(map.zoom)));
        let here = map.center;
        assert!(!map.process_action(&MapAction::FlyTo {
            center: here,
            zoom: map.zoom,
        }));
        assert!(map.process_action(&MapAction::SetZoom(99.0)));
        assert!(!map.process_action(&MapAction::ZoomBy(1)));
        assert!(!map.process_action(&MapAction::ZoomAt {
            anchor_dx: 5.0,
            anchor_dy: 2.0,
            dir: 1,
        }));
    }

    #[test]
    fn jump_always_requests_redraw() {
        let mut map = default_core();
        let here = map.center;
        assert!(map.process_action(&MapAction::Jump(here)));
    }

    fn press(map: &mut MapState, action: MapAction, times: usize) {
        for _ in 0..times {
            map.process_action(&action);
        }
    }

    fn view(map: &MapState) -> View3d {
        map.viewport().view3d.expect("3D is on")
    }

    #[test]
    fn entering_eases_from_straight_down_to_the_kept_pitch() {
        let mut map = default_core();
        assert!(!map.is_3d());
        assert!(map.process_action(&MapAction::Toggle3d));
        assert!(map.is_3d());
        assert_eq!(
            view(&map),
            View3d {
                heading: 0.0,
                pitch: 90.0
            }
        );
        assert!(map.easing());
        map.step(0.02);
        let mid = view(&map).pitch;
        assert!(mid < 90.0 && mid > 35.0, "{mid}");
        map.step(1.0);
        assert_eq!(view(&map).pitch, 35.0);
        assert!(!map.easing());
    }

    #[test]
    fn tilt_clamps_between_12_and_80() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Tilt(-1), 100);
        map.step(1.0);
        assert_eq!(view(&map).pitch, 12.0);
        assert!(!map.process_action(&MapAction::Tilt(-1)));
        press(&mut map, MapAction::Tilt(1), 100);
        map.step(1.0);
        assert_eq!(view(&map).pitch, 80.0);
    }

    #[test]
    fn rotate_and_tilt_are_ignored_on_the_flat_map() {
        let mut map = default_core();
        assert!(!map.process_action(&MapAction::Rotate(1)));
        assert!(!map.process_action(&MapAction::Tilt(-1)));
        assert!(!map.is_3d());
        assert!(!map.easing());
        assert_eq!(map.viewport().view3d, None);
    }

    #[test]
    fn rotate_turns_the_heading_by_five_degrees() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        assert!(map.process_action(&MapAction::Rotate(1)));
        press(&mut map, MapAction::Rotate(1), 2);
        map.step(1.0);
        assert_eq!(view(&map).heading, 15.0);
        press(&mut map, MapAction::Rotate(-1), 4);
        map.step(1.0);
        assert_eq!(view(&map).heading, -5.0);
    }

    #[test]
    fn turn_moves_heading_and_pitch_by_any_amount_and_clamps() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        let turn = |heading, pitch| MapAction::Turn { heading, pitch };
        assert!(map.process_action(&turn(-7.2, -4.5)));
        map.step(1.0);
        assert_eq!(
            view(&map),
            View3d {
                heading: -7.2,
                pitch: 30.5
            }
        );
        map.process_action(&turn(0.0, -100.0));
        map.step(1.0);
        assert_eq!(view(&map).pitch, 12.0);
        assert!(!map.process_action(&turn(0.0, -1.0)));
        map.process_action(&turn(0.0, 100.0));
        map.step(1.0);
        assert_eq!(view(&map).pitch, 80.0);
    }

    #[test]
    fn turn_is_ignored_on_the_flat_map() {
        let mut map = default_core();
        let turn = MapAction::Turn {
            heading: 30.0,
            pitch: -10.0,
        };
        assert!(!map.process_action(&turn));
        assert!(!map.is_3d());
        assert_eq!(map.viewport().view3d, None);
    }

    #[test]
    fn leaving_eases_back_to_the_flat_map() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        map.step(1.0);
        assert!(map.process_action(&MapAction::Toggle3d));
        assert!(map.is_3d());
        assert!(map.easing());
        map.step(0.02);
        assert!(map.is_3d());
        map.step(1.0);
        assert!(!map.is_3d());
        assert!(!map.easing());
        assert_eq!(map.viewport().view3d, None);
    }

    #[test]
    fn leaving_turns_to_the_nearest_north() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        let mut v = view(&map);
        while map.is_3d() {
            v = view(&map);
            map.step(0.01);
        }
        assert!((v.heading - 360.0).abs() < 0.5, "{v:?}");
        assert!((v.pitch - 90.0).abs() < 0.5, "{v:?}");
    }

    #[test]
    fn reentering_after_leaving_starts_straight_down_facing_north() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        press(&mut map, MapAction::Tilt(1), 5);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        assert_eq!(
            view(&map),
            View3d {
                heading: 0.0,
                pitch: 90.0
            }
        );
        map.step(1.0);
        assert_eq!(view(&map).pitch, 50.0);
    }

    #[test]
    fn pressing_3_mid_leave_reenters_from_where_the_camera_is() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 4);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        map.step(0.02);
        let mid = view(&map);
        assert!(map.process_action(&MapAction::Toggle3d));
        assert_eq!(view(&map), mid);
        assert!(map.process_action(&MapAction::Rotate(1)));
        map.step(1.0);
        assert!(map.is_3d());
        assert_eq!(view(&map).pitch, 35.0);
        assert!((view(&map).heading - (mid.heading + 5.0)).abs() < 1e-9);
    }

    #[test]
    fn pan_up_moves_away_from_the_viewer() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 18);
        map.step(1.0);
        let before = map.center;
        assert!(map.process_action(&MapAction::PanUp));
        assert!(map.center.lon > before.lon);
        assert!((map.center.lat - before.lat).abs() < 1e-9);
    }

    #[test]
    fn pan_keeps_its_ground_bearing_and_distance_at_any_heading() {
        // (bearing in degrees, ground distance) of one PanUp at `turns` x 5°.
        let pan_up = |turns| {
            let mut map = default_core();
            map.process_action(&MapAction::Toggle3d);
            press(&mut map, MapAction::Rotate(1), turns);
            map.step(1.0);
            let before = map.center;
            map.process_action(&MapAction::PanUp);
            let k = before.lat.to_radians().cos();
            let east = (map.center.lon - before.lon) * k;
            let north = map.center.lat - before.lat;
            (east.atan2(north).to_degrees(), east.hypot(north))
        };
        let (bearing, distance) = pan_up(9);
        let (_, straight) = pan_up(0);
        assert!((bearing - 45.0).abs() < 0.5, "bearing {bearing}");
        assert!((distance / straight - 1.0).abs() < 0.01);
    }

    #[test]
    fn drag_pans_along_the_ground_by_the_heading() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 18);
        map.step(1.0);
        let before = map.center;
        // Dragging the map down pulls the far side toward the viewer.
        map.process_action(&MapAction::PanCells(0, 3));
        assert!(map.center.lon > before.lon);
        assert!((map.center.lat - before.lat).abs() < 1e-9);
    }

    #[test]
    fn drag_keeps_pace_with_the_ground_the_camera_stands_back_from() {
        let drag = |pitch: Option<f64>| {
            let mut map = default_core();
            if let Some(pitch) = pitch {
                map.process_action(&MapAction::Toggle3d);
                map.step(1.0);
                assert_eq!(view(&map).pitch, pitch);
            }
            let before = map.center.lon;
            map.process_action(&MapAction::PanCells(-10, 0));
            map.center.lon - before
        };
        let stand_back_at_90 = || crate::map::render::view3d::stand_back(90.0);
        let flat = drag(None);
        let low = drag(Some(35.0));
        let k = crate::map::render::view3d::stand_back(35.0);
        assert!((k - 1.4).abs() < 1e-9 && stand_back_at_90() == 1.0, "{k}");
        assert!((low / flat - k).abs() < 1e-9, "{low} {flat}");
    }

    #[test]
    fn wheel_zooms_at_the_center_in_3d() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        let before = (map.center, map.zoom);
        assert!(map.process_action(&MapAction::ZoomAt {
            anchor_dx: 20.0,
            anchor_dy: 8.0,
            dir: 1,
        }));
        assert_eq!(map.center, before.0);
        assert!(map.zoom > before.1);
    }
}
