use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::action::{CameraChange, MapAction};
use super::camera::{Held, Orbit, SINK_DISTANCES, View3d, stand_back};
use super::flight::{self, Flight, FlyTo};
use super::render::frame::MapFrame;
use super::render::view3d::Lens;
use crate::geo::{self, LonLat};

/// Snapshot of the visible map region handed to the render pipeline:
/// where the camera is pointing (`center`, `zoom`, `heading`) and the
/// canvas dimensions that frame it. Produced by [`MapState::viewport`] and
/// wrapped in `EngineCommand::Draw` for the render thread to consume.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Viewport {
    pub center: LonLat,
    pub zoom: f64,
    pub width: usize,
    pub height: usize,
    /// Degrees clockwise from north the top of the flat map faces. In
    /// 3D the heading of `view3d` is drawn.
    pub heading: f64,
    pub view3d: Option<View3d>,
    /// How many times taller than wide a dot is on screen: 1 when a
    /// cell is twice as tall as wide.
    #[serde(default = "square")]
    pub aspect: f64,
    /// The 3D camera's height held through a pan, which `view3d` does
    /// not show.
    #[serde(default)]
    pub hold: Option<Held>,
}

fn square() -> f64 {
    1.0
}

const HEADING_STEP: f64 = 5.0;
const PITCH_STEP: f64 = 3.0;
/// Degrees a drag across the whole map turns the camera.
const TURN_PER_WIDTH: f64 = 360.0;
/// Degrees a drag down the whole map tilts it.
const TILT_PER_HEIGHT: f64 = 90.0;

/// Who moves the camera: the user (keys, mouse, and one-off moves
/// from Lua), a flight, or a follower set by Lua.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    User,
    Flight,
    Follow,
}

/// How a flight or a follower let go of the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The flight arrived.
    Done,
    /// Something else moved an axis it drove, or another flight or
    /// follower took the camera.
    Cancelled,
}

/// A mouse move a follower that takes the mouse gets instead of the map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FollowMouse {
    /// Wheel notches, `+1` toward the map (zoom in).
    Wheel(i8),
    /// Degrees a drag turns the heading and tilts the pitch (Lua's,
    /// toward the horizon), as the secondary drag turns the 3D map.
    Drag { turn: f64, tilt: f64 },
}

/// The parts of the camera a move touches.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Axes {
    center: bool,
    zoom: bool,
    heading: bool,
    pitch: bool,
}

impl Axes {
    fn of_change(change: &CameraChange) -> Self {
        Axes {
            center: change.lon.is_some() || change.lat.is_some(),
            zoom: change.zoom.is_some() || change.distance.is_some(),
            heading: change.heading.is_some() || change.look_at.is_some(),
            pitch: change.pitch.is_some() || change.view3d.is_some() || change.look_at.is_some(),
        }
    }

    /// What `action` touches, `flat` on the flat map.
    fn of(action: &MapAction, flat: bool) -> Self {
        let none = Axes::default();
        match action {
            MapAction::PanUp
            | MapAction::PanDown
            | MapAction::PanLeft
            | MapAction::PanRight
            | MapAction::PanLeftFast
            | MapAction::PanRightFast
            | MapAction::PanUpHalf
            | MapAction::PanDownHalf
            | MapAction::Jump(_)
            | MapAction::Drag {
                secondary: false, ..
            } => Axes {
                center: true,
                ..none
            },
            MapAction::ZoomBy(_) | MapAction::ZoomToWorld => Axes { zoom: true, ..none },
            // In 3D the wheel zooms at the center.
            MapAction::ZoomAt { .. } => Axes {
                center: flat,
                zoom: true,
                ..none
            },
            MapAction::ResetPosition => Axes {
                center: true,
                zoom: true,
                ..none
            },
            MapAction::Rotate(_) | MapAction::FaceNorth => Axes {
                heading: true,
                ..none
            },
            MapAction::Pitch(_) | MapAction::Toggle3d => Axes {
                pitch: true,
                ..none
            },
            MapAction::Drag {
                secondary: true, ..
            } => Axes {
                heading: true,
                pitch: true,
                ..none
            },
            MapAction::SetCamera(change) => Self::of_change(change),
            MapAction::Fly { .. } | MapAction::Follow { .. } | MapAction::Release(_) => none,
        }
    }

    fn meets(self, other: Axes) -> bool {
        (self.center && other.center)
            || (self.zoom && other.zoom)
            || (self.heading && other.heading)
            || (self.pitch && other.pitch)
    }

    fn with(self, other: Axes) -> Self {
        Axes {
            center: self.center || other.center,
            zoom: self.zoom || other.zoom,
            heading: self.heading || other.heading,
            pitch: self.pitch || other.pitch,
        }
    }
}

enum Owner {
    User,
    Flight(u64, Flight),
    /// The axes the follower has set, and its release.
    Follow(u64, Axes, CameraChange),
}

/// Metres the eye of a camera put back on the ground may move.
const SETTLE_JUMP_M: f64 = 1.0;

/// How long the map rests after a pan before the move has ended.
const HOLD_QUIET: Duration = Duration::from_millis(400);

/// A 3D camera held at its height through a pan.
struct Hold {
    held: Held,
    /// When the last pan came.
    last: Instant,
    /// Moves that came before the frame of the held camera was in:
    /// they wait for it, so that they start from the camera put back on
    /// the ground where it stood.
    waiting: Vec<MapAction>,
    /// The camera found no ground to circle: it stays held until the
    /// next move.
    parked: bool,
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
    aspect: f64,
    // Remembered for `ResetPosition`.
    initial_lon: f64,
    initial_lat: f64,
    initial_zoom: Option<f64>,
    // Zoom control bounds.
    zoom_step: f64,
    max_zoom: f64,
    orbit: Orbit,
    owner: Owner,
    /// Flights and followers that let go since the last `take_ended`.
    ended: Vec<(u64, Ended)>,
    /// Followers that ended: their sets still queued are stale.
    retired: HashSet<u64>,
    hold: Option<Hold>,
    /// How far held moves left the zoom and the engine's pitch from
    /// those the user chose.
    away: Option<(f64, f64)>,
    /// The latest frame drawn.
    drawn: Option<Arc<MapFrame>>,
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
            aspect: 1.0,
            initial_lon: opts.initial_lon,
            initial_lat: opts.initial_lat,
            initial_zoom: opts.initial_zoom,
            zoom_step: opts.zoom_step,
            max_zoom: opts.max_zoom,
            orbit: Orbit::new(),
            owner: Owner::User,
            ended: Vec::new(),
            retired: HashSet::new(),
            hold: None,
            away: None,
            drawn: None,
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
    ///
    /// A flight or follower holds the camera until it ends: a flight
    /// when it arrives, either when another flight or follower takes
    /// the camera, or when any other move, the user's or Lua's
    /// `set_camera` / `jump`, touches an axis it drives. A flight drives
    /// the centre and zoom, the heading when it turns, and the pitch
    /// when it tilts in 3D; a follower the axes it has set. A move on
    /// other axes leaves it flying: turning the map during a flight that
    /// only pans turns it.
    pub fn process_action(&mut self, action: &MapAction) -> bool {
        if let Some(hold) = &self.hold
            && (!hold.waiting.is_empty() || !Self::pans(action))
        {
            if hold.parked {
                if Self::places(action) {
                    self.hold = None;
                }
            } else if !self.shows_settle() {
                if let Some(hold) = &mut self.hold {
                    hold.waiting.push(action.clone());
                    // Redrawn with the ground to settle on.
                    return !std::mem::replace(&mut hold.held.settle, true);
                }
            } else {
                self.let_go();
            }
        }
        match action {
            MapAction::Fly { id, to } => return self.fly(*id, to),
            MapAction::Follow {
                id,
                change,
                release,
            } => return self.follow(*id, change, release.as_deref()),
            MapAction::Release(id) => {
                self.retired.insert(*id);
                if self.owner_id() == Some(*id) {
                    self.owner = Owner::User;
                }
                return false;
            }
            _ => {}
        }
        let from = self.center;
        let axes = Axes::of(action, self.orbit.view().is_none());
        if Self::pans(action) {
            self.keep_height();
        } else if axes.zoom || axes.pitch || Self::places(action) {
            self.away = None;
        }
        let released = self.driven().meets(axes) && self.end(Ended::Cancelled);
        let moved = match action {
            MapAction::Toggle3d => self.orbit.toggle(),
            MapAction::Rotate(dir) => self.orbit.turn(f64::from(*dir) * HEADING_STEP, 0.0),
            MapAction::FaceNorth => self.orbit.face_north(),
            // Up, toward the horizon, lowers the engine's pitch.
            MapAction::Pitch(dir) => self.orbit.turn(0.0, -f64::from(*dir) * PITCH_STEP),
            MapAction::Drag {
                dx,
                dy,
                secondary: true,
            } if self.orbit.steering() => {
                let (turn, tilt) = self.drag_degrees(*dx, *dy);
                self.orbit.turn(turn, -tilt)
            }
            MapAction::Drag {
                dx,
                secondary: true,
                ..
            } if self.orbit.view().is_none() => {
                let (turn, _) = self.drag_degrees(*dx, 0);
                self.orbit.turn(turn, 0.0)
            }
            MapAction::SetCamera(change) => self.set(change),
            _ => {
                let before = (self.center, self.zoom);
                self.apply(action);
                // `Jump` always redraws, even onto the current centre.
                matches!(action, MapAction::Jump(_)) || (self.center, self.zoom) != before
            }
        };
        if Self::pans(action) {
            self.come_back(from);
        }
        moved || released
    }

    /// Bring the zoom and the pitch held moves left back toward those
    /// the user chose, as the map moves on from `from`: as a held
    /// camera's pivot comes down.
    fn come_back(&mut self, from: LonLat) {
        let (Some((zoom, pitch)), Some(view)) = (self.away, self.orbit.view()) else {
            return;
        };
        let k = self.center.lat.to_radians().cos();
        let dlon = (self.center.lon - from.lon + 540.0).rem_euclid(360.0) - 180.0;
        let degrees = (dlon * k).hypot(self.center.lat - from.lat);
        let moved = degrees * geo::EARTH_CIRCUMFERENCE_M / 360.0;
        let dist = 2f64.powf(
            super::camera::zoom_for_distance(self.center.lat, 1.0, self.width, view.pitch)
                - self.zoom,
        );
        let keep = (-moved / (SINK_DISTANCES * dist)).exp();
        self.zoom -= zoom * (1.0 - keep);
        self.orbit.set(&CameraChange {
            pitch: Some(view.pitch - pitch * (1.0 - keep)),
            ..CameraChange::default()
        });
        self.away = Some((zoom * keep, pitch * keep));
    }

    fn set(&mut self, change: &CameraChange) -> bool {
        let aimed = change.look_at.as_deref().map(|at| {
            let from = change.center(self.center).unwrap_or(self.center);
            let alt = change.alt.unwrap_or(self.orbit.alt());
            let (heading, pitch) = super::camera::aim(from, alt.map_or(0.0, |a| a.m), at);
            CameraChange {
                heading: heading.or(change.heading),
                pitch: Some(pitch),
                ..change.clone()
            }
        });
        let change = aimed.as_ref().unwrap_or(change);
        let turned = self.orbit.set(change);
        self.set_view(change) || turned
    }

    fn fly(&mut self, id: u64, to: &FlyTo) -> bool {
        self.end(Ended::Cancelled);
        let steering = self.orbit.steering();
        let from = flight::From {
            center: self.center,
            zoom: self.zoom,
            heading: self.orbit.heading().rem_euclid(360.0),
            pitch: self.orbit.view().filter(|_| steering).map(|v| v.pitch),
            lens: self
                .orbit
                .view()
                .filter(|_| steering)
                .map(|v| (v.fov, v.roll)),
        };
        let heading = match to.turn {
            Some(turn) => Some((from.heading + turn).rem_euclid(360.0)),
            None => to.change.heading,
        };
        let mode = to.change.view3d.unwrap_or(steering);
        if mode != steering {
            self.orbit.set(&CameraChange {
                heading,
                pitch: to.change.pitch,
                fov: to.change.fov,
                roll: to.change.roll,
                view3d: Some(mode),
                ..CameraChange::default()
            });
        }
        let tilts =
            to.change.pitch.is_some() || to.change.fov.is_some() || to.change.roll.is_some();
        let turns = mode == steering && (heading.is_some() || (mode && tilts));
        self.owner = Owner::Flight(id, Flight::new(from, to, turns));
        true
    }

    fn follow(&mut self, id: u64, change: &CameraChange, release: Option<&CameraChange>) -> bool {
        let mut released = false;
        match self.owner {
            Owner::Follow(held, ..) if held == id => {}
            _ if !self.retired.contains(&id) => {
                released = self.end(Ended::Cancelled);
                self.owner = Owner::Follow(id, Axes::default(), CameraChange::default());
            }
            _ => return false,
        }
        if let Owner::Follow(_, axes, held) = &mut self.owner {
            *axes = axes.with(Axes::of_change(change));
            if let Some(release) = release {
                *held = release.clone();
            }
        }
        self.set(change) || released
    }

    /// Degrees a drag of `dx`, `dy` cells turns the heading and tilts
    /// the pitch toward the horizon. The view follows the hand: drag right
    /// swings the scene right, drag up lays it down toward the horizon.
    fn drag_degrees(&self, dx: i16, dy: i16) -> (f64, f64) {
        let (cols, rows) = (self.width as f64 / 2.0, self.height as f64 / 4.0);
        (
            -f64::from(dx) * TURN_PER_WIDTH / cols,
            -f64::from(dy) * TILT_PER_HEIGHT / rows,
        )
    }

    /// The follower holding the camera and what the mouse `action` is to
    /// it, when `action` is a drag or the wheel.
    pub fn follower_mouse(&self, action: &MapAction) -> Option<(u64, FollowMouse)> {
        let Owner::Follow(id, ..) = self.owner else {
            return None;
        };
        let mouse = match *action {
            MapAction::ZoomAt { dir, .. } => FollowMouse::Wheel(dir),
            MapAction::Drag { dx, dy, .. } => {
                let (turn, tilt) = self.drag_degrees(dx, dy);
                FollowMouse::Drag { turn, tilt }
            }
            _ => return None,
        };
        Some((id, mouse))
    }

    fn owner_id(&self) -> Option<u64> {
        match self.owner {
            Owner::User => None,
            Owner::Flight(id, _) | Owner::Follow(id, ..) => Some(id),
        }
    }

    /// The axes the flight or follower holding the camera drives.
    fn driven(&self) -> Axes {
        match &self.owner {
            Owner::User => Axes::default(),
            Owner::Flight(_, flight) => Axes {
                center: true,
                zoom: true,
                heading: flight.turns_heading(),
                pitch: flight.turns_pitch(),
            },
            Owner::Follow(_, axes, _) => *axes,
        }
    }

    /// Hand the camera back to the user, reporting how the flight or
    /// follower holding it ended.
    /// Returns whether a follower's release moved the camera.
    fn end(&mut self, how: Ended) -> bool {
        match std::mem::replace(&mut self.owner, Owner::User) {
            Owner::User => false,
            Owner::Flight(id, _) => {
                self.ended.push((id, how));
                false
            }
            Owner::Follow(id, _, release) => {
                self.ended.push((id, how));
                self.retired.insert(id);
                self.set(&release)
            }
        }
    }

    /// Who moves the camera now.
    pub fn driver(&self) -> Driver {
        match self.owner {
            Owner::User => Driver::User,
            Owner::Flight(..) => Driver::Flight,
            Owner::Follow(..) => Driver::Follow,
        }
    }

    /// The flights and followers that ended since the last call, by id.
    pub fn take_ended(&mut self) -> Vec<(u64, Ended)> {
        std::mem::take(&mut self.ended)
    }

    /// Centre and zoom of a [`CameraChange`]. Returns whether they moved.
    fn set_view(&mut self, change: &CameraChange) -> bool {
        let before = (self.center, self.zoom);
        if let Some(center) = change.center(self.center) {
            self.center = geo::normalize(center);
        }
        if let Some(z) = change.zoom {
            self.zoom = z.clamp(self.min_zoom, self.max_zoom);
        }
        if let (Some(m), Some(view)) = (change.distance, self.orbit.view())
            && m > 0.0
        {
            let z = super::camera::zoom_for_distance(self.center.lat, m, self.width, view.pitch);
            self.zoom = z.clamp(
                self.min_zoom,
                super::camera::MAX_DISTANCE_ZOOM.max(self.max_zoom),
            );
        }
        (self.center, self.zoom) != before
    }

    /// The 3D view being drawn, including while easing out of it.
    pub fn view3d(&self) -> Option<View3d> {
        self.orbit.view()
    }

    /// Whether 3D is on and not on its way out: what Lua sees as mode "3d".
    pub fn mode_3d(&self) -> bool {
        self.orbit.steering()
    }

    /// Whether the camera is still moving toward its target: easing
    /// its heading or pitch, or flying.
    pub fn easing(&self) -> bool {
        self.orbit.easing() || matches!(self.owner, Owner::Flight(..))
    }

    /// Whether `action` pans the map.
    fn pans(action: &MapAction) -> bool {
        match action {
            MapAction::PanUp
            | MapAction::PanDown
            | MapAction::PanLeft
            | MapAction::PanRight
            | MapAction::PanLeftFast
            | MapAction::PanRightFast
            | MapAction::PanUpHalf
            | MapAction::PanDownHalf => true,
            MapAction::Drag { secondary, .. } => !secondary,
            _ => false,
        }
    }

    /// Whether `action` puts the camera somewhere else than where it is.
    fn places(action: &MapAction) -> bool {
        matches!(
            action,
            MapAction::Toggle3d
                | MapAction::Jump(_)
                | MapAction::SetCamera(_)
                | MapAction::Fly { .. }
                | MapAction::Follow { .. }
                | MapAction::ResetPosition
                | MapAction::ZoomToWorld
        )
    }

    /// Hold the 3D camera's height through a pan, from the frame of the
    /// camera at rest when the move begins. A camera put off the ground,
    /// a follower's or a flight's keeps its own.
    fn keep_height(&mut self) {
        let now = Instant::now();
        if let Some(hold) = &mut self.hold {
            (hold.last, hold.parked, hold.held.settle) = (now, false, false);
            return;
        }
        let Some(view) = self.orbit.view() else {
            return;
        };
        if !self.orbit.steering()
            || self.orbit.easing()
            || view.alt.is_some()
            || self.owner_id().is_some()
        {
            return;
        }
        let Some(lens) = self.shown().filter(|l| l.held().is_none() && !l.placed()) else {
            return;
        };
        let (m, lift) = lens.pivot();
        self.hold = Some(Hold {
            held: Held {
                m: f64::from(m),
                lift: f64::from(lift),
                settle: false,
            },
            last: now,
            waiting: Vec::new(),
            parked: false,
        });
    }

    /// The lens of the latest frame, if it shows the camera as it is,
    /// drawn in 3D over terrain.
    fn shown(&self) -> Option<Lens> {
        let frame = self.drawn.as_ref()?;
        let current = frame.center == self.center
            && frame.zoom == self.zoom
            && frame.view3d == self.orbit.view();
        let lens = Lens::new(
            frame.center,
            frame.zoom,
            frame.view3d.filter(|_| current)?,
            frame.relief.clone()?,
        );
        Some(lens)
    }

    /// Whether the latest frame shows the camera as it is held, with
    /// the ground to put it back on.
    fn shows_settle(&self) -> bool {
        let held = self.hold.as_ref().map(|h| h.held);
        held.is_some_and(|h| h.settle) && self.shown().is_some_and(|l| l.held() == held)
    }

    /// Take in the frame `frame` the engine drew.
    pub fn drawn(&mut self, frame: Arc<MapFrame>) {
        self.drawn = Some(frame);
    }

    /// End a held move, from the frame of the camera as it is held: the
    /// camera stays where it is and circles the ground at the center of
    /// the screen, at the zoom and pitch that stand it there. Where it
    /// finds no ground, or none it could stand over without a jump, it
    /// stays held until a pan, or a move that puts the camera somewhere
    /// else.
    fn let_go(&mut self) {
        let settled = self.shown().and_then(|l| l.settle());
        match settled.filter(|s| s.jump.abs() < SETTLE_JUMP_M) {
            Some(s) => {
                self.hold = None;
                let (zoom, pitch) = self.away.unwrap_or_default();
                let now = self.orbit.view().map_or(s.pitch, |v| v.pitch);
                self.away = Some((zoom + s.zoom - self.zoom, pitch + s.pitch - now));
                self.center = s.center;
                self.zoom = s.zoom;
                self.orbit.set(&CameraChange {
                    pitch: Some(s.pitch),
                    ..CameraChange::default()
                });
            }
            None => {
                if let Some(hold) = &mut self.hold {
                    hold.parked = true;
                }
            }
        }
    }

    /// Whether a pan holds the camera, its move not yet put back on the
    /// ground.
    pub fn holding(&self) -> bool {
        self.hold.as_ref().is_some_and(|h| !h.parked)
    }

    /// When a held move ends, if no move comes before.
    pub fn hold_due(&self) -> Option<Instant> {
        let hold = self.hold.as_ref()?;
        (!hold.parked && hold.waiting.is_empty() && !hold.held.settle)
            .then(|| hold.last + HOLD_QUIET)
    }

    /// End a held move once the pans have rested by `now` or a move
    /// waits: first ask for a frame with the ground to settle on, then,
    /// once it is in, settle. Whether to draw.
    pub fn step_hold(&mut self, now: Instant) -> bool {
        let Some(hold) = &mut self.hold else {
            return false;
        };
        let due = !hold.parked && (!hold.waiting.is_empty() || now >= hold.last + HOLD_QUIET);
        if !due {
            return false;
        }
        if !hold.held.settle {
            hold.held.settle = true;
            return true;
        }
        if !self.shows_settle() {
            return false;
        }
        let waiting = self.hold.as_mut().map(|h| std::mem::take(&mut h.waiting));
        self.let_go();
        for action in waiting.unwrap_or_default() {
            self.process_action(&action);
        }
        true
    }

    /// Move the camera on by `dt` seconds: ease toward its target and fly.
    pub fn step(&mut self, dt: f64) {
        self.orbit.step(dt);
        let Owner::Flight(id, flight) = &mut self.owner else {
            return;
        };
        let id = *id;
        let (at, arrived) = flight.advance(dt);
        self.set(&CameraChange {
            lon: Some(at.center.lon),
            lat: Some(at.center.lat),
            zoom: Some(at.zoom),
            heading: at.heading,
            pitch: at.pitch,
            fov: at.fov,
            roll: at.roll,
            ..CameraChange::default()
        });
        if arrived {
            self.owner = Owner::User;
            self.ended.push((id, Ended::Done));
        }
    }

    /// Turn a (right, up) screen direction into (east, north).
    fn to_world(&self, right: f64, up: f64) -> (f64, f64) {
        let Some((s, c)) = geo::heading_sin_cos(self.orbit.heading()) else {
            return (right, up);
        };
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
            MapAction::Drag { dx, dy, .. } => self.pan_by_cells(*dx, *dy),
            MapAction::ZoomAt {
                anchor_dx,
                anchor_dy,
                dir,
            } => self.zoom_towards(*anchor_dx, *anchor_dy, f64::from(*dir) * self.zoom_step),
            MapAction::Jump(loc) => self.jump_to(*loc),
            MapAction::Toggle3d
            | MapAction::Rotate(_)
            | MapAction::FaceNorth
            | MapAction::Pitch(_)
            | MapAction::SetCamera(_)
            | MapAction::Fly { .. }
            | MapAction::Follow { .. }
            | MapAction::Release(_) => {
                unreachable!("handled by process_action")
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

    /// Draw for dots `aspect` times taller than wide; anything else than
    /// a positive finite ratio draws them square.
    pub fn set_aspect(&mut self, aspect: f64) {
        self.aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            1.0
        };
    }

    pub fn viewport(&self) -> Viewport {
        Viewport {
            center: self.center,
            zoom: self.zoom,
            width: self.width,
            height: self.height,
            heading: self.orbit.heading(),
            view3d: self.orbit.view(),
            aspect: self.aspect,
            hold: self.hold.as_ref().map(|h| h.held),
        }
    }

    fn pan(&mut self, step: f64, dlon: f64, dlat: f64) {
        let (dlon, dlat) = if geo::heading_sin_cos(self.orbit.heading()).is_some() {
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
        // Each cell = 2 braille pixels wide, 4 braille pixels tall,
        // each pixel `aspect` times taller than wide.
        let tile_size = geo::tile_size_at_zoom(self.zoom);
        let z = geo::base_zoom(self.zoom);
        let n = (1u64 << z) as f64;

        // Degrees per pixel
        let lon_per_px = 360.0 / (n * tile_size);
        let lat_per_px = 360.0 / (n * tile_size) * self.center.lat.to_radians().cos();

        let (east, north) = self.to_world(-f64::from(dx) * 2.0, f64::from(dy) * 4.0 * self.aspect);
        // The tilted camera stands back, so the ground draws smaller under the pointer.
        let k = self
            .orbit
            .view()
            .map_or(1.0, |v| stand_back(v.pitch) * v.wider());
        self.center.lon += east * lon_per_px * k;
        self.center.lat += north * lat_per_px * k;
        self.center = geo::normalize(self.center);
    }

    /// Zoom by `delta`, within the map's zoom range, or no farther out
    /// of it where a held move left the camera.
    pub fn zoom_by(&mut self, delta: f64) {
        let (lo, hi) = (self.min_zoom.min(self.zoom), self.max_zoom.max(self.zoom));
        self.zoom = (self.zoom + delta).clamp(lo, hi);
    }

    /// Zoom towards a screen position (in terminal cells relative to center).
    /// Keeps the point under the cursor fixed on screen; in 3D it zooms at
    /// the center.
    pub fn zoom_towards(&mut self, dx_cells: f64, dy_cells: f64, delta: f64) {
        let old_zoom = self.zoom;
        self.zoom_by(delta);
        if self.orbit.view().is_some() {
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

    fn zoom_to(zoom: f64) -> MapAction {
        MapAction::SetCamera(CameraChange {
            zoom: Some(zoom),
            ..CameraChange::default()
        })
    }

    #[test]
    fn set_camera_clamps_zoom_into_allowed_range() {
        let mut map = default_core();
        map.process_action(&zoom_to(99.0));
        assert!((map.zoom - map.max_zoom).abs() < f64::EPSILON);
        map.process_action(&zoom_to(-99.0));
        assert!((map.zoom - map.min_zoom).abs() < f64::EPSILON);
    }

    #[test]
    fn set_camera_sets_centre_and_zoom_atomically() {
        let mut map = default_core();
        let target = LonLat {
            lon: 139.7595,
            lat: 35.6828,
        };
        map.process_action(&MapAction::SetCamera(CameraChange {
            lon: Some(target.lon),
            lat: Some(target.lat),
            zoom: Some(99.0),
            ..CameraChange::default()
        }));
        assert!((map.center.lon - target.lon).abs() < 1e-9);
        assert!((map.center.lat - target.lat).abs() < 1e-9);
        assert!((map.zoom - map.max_zoom).abs() < f64::EPSILON);
    }

    #[test]
    fn a_distance_zooms_past_the_maps_range_and_alt_lasts_until_3d_ends() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        map.process_action(&MapAction::SetCamera(CameraChange {
            distance: Some(30.0),
            alt: Some(Some(super::super::camera::Alt {
                m: 1500.0,
                sea: true,
                eye: false,
            })),
            ..CameraChange::default()
        }));
        assert!(map.zoom > map.max_zoom, "{}", map.zoom);
        let view = map.view3d().expect("3d");
        assert_eq!(view.alt.map(|a| a.m), Some(1500.0));
        let back =
            super::super::camera::zoom_for_distance(map.center.lat, 30.0, map.width, view.pitch);
        assert!((map.zoom - back).abs() < 1e-9);
        map.process_action(&MapAction::SetCamera(CameraChange {
            distance: Some(1e-6),
            ..CameraChange::default()
        }));
        assert_eq!(map.zoom, super::super::camera::MAX_DISTANCE_ZOOM);
        map.process_action(&MapAction::Toggle3d);
        assert_eq!(map.view3d().map(|v| v.alt), Some(None));
    }

    #[test]
    fn set_camera_heading_and_pitch_apply_at_once_in_3d() {
        let mut map = default_core();
        let aim = MapAction::SetCamera(CameraChange {
            heading: Some(350.0),
            pitch: Some(50.0),
            ..CameraChange::default()
        });
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        assert!(map.process_action(&aim));
        assert!(!map.easing());
        let v = view(&map);
        assert_eq!((v.compass_heading(), v.pitch), (350.0, 50.0));
        assert!(!map.process_action(&aim));
    }

    #[test]
    fn moving_the_center_does_not_stop_the_easing() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        map.step(0.01);
        let pan = MapAction::SetCamera(CameraChange {
            lon: Some(13.5),
            lat: Some(52.5),
            ..CameraChange::default()
        });
        assert!(map.process_action(&pan));
        assert!(map.easing());
        map.step(1.0);
        assert_eq!(view(&map).pitch, 35.0);
    }

    #[test]
    fn set_camera_eases_into_3d_at_the_given_view() {
        let mut map = default_core();
        assert!(map.process_action(&MapAction::SetCamera(CameraChange {
            heading: Some(270.0),
            pitch: Some(-5.0),
            view3d: Some(true),
            ..CameraChange::default()
        })));
        assert_eq!(view(&map).pitch, 90.0);
        assert!(map.easing());
        map.step(1.0);
        let v = view(&map);
        assert_eq!((v.heading, v.pitch), (-90.0, 0.0));
        // Leaving eases out like the 3 key.
        assert!(map.process_action(&MapAction::SetCamera(CameraChange {
            view3d: Some(false),
            ..CameraChange::default()
        })));
        assert!(map.easing());
        map.step(1.0);
        assert_eq!(map.view3d(), None);
    }

    #[test]
    fn process_action_reports_whether_view_changed() {
        let mut map = default_core();
        assert!(map.process_action(&MapAction::PanRight));
        assert!(map.process_action(&pan(3, -2)));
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
        assert!(!map.process_action(&pan(0, 0)));
        assert!(!map.process_action(&zoom_to(map.zoom)));
        let here = map.center;
        assert!(!map.process_action(&MapAction::SetCamera(CameraChange {
            lon: Some(here.lon),
            lat: Some(here.lat),
            zoom: Some(map.zoom),
            ..CameraChange::default()
        })));
        assert!(map.process_action(&zoom_to(99.0)));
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

    fn pan(dx: i16, dy: i16) -> MapAction {
        MapAction::Drag {
            dx,
            dy,
            secondary: false,
        }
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
        assert!(map.view3d().is_none());
        assert!(map.process_action(&MapAction::Toggle3d));
        assert!(map.view3d().is_some());
        assert_eq!(
            view(&map),
            View3d {
                heading: 0.0,
                pitch: 90.0,
                alt: None,
                ..View3d::default()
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
    fn pitch_clamps_between_12_and_80() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Pitch(1), 100);
        map.step(1.0);
        assert_eq!(view(&map).pitch, 12.0);
        assert!(!map.process_action(&MapAction::Pitch(1)));
        press(&mut map, MapAction::Pitch(-1), 100);
        map.step(1.0);
        assert_eq!(view(&map).pitch, 80.0);
    }

    #[test]
    fn rotate_turns_the_flat_map_and_pitch_does_nothing() {
        let mut map = default_core();
        assert!(!map.process_action(&MapAction::Pitch(1)));
        assert!(!map.easing());
        assert!(map.process_action(&MapAction::Rotate(1)));
        assert!(map.easing());
        map.step(0.02);
        let mid = map.viewport().heading;
        assert!(mid > 0.0 && mid < 5.0, "{mid}");
        map.step(1.0);
        assert!(!map.easing());
        let vp = map.viewport();
        assert_eq!((vp.heading, vp.view3d), (5.0, None));
    }

    #[test]
    fn set_camera_turns_the_flat_map_at_once() {
        let mut map = default_core();
        let aim = MapAction::SetCamera(CameraChange {
            heading: Some(350.0),
            pitch: Some(50.0),
            ..CameraChange::default()
        });
        assert!(map.process_action(&aim));
        assert!(!map.easing());
        let vp = map.viewport();
        assert_eq!((vp.heading, vp.view3d), (-10.0, None));
        assert!(!map.process_action(&aim));
        // The pitch was not kept for 3D either.
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        assert_eq!(view(&map).pitch, 35.0);
    }

    #[test]
    fn north_up_eases_to_the_nearest_north() {
        let mut map = default_core();
        assert!(!map.process_action(&MapAction::FaceNorth));
        press(&mut map, MapAction::Rotate(1), 40);
        map.step(1.0);
        assert!(map.process_action(&MapAction::FaceNorth));
        assert!(map.easing());
        map.step(1.0);
        assert_eq!(map.viewport().heading, 360.0);
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(-1), 3);
        map.step(1.0);
        assert!(map.process_action(&MapAction::FaceNorth));
        map.step(1.0);
        assert_eq!(view(&map).heading, 360.0);
    }

    #[test]
    fn the_flat_map_pans_along_its_heading() {
        let mut map = default_core();
        map.process_action(&MapAction::Rotate(1));
        press(&mut map, MapAction::Rotate(1), 17);
        map.step(1.0);
        assert_eq!(map.viewport().heading, 90.0);
        let before = map.center;
        // East is up: k pans east, dragging the map down pulls it west.
        assert!(map.process_action(&MapAction::PanUp));
        assert!(map.center.lon > before.lon);
        assert!((map.center.lat - before.lat).abs() < 1e-9);
        let before = map.center;
        map.process_action(&pan(0, 3));
        assert!(map.center.lon > before.lon);
        assert!((map.center.lat - before.lat).abs() < 1e-9);
    }

    #[test]
    fn wheel_zooms_toward_the_pointer_on_a_turned_map() {
        let zoom_at = |heading: f64| {
            let mut map = default_core();
            map.process_action(&MapAction::SetCamera(CameraChange {
                heading: Some(heading),
                ..CameraChange::default()
            }));
            let before = map.center;
            // The pointer right of the center.
            map.process_action(&MapAction::ZoomAt {
                anchor_dx: 30.0,
                anchor_dy: 0.0,
                dir: 1,
            });
            (map.center.lon - before.lon, map.center.lat - before.lat)
        };
        let (east, north) = zoom_at(0.0);
        assert!(east > 0.0 && north == 0.0);
        // Facing west, the right of the screen is north.
        let (east, north) = zoom_at(270.0);
        assert!(north > 0.0 && east.abs() < 1e-9, "{east} {north}");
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

    fn turn(dx: i16, dy: i16) -> MapAction {
        MapAction::Drag {
            dx,
            dy,
            secondary: true,
        }
    }

    #[test]
    fn secondary_drag_turns_and_tilts_by_the_screen_fraction() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        // 160x92 px is 80x23 cells: 4.5 degrees a column, 90/23 a row.
        assert!(map.process_action(&turn(2, -1)));
        map.step(1.0);
        let v = view(&map);
        assert!((v.heading + 9.0).abs() < 1e-9, "{v:?}");
        assert!((v.pitch - (35.0 - 90.0 / 23.0)).abs() < 1e-9, "{v:?}");
        map.process_action(&turn(0, -100));
        map.step(1.0);
        assert_eq!(view(&map).pitch, 12.0);
        assert!(!map.process_action(&turn(0, -1)));
        map.process_action(&turn(0, 100));
        map.step(1.0);
        assert_eq!(view(&map).pitch, 80.0);
    }

    #[test]
    fn secondary_drag_turns_the_flat_map() {
        let mut map = default_core();
        let before = map.center;
        assert!(map.process_action(&turn(-2, 5)));
        map.step(1.0);
        assert_eq!(map.center, before);
        let vp = map.viewport();
        assert!((vp.heading - 9.0).abs() < 1e-9, "{vp:?}");
        assert_eq!(vp.view3d, None);
        assert!(!map.process_action(&turn(0, 5)));
    }

    #[test]
    fn leaving_eases_back_to_the_flat_map() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        map.step(1.0);
        assert!(map.process_action(&MapAction::Toggle3d));
        assert!(map.view3d().is_some());
        assert!(map.easing());
        map.step(0.02);
        assert!(map.view3d().is_some());
        map.step(1.0);
        assert!(map.view3d().is_none());
        assert!(!map.easing());
        assert_eq!(map.viewport().view3d, None);
    }

    /// One heading for both: entering 3D from a turned flat map keeps
    /// it, and leaving eases only the pitch back to straight down.
    #[test]
    fn entering_and_leaving_3d_keep_the_heading() {
        let mut map = default_core();
        press(&mut map, MapAction::Rotate(1), 8);
        map.step(1.0);
        assert_eq!(map.viewport().heading, 40.0);
        map.process_action(&MapAction::Toggle3d);
        while map.easing() {
            assert_eq!(view(&map).heading, 40.0);
            map.step(0.01);
        }
        assert_eq!(
            view(&map),
            View3d {
                heading: 40.0,
                pitch: 35.0,
                alt: None,
                ..View3d::default()
            }
        );
        map.process_action(&MapAction::Toggle3d);
        while map.view3d().is_some() {
            assert_eq!(view(&map).heading, 40.0);
            map.step(0.01);
        }
        assert_eq!(
            (map.viewport().heading, map.viewport().view3d),
            (40.0, None)
        );
    }

    #[test]
    fn leaving_keeps_the_heading() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        let mut v = view(&map);
        while map.view3d().is_some() {
            v = view(&map);
            map.step(0.01);
        }
        assert!((v.heading - 200.0).abs() < 0.5, "{v:?}");
        assert!((v.pitch - 90.0).abs() < 0.5, "{v:?}");
        assert_eq!(map.viewport().heading, 200.0);
    }

    #[test]
    fn reentering_after_leaving_starts_straight_down_at_the_heading() {
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        press(&mut map, MapAction::Rotate(1), 40);
        press(&mut map, MapAction::Pitch(-1), 5);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        map.process_action(&MapAction::Toggle3d);
        assert_eq!(
            view(&map),
            View3d {
                heading: 200.0,
                pitch: 90.0,
                alt: None,
                ..View3d::default()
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
        assert!(map.view3d().is_some());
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
        map.process_action(&pan(0, 3));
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
            map.process_action(&pan(-10, 0));
            map.center.lon - before
        };
        let stand_back_at_90 = || stand_back(90.0);
        let flat = drag(None);
        let low = drag(Some(35.0));
        let k = stand_back(35.0);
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

    fn fly(id: u64, change: CameraChange) -> MapAction {
        MapAction::Fly {
            id,
            to: FlyTo {
                change,
                turn: None,
                duration: Some(1.0),
            },
        }
    }

    fn to_lon(lon: f64) -> CameraChange {
        CameraChange {
            lon: Some(lon),
            lat: Some(52.5),
            ..CameraChange::default()
        }
    }

    fn follow(id: u64, change: CameraChange) -> MapAction {
        MapAction::Follow {
            id,
            change,
            release: None,
        }
    }

    #[test]
    fn a_flight_drives_until_it_arrives() {
        let mut map = default_core();
        assert_eq!(map.driver(), Driver::User);
        assert!(map.process_action(&fly(1, to_lon(20.0))));
        assert_eq!(map.driver(), Driver::Flight);
        assert!(
            map.easing(),
            "a flight is easing although no heading or pitch eases"
        );
        map.step(0.5);
        assert!(map.take_ended().is_empty());
        map.step(0.5);
        assert_eq!(map.take_ended(), [(1, Ended::Done)]);
        assert_eq!(map.driver(), Driver::User);
        assert!(!map.easing());
        assert_eq!(map.center.lon, 20.0);
    }

    #[test]
    fn a_pan_or_zoom_by_hand_cancels_a_flight() {
        for action in [
            MapAction::PanLeft,
            pan(1, 0),
            MapAction::ZoomBy(1),
            MapAction::ZoomAt {
                anchor_dx: 1.0,
                anchor_dy: 0.0,
                dir: 1,
            },
            MapAction::ResetPosition,
        ] {
            let mut map = default_core();
            map.process_action(&fly(1, to_lon(20.0)));
            map.step(0.5);
            let before = map.center;
            map.process_action(&action);
            assert_eq!(map.take_ended(), [(1, Ended::Cancelled)], "{action:?}");
            assert_eq!(map.driver(), Driver::User, "{action:?}");
            assert!(!map.easing(), "{action:?}");
            map.step(0.5);
            assert!(map.center.lon < 20.0, "{action:?}");
            if action == MapAction::ZoomBy(1) {
                assert_eq!(map.center, before);
            }
        }
    }

    #[test]
    fn so_does_a_one_off_move_from_lua_of_what_the_flight_drives() {
        let mut map = default_core();
        map.process_action(&fly(1, to_lon(20.0)));
        map.process_action(&MapAction::SetCamera(CameraChange {
            heading: Some(90.0),
            ..CameraChange::default()
        }));
        assert!(map.take_ended().is_empty());
        map.process_action(&MapAction::Jump(LonLat { lon: 0.0, lat: 0.0 }));
        assert_eq!(map.take_ended(), [(1, Ended::Cancelled)]);
        map.process_action(&fly(2, to_lon(20.0)));
        map.process_action(&zoom_to(5.0));
        assert_eq!(map.take_ended(), [(2, Ended::Cancelled)]);
    }

    #[test]
    fn turning_by_hand_cancels_only_a_flight_that_turns() {
        let mut map = default_core();
        map.process_action(&fly(1, to_lon(20.0)));
        map.process_action(&MapAction::Rotate(1));
        map.process_action(&MapAction::Toggle3d);
        map.step(0.5);
        map.process_action(&MapAction::Pitch(1));
        assert!(map.take_ended().is_empty());
        map.step(0.5);
        assert_eq!(map.take_ended(), [(1, Ended::Done)]);
        assert_eq!(view(&map).heading, 5.0);

        map.process_action(&fly(
            2,
            CameraChange {
                heading: Some(90.0),
                ..CameraChange::default()
            },
        ));
        map.process_action(&MapAction::Pitch(1));
        assert!(map.take_ended().is_empty(), "the flight doesn't tilt");
        map.process_action(&MapAction::Rotate(1));
        assert_eq!(map.take_ended(), [(2, Ended::Cancelled)]);

        map.process_action(&fly(
            3,
            CameraChange {
                pitch: Some(40.0),
                ..CameraChange::default()
            },
        ));
        map.process_action(&turn(0, 1));
        assert_eq!(map.take_ended(), [(3, Ended::Cancelled)]);
    }

    #[test]
    fn a_flight_switching_mode_leaves_heading_and_pitch_to_the_switch() {
        let mut map = default_core();
        map.process_action(&fly(
            1,
            CameraChange {
                heading: Some(90.0),
                pitch: Some(50.0),
                view3d: Some(true),
                ..to_lon(20.0)
            },
        ));
        assert!(map.mode_3d());
        map.process_action(&MapAction::Rotate(1));
        assert!(map.take_ended().is_empty());
        map.step(1.0);
        assert_eq!(map.take_ended(), [(1, Ended::Done)]);
        map.step(1.0);
        assert_eq!(
            view(&map),
            View3d {
                heading: 95.0,
                pitch: 50.0,
                alt: None,
                ..View3d::default()
            }
        );
    }

    #[test]
    fn a_new_flight_or_follower_takes_over() {
        let mut map = default_core();
        map.process_action(&fly(1, to_lon(20.0)));
        map.process_action(&fly(2, to_lon(30.0)));
        assert_eq!(map.take_ended(), [(1, Ended::Cancelled)]);
        map.process_action(&follow(3, to_lon(14.0)));
        assert_eq!(map.take_ended(), [(2, Ended::Cancelled)]);
        assert_eq!(map.driver(), Driver::Follow);
        assert!(!map.easing());
        map.process_action(&fly(4, to_lon(20.0)));
        assert_eq!(map.take_ended(), [(3, Ended::Cancelled)]);
    }

    #[test]
    fn a_follower_is_told_the_wheel_and_drags_as_the_3d_map_turns() {
        let mut map = default_core();
        assert_eq!(map.follower_mouse(&MapAction::ZoomBy(1)), None);
        assert_eq!(map.follower_mouse(&turn(2, -1)), None, "no follower");
        map.process_action(&follow(4, to_lon(14.0)));
        let wheel = |dir| MapAction::ZoomAt {
            anchor_dx: 3.0,
            anchor_dy: 1.0,
            dir,
        };
        assert_eq!(
            map.follower_mouse(&wheel(-1)),
            Some((4, FollowMouse::Wheel(-1)))
        );
        // 80x23 cells, as the secondary drag turns the 3D map: right turns
        // the heading left, up tilts toward the horizon.
        let drag = FollowMouse::Drag {
            turn: -9.0,
            tilt: 90.0 / 23.0,
        };
        assert_eq!(map.follower_mouse(&turn(2, -1)), Some((4, drag)));
        assert_eq!(map.follower_mouse(&pan(2, -1)), Some((4, drag)));
        assert_eq!(map.follower_mouse(&MapAction::PanUp), None);
        assert!(map.take_ended().is_empty());
    }

    #[test]
    fn a_follower_holds_the_axes_it_set() {
        let mut map = default_core();
        assert!(map.process_action(&follow(1, to_lon(14.0))));
        assert_eq!(map.center.lon, 14.0);
        map.process_action(&MapAction::ZoomBy(1));
        map.process_action(&MapAction::Rotate(1));
        assert!(map.process_action(&follow(1, to_lon(15.0))));
        assert_eq!(map.center.lon, 15.0);
        assert!(map.take_ended().is_empty());
        map.process_action(&MapAction::PanUp);
        assert_eq!(map.take_ended(), [(1, Ended::Cancelled)]);
        assert_eq!(map.driver(), Driver::User);
        // Its later sets come too late.
        let here = map.center;
        assert!(!map.process_action(&follow(1, to_lon(16.0))));
        assert_eq!(map.center, here);
        assert!(map.process_action(&follow(2, to_lon(16.0))));
        assert_eq!(map.driver(), Driver::Follow);
        // A follower made before a flight that took the camera from it
        // takes it back with its first set.
        map.process_action(&fly(4, to_lon(20.0)));
        assert!(map.process_action(&follow(3, to_lon(17.0))));
        assert_eq!(
            map.take_ended(),
            [(2, Ended::Cancelled), (4, Ended::Cancelled)]
        );
        assert_eq!(map.driver(), Driver::Follow);
    }

    #[test]
    fn a_follower_of_the_center_keeps_the_wheel_in_3d_only() {
        let wheel = MapAction::ZoomAt {
            anchor_dx: 5.0,
            anchor_dy: 2.0,
            dir: 1,
        };
        let mut map = default_core();
        map.process_action(&MapAction::Toggle3d);
        map.process_action(&follow(1, to_lon(14.0)));
        map.process_action(&wheel);
        assert!(map.take_ended().is_empty());
        map.process_action(&MapAction::Toggle3d);
        map.step(1.0);
        map.process_action(&wheel);
        assert_eq!(map.take_ended(), [(1, Ended::Cancelled)]);
    }

    #[test]
    fn a_released_follower_ends_without_a_word() {
        let mut map = default_core();
        map.process_action(&follow(1, to_lon(14.0)));
        map.process_action(&MapAction::Release(2));
        assert_eq!(map.driver(), Driver::Follow);
        assert!(!map.process_action(&MapAction::Release(1)));
        assert_eq!(map.driver(), Driver::User);
        assert!(map.take_ended().is_empty());
        assert!(
            !map.process_action(&follow(1, to_lon(15.0))),
            "a set queued before the release"
        );
    }

    #[test]
    fn look_at_gives_the_heading_and_in_3d_the_pitch() {
        use crate::map::LookAt;
        let mut map = default_core();
        let at = |lon: f64, alt: f64| LookAt {
            lon,
            lat: 52.5,
            alt,
        };
        let from = CameraChange {
            lon: Some(13.4),
            lat: Some(52.5),
            ..CameraChange::default()
        };
        // Flat: only the heading, east.
        map.process_action(&MapAction::SetCamera(CameraChange {
            look_at: Some(Box::new(at(13.41, 300.0))),
            ..from.clone()
        }));
        assert!((map.viewport().heading - 90.0).abs() < 1e-9);
        // An eye 2 m up looks up at a point west of it, as far up as away.
        let run = 0.01_f64.to_radians() * 6_378_137.0 * 52.5_f64.to_radians().cos();
        set_3d(&mut map);
        map.process_action(&MapAction::SetCamera(CameraChange {
            alt: Some(Some(crate::map::Alt {
                m: 2.0,
                sea: false,
                eye: true,
            })),
            look_at: Some(Box::new(at(13.39, 2.0 + run))),
            ..from.clone()
        }));
        let v = view(&map);
        assert!((v.compass_heading() - 270.0).abs() < 1e-6, "{v:?}");
        assert!((v.pitch + 45.0).abs() < 1e-6, "{v:?}");
        // A camera circling the ground looks along the line to a point
        // below it only as low as level.
        map.process_action(&MapAction::SetCamera(CameraChange {
            alt: Some(None),
            look_at: Some(Box::new(at(13.41, 50.0))),
            ..from
        }));
        let v = view(&map);
        assert!((v.compass_heading() - 90.0).abs() < 1e-6, "{v:?}");
        assert_eq!(v.pitch, 0.0);
    }

    fn set_3d(map: &mut MapState) {
        map.process_action(&MapAction::SetCamera(CameraChange {
            view3d: Some(true),
            ..CameraChange::default()
        }));
        map.step(10.0);
    }

    #[test]
    fn a_flight_glides_the_field_of_view_and_the_roll_in_3d() {
        let mut map = default_core();
        set_3d(&mut map);
        map.process_action(&fly(
            1,
            CameraChange {
                fov: Some(85.0),
                roll: Some(-40.0),
                ..CameraChange::default()
            },
        ));
        map.step(0.5);
        let v = view(&map);
        assert!(
            (v.fov - 65.0).abs() < 1e-9 && (v.roll + 20.0).abs() < 1e-9,
            "{v:?}"
        );
        map.step(0.5);
        assert_eq!(map.take_ended(), [(1, Ended::Done)]);
        let v = view(&map);
        assert_eq!((v.fov, v.roll), (85.0, -40.0));
        // A flight that enters 3D leaves them to the switch, which eases them.
        let mut map = default_core();
        map.process_action(&fly(
            2,
            CameraChange {
                fov: Some(85.0),
                view3d: Some(true),
                ..CameraChange::default()
            },
        ));
        map.step(1.0);
        map.step(10.0);
        assert_eq!(view(&map).fov, 85.0);
    }
}
