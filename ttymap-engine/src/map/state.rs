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
        let before = (self.center, self.zoom);
        self.apply(action);
        // `Jump` always redraws, even onto the current centre.
        matches!(action, MapAction::Jump(_)) || (self.center, self.zoom) != before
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
            MapAction::Toggle3d | MapAction::Rotate(_) | MapAction::Tilt(_) => {}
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
            view3d: None,
        }
    }

    fn pan(&mut self, step: f64, dlon: f64, dlat: f64) {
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

        self.center.lon -= dx as f64 * 2.0 * lon_per_px;
        self.center.lat += dy as f64 * 4.0 * lat_per_px;
        self.center = geo::normalize(self.center);
    }

    /// Zoom in/out by a delta amount.
    pub fn zoom_by(&mut self, delta: f64) {
        self.zoom = (self.zoom + delta).clamp(self.min_zoom, self.max_zoom);
    }

    /// Zoom towards a screen position (in terminal cells relative to center).
    /// Keeps the point under the cursor fixed on screen.
    pub fn zoom_towards(&mut self, dx_cells: f64, dy_cells: f64, delta: f64) {
        let old_zoom = self.zoom;
        self.zoom_by(delta);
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
}
