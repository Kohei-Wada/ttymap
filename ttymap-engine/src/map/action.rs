//! `MapAction` enum — map-level commands executed by `MapState`.
//!
//! Produced by the keyboard handler via the keymap lookup; consumed
//! only by `MapState::process_action`. Plugin activation lives outside
//! this enum — widgets register their own activation keys at startup
//! and are invoked directly by the keyboard handler, so `MapAction`
//! never carries UI-widget names.

use serde::{Deserialize, Serialize};

use super::flight::FlyTo;
use crate::geo::LonLat;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MapAction {
    PanUp,
    PanDown,
    PanLeft,
    PanRight,
    PanLeftFast,
    PanRightFast,
    PanUpHalf,
    PanDownHalf,
    /// Zoom by `dir` steps. `+1` = `zoom_in`, `-1` = `zoom_out`; the
    /// integer is `dir * zoom_step` when applied, so larger magnitudes
    /// remain a free axis for future fast-zoom bindings without
    /// adding new variants.
    ZoomBy(i8),
    ZoomToWorld,
    ResetPosition,
    /// Enter or leave the 3D view.
    Toggle3d,
    /// Turn the map, flat or 3D: +1 right, -1 left.
    Rotate(i8),
    /// Turn back to north up.
    FaceNorth,
    /// Pitch the 3D camera: +1 up, toward the horizon; -1 down, toward
    /// straight down.
    Pitch(i8),
    /// A mouse drag by terminal cells. A plain drag pans; a `secondary`
    /// one (right button, or Ctrl + left) turns and tilts the 3D camera,
    /// and turns the flat map. `MapState` decides which.
    Drag {
        dx: i16,
        dy: i16,
        secondary: bool,
    },
    /// Zoom toward a screen anchor — produced by mouse scroll wheel.
    /// The anchor is expressed in cells relative to screen center;
    /// `dir` follows the same convention as [`ZoomBy`] (`+1` zooms
    /// in, `-1` zooms out).
    ZoomAt {
        anchor_dx: f64,
        anchor_dy: f64,
        dir: i8,
    },
    /// Re-centre the map on a specific location.
    Jump(LonLat),
    /// Set any part of the camera in one dispatch, so no frame shows
    /// it half-applied. Produced by `ttymap.map.set_camera{}` from Lua.
    SetCamera(CameraChange),
    /// Fly the camera to a target over time; `id` names the flight in
    /// what [`super::MapState::take_ended`] reports. Produced by
    /// `ttymap.map.fly`.
    Fly {
        id: u64,
        to: FlyTo,
    },
    /// Set the camera at once as follower `id`, which holds the camera
    /// until something else moves an axis it set. Produced by a
    /// `ttymap.map.follow()` handle's `set`.
    Follow {
        id: u64,
        change: CameraChange,
        /// Set at once when something else ends the follower, before
        /// that move, which can override it. Replaces the one before.
        release: Option<Box<CameraChange>>,
    },
    /// Follower `id` lets go of the camera.
    Release(u64),
}

/// What [`MapAction::SetCamera`] changes; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraChange {
    pub lon: Option<f64>,
    pub lat: Option<f64>,
    /// Clamped to the map's zoom range.
    pub zoom: Option<f64>,
    /// Degrees clockwise from north, on the flat map as in 3D.
    pub heading: Option<f64>,
    /// Engine convention, 90 looks straight down. 3D only.
    pub pitch: Option<f64>,
    /// `Some(true)` enters 3D, `Some(false)` leaves it; both ease.
    pub view3d: Option<bool>,
    /// How high the point the 3D camera circles stands; `Some(None)`
    /// goes back to the ground at the center. 3D only.
    pub alt: Option<Option<super::camera::Alt>>,
    /// Metres from the 3D camera to the point it circles: sets the zoom,
    /// past the map's zoom range up to [`super::camera::MAX_DISTANCE_ZOOM`]. 3D only.
    pub distance: Option<f64>,
    /// Horizontal field of view in degrees, clamped to
    /// [`super::camera::MIN_FOV`]..[`super::camera::MAX_FOV`]. 3D only.
    pub fov: Option<f64>,
    /// Degrees the camera banks clockwise. 3D only.
    pub roll: Option<f64>,
    /// A point to face: gives the heading and, in 3D, the pitch. Boxed
    /// to keep a [`MapAction`] small.
    pub look_at: Option<Box<LookAt>>,
}

/// A point a [`CameraChange`] turns the camera to face.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LookAt {
    pub lon: f64,
    pub lat: f64,
    /// Metres up, counted as the camera's own height is: above the
    /// ground under the point it circles (or under an eye), or above the
    /// sea when that height is.
    pub alt: f64,
}

impl CameraChange {
    /// The centre it moves to from `from`, if it moves it.
    pub fn center(&self, from: LonLat) -> Option<LonLat> {
        (self.lon.is_some() || self.lat.is_some()).then(|| LonLat {
            lon: self.lon.unwrap_or(from.lon),
            lat: self.lat.unwrap_or(from.lat),
        })
    }
}

impl MapAction {
    /// Human-readable label used by the command palette and the help
    /// overlay. Mouse-only variants (`Drag`, `ZoomAt`) return
    /// `""` since they are not exposed in UI listings. `label()` is
    /// the single source of truth; keep exhaustive so adding a
    /// variant triggers a compile error here.
    pub fn label(&self) -> &'static str {
        match self {
            MapAction::PanUp => "Pan up",
            MapAction::PanDown => "Pan down",
            MapAction::PanLeft => "Pan left",
            MapAction::PanRight => "Pan right",
            MapAction::PanLeftFast => "Pan left (fast)",
            MapAction::PanRightFast => "Pan right (fast)",
            MapAction::PanUpHalf => "Pan up (half)",
            MapAction::PanDownHalf => "Pan down (half)",
            MapAction::ZoomBy(1) => "Zoom in",
            MapAction::ZoomBy(-1) => "Zoom out",
            MapAction::ZoomBy(_) => "",
            MapAction::ZoomToWorld => "Zoom to world",
            MapAction::ResetPosition => "Reset position",
            MapAction::Toggle3d => "3D view",
            MapAction::Rotate(-1) => "Rotate left",
            MapAction::Rotate(1) => "Rotate right",
            MapAction::FaceNorth => "North up",
            MapAction::Pitch(1) => "Pitch toward the horizon (3D)",
            MapAction::Pitch(-1) => "Pitch toward straight down (3D)",
            MapAction::Rotate(_) | MapAction::Pitch(_) => "",
            MapAction::Drag { .. }
            | MapAction::ZoomAt { .. }
            | MapAction::Jump(_)
            | MapAction::SetCamera(_)
            | MapAction::Fly { .. }
            | MapAction::Follow { .. }
            | MapAction::Release(_) => "",
        }
    }

    /// Every `MapAction` variant surfaced in UI listings (command palette,
    /// help overlay). Excludes mouse-only variants. Adding a new
    /// keymap-bindable variant means adding it here.
    pub fn all_listed() -> &'static [MapAction] {
        &[
            MapAction::PanLeft,
            MapAction::PanRight,
            MapAction::PanUp,
            MapAction::PanDown,
            MapAction::PanLeftFast,
            MapAction::PanRightFast,
            MapAction::PanUpHalf,
            MapAction::PanDownHalf,
            MapAction::ZoomBy(1),
            MapAction::ZoomBy(-1),
            MapAction::ZoomToWorld,
            MapAction::ResetPosition,
            MapAction::Toggle3d,
            MapAction::Rotate(-1),
            MapAction::Rotate(1),
            MapAction::FaceNorth,
            MapAction::Pitch(1),
            MapAction::Pitch(-1),
        ]
    }

    /// Stable, snake_case name `ttymap.keymap.set` takes (e.g.
    /// `ttymap.keymap.set("pan_left", { "h", "Left" })`). Mouse-only
    /// variants and `Jump` return `""` since they cannot be rebound.
    /// Exhaustive so adding a variant is a compile error.
    pub fn config_name(&self) -> &'static str {
        match self {
            MapAction::PanUp => "pan_up",
            MapAction::PanDown => "pan_down",
            MapAction::PanLeft => "pan_left",
            MapAction::PanRight => "pan_right",
            MapAction::PanLeftFast => "pan_left_fast",
            MapAction::PanRightFast => "pan_right_fast",
            MapAction::PanUpHalf => "pan_up_half",
            MapAction::PanDownHalf => "pan_down_half",
            MapAction::ZoomBy(1) => "zoom_in",
            MapAction::ZoomBy(-1) => "zoom_out",
            MapAction::ZoomBy(_) => "",
            MapAction::ZoomToWorld => "zoom_to_world",
            MapAction::ResetPosition => "reset_position",
            MapAction::Toggle3d => "toggle_3d",
            MapAction::Rotate(-1) => "rotate_left",
            MapAction::Rotate(1) => "rotate_right",
            MapAction::FaceNorth => "north_up",
            MapAction::Pitch(1) => "pitch_up",
            MapAction::Pitch(-1) => "pitch_down",
            MapAction::Rotate(_) | MapAction::Pitch(_) => "",
            MapAction::Drag { .. }
            | MapAction::ZoomAt { .. }
            | MapAction::Jump(_)
            | MapAction::SetCamera(_)
            | MapAction::Fly { .. }
            | MapAction::Follow { .. }
            | MapAction::Release(_) => "",
        }
    }

    /// Reverse of [`config_name`]: resolve a keymap name back to its
    /// `MapAction`. Only listed (rebindable) variants match; unknown
    /// names yield `None`.
    pub fn from_config_name(name: &str) -> Option<MapAction> {
        Self::all_listed()
            .iter()
            .find(|a| a.config_name() == name)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view3d_config_names_round_trip() {
        for (name, action, label) in [
            ("toggle_3d", MapAction::Toggle3d, "3D view"),
            ("rotate_left", MapAction::Rotate(-1), "Rotate left"),
            ("rotate_right", MapAction::Rotate(1), "Rotate right"),
            ("north_up", MapAction::FaceNorth, "North up"),
            (
                "pitch_up",
                MapAction::Pitch(1),
                "Pitch toward the horizon (3D)",
            ),
            (
                "pitch_down",
                MapAction::Pitch(-1),
                "Pitch toward straight down (3D)",
            ),
        ] {
            assert_eq!(MapAction::from_config_name(name), Some(action.clone()));
            assert_eq!(action.config_name(), name);
            assert_eq!(action.label(), label);
        }
    }
}
