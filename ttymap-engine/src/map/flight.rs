//! A flight: the camera flying to a target along van Wijk & Nuij's
//! smooth zooming and panning path, as Mapbox GL's `flyTo` builds it.
//! The path zooms out on the way and back in, the farther the higher,
//! so a long flight crosses continents at a low zoom and a short hop
//! barely leaves its zoom. Heading glides too, the short way round,
//! and in 3D pitch.

use serde::{Deserialize, Serialize};

use super::action::CameraChange;
use crate::geo::{self, LonLat};

/// Where [`super::MapAction::Fly`] goes. Omitted fields keep their value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlyTo {
    /// The target; `view3d` other than the current mode switches 2D / 3D
    /// at the start, which eases on its own toward the heading and pitch.
    pub change: CameraChange,
    /// Turn by this many degrees clockwise instead of to `heading`.
    pub turn: Option<f64>,
    /// Seconds; without one the flight takes longer the farther it goes.
    pub duration: Option<f64>,
}

const DEFAULT_DURATION: f64 = 0.5;
const MAX_DURATION: f64 = 6.0;
/// `flyTo`'s `curve` (how high the path climbs) and `speed` (path
/// length per second).
const RHO: f64 = 1.42;
const SPEED: f64 = 1.2;
/// The path never climbs above this zoom (`flyTo`'s `minZoom`): the
/// map clamps zoom to a minimum that grows with the window's width.
/// Zoom 2 is above it on windows up to 512 columns.
const MIN_ZOOM: f64 = 2.0;

/// The camera at the start, in the terms a flight reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct From {
    pub center: LonLat,
    pub zoom: f64,
    /// In `0..360`.
    pub heading: f64,
    /// Engine convention; `None` on the flat map.
    pub pitch: Option<f64>,
    /// The field of view and the roll, in degrees; `None` on the flat map.
    pub lens: Option<(f64, f64)>,
}

enum Heading {
    To(f64),
    Turn(f64),
}

/// What a flight sets at one moment.
pub(super) struct Step {
    pub center: LonLat,
    pub zoom: f64,
    pub heading: Option<f64>,
    pub pitch: Option<f64>,
    pub fov: Option<f64>,
    pub roll: Option<f64>,
}

pub(super) struct Flight {
    from: From,
    to: (LonLat, f64),
    path: Path,
    heading: Option<Heading>,
    pitch: Option<f64>,
    fov: Option<f64>,
    roll: Option<f64>,
    duration: f64,
    elapsed: f64,
}

impl Flight {
    /// A flight from `from` to `to`. `turns` says whether heading (and
    /// in 3D pitch, field of view and roll) glide: they do when given
    /// and the mode stays.
    pub(super) fn new(from: From, to: &FlyTo, turns: bool) -> Self {
        let target = (
            LonLat {
                lon: to.change.lon.unwrap_or(from.center.lon),
                lat: to
                    .change
                    .lat
                    .unwrap_or(from.center.lat)
                    .clamp(-geo::MAX_LAT, geo::MAX_LAT),
            },
            to.change.zoom.unwrap_or(from.zoom),
        );
        let path = Path::new(&from, target);
        let heading = match (turns, to.turn, to.change.heading) {
            (false, ..) | (true, None, None) => None,
            (true, Some(t), _) => Some(Heading::Turn(t)),
            (true, None, Some(h)) => Some(Heading::To(h)),
        };
        let pitch = (turns && from.pitch.is_some())
            .then_some(to.change.pitch)
            .flatten();
        let lens = turns && from.lens.is_some();
        let duration = to
            .duration
            .unwrap_or_else(|| (path.length / SPEED).clamp(DEFAULT_DURATION, MAX_DURATION));
        Flight {
            from,
            to: target,
            path,
            heading,
            pitch,
            fov: to.change.fov.filter(|_| lens),
            roll: to.change.roll.filter(|_| lens),
            duration,
            elapsed: 0.0,
        }
    }

    pub(super) fn turns_heading(&self) -> bool {
        self.heading.is_some()
    }

    pub(super) fn turns_pitch(&self) -> bool {
        self.pitch.is_some()
    }

    /// Fly on by `dt` seconds. Returns where the camera is, and whether
    /// it arrived.
    pub(super) fn advance(&mut self, dt: f64) -> (Step, bool) {
        self.elapsed += dt;
        let t = if self.duration > 0.0 {
            (self.elapsed / self.duration).min(1.0)
        } else {
            1.0
        };
        let et = ease_in_out_cubic(t);
        let from = &self.from;
        let (center, zoom) = if t >= 1.0 {
            self.to
        } else {
            self.path.at(et, from)
        };
        let heading = self.heading.as_ref().map(|h| match *h {
            Heading::Turn(turn) => (from.heading + turn * et).rem_euclid(360.0),
            Heading::To(to) => {
                let d = (to - from.heading + 180.0).rem_euclid(360.0) - 180.0;
                (from.heading + d * et).rem_euclid(360.0)
            }
        });
        let pitch = self
            .pitch
            .zip(from.pitch)
            .map(|(to, from)| from + (to - from) * et);
        let fov = self
            .fov
            .zip(from.lens)
            .map(|(to, (from, _))| from + (to - from) * et);
        let roll = self.roll.zip(from.lens).map(|(to, (_, from))| {
            let d = (to - from + 180.0).rem_euclid(360.0) - 180.0;
            from + d * et
        });
        (
            Step {
                center,
                zoom,
                heading,
                pitch,
                fov,
                roll,
            },
            t >= 1.0,
        )
    }
}

fn ease_in_out_cubic(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let p = -2.0 * t + 2.0;
        1.0 - p * p * p / 2.0
    }
}

/// Web Mercator, the world 1 wide: x east from the antimeridian, y
/// south from the top.
fn mercator(ll: LonLat) -> (f64, f64) {
    let phi = ll.lat.to_radians();
    (
        (ll.lon + 180.0) / 360.0,
        0.5 - (std::f64::consts::FRAC_PI_4 + phi / 2.0).tan().ln() / (2.0 * std::f64::consts::PI),
    )
}

fn unmercator(x: f64, y: f64) -> LonLat {
    LonLat {
        lon: x.rem_euclid(1.0) * 360.0 - 180.0,
        lat: (std::f64::consts::PI * (1.0 - 2.0 * y))
            .sinh()
            .atan()
            .to_degrees(),
    }
}

enum Shape {
    Still,
    /// Zooming in place: `k` is -1 out, 1 in.
    Zoom {
        k: f64,
        rho: f64,
    },
    Arc {
        r0: f64,
        rho: f64,
        w0: f64,
        u1: f64,
    },
}

/// The path, with the view one tile wide at the start zoom. The ground
/// runs east the short way round, so Tokyo -> New York crosses the
/// Pacific.
struct Path {
    x0: f64,
    y0: f64,
    dx: f64,
    dy: f64,
    length: f64,
    shape: Shape,
}

impl Path {
    fn new(from: &From, (to, to_zoom): (LonLat, f64)) -> Self {
        let (x0, y0) = mercator(from.center);
        let (x1, y1) = mercator(to);
        let dx = (x1 - x0 + 0.5).rem_euclid(1.0) - 0.5;
        let dy = y1 - y0;
        let (w0, w1) = (1.0, (from.zoom - to_zoom).exp2());
        let u1 = dx.hypot(dy) * from.zoom.exp2();
        let mut rho = RHO;
        if u1 > 0.0 {
            let w_max = (from.zoom - MIN_ZOOM.min(from.zoom).min(to_zoom)).exp2();
            rho = RHO.min((w_max / u1 * 2.0).sqrt());
        }
        let rho2 = rho * rho;
        let path = |length, shape| Path {
            x0,
            y0,
            dx,
            dy,
            length,
            shape,
        };
        if u1 < 1e-6 {
            if (w0 - w1).abs() < 1e-6 {
                return path(0.0, Shape::Still);
            }
            let k = if w1 < w0 { -1.0 } else { 1.0 };
            return path((w1 / w0).ln().abs() / rho, Shape::Zoom { k, rho });
        }
        let r = |i: u8| {
            let sign = if i == 0 { 1.0 } else { -1.0 };
            let b = (w1 * w1 - w0 * w0 + sign * rho2 * rho2 * u1 * u1)
                / (2.0 * if i == 0 { w0 } else { w1 } * rho2 * u1);
            -b.asinh()
        };
        let r0 = r(0);
        path((r(1) - r0) / rho, Shape::Arc { r0, rho, w0, u1 })
    }

    /// The centre and zoom `et` (eased time, 0..1) along.
    fn at(&self, et: f64, from: &From) -> (LonLat, f64) {
        let s = et * self.length;
        let (zoom, u) = match self.shape {
            Shape::Still => return (from.center, from.zoom),
            Shape::Zoom { k, rho } => (from.zoom - k * rho * s / 2f64.ln(), 0.0),
            Shape::Arc { r0, rho, w0, u1 } => {
                let w = r0.cosh() / (r0 + rho * s).cosh();
                let u = w0 * (r0.cosh() * (r0 + rho * s).tanh() - r0.sinh()) / (rho * rho) / u1;
                (from.zoom - w.log2(), u)
            }
        };
        (
            unmercator(self.x0 + self.dx * u, self.y0 + self.dy * u),
            zoom,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::camera::engine_pitch;
    use crate::map::{MapAction, MapState, MapStateOptions};

    fn start(lon: f64, lat: f64, zoom: f64, heading: f64, pitch: Option<f64>) -> MapState {
        let mut map = MapState::new(
            MapStateOptions {
                initial_lon: 0.0,
                initial_lat: 0.0,
                initial_zoom: None,
                zoom_step: 0.5,
                max_zoom: 18.0,
            },
            160,
            92,
        );
        map.process_action(&MapAction::SetCamera(CameraChange {
            lon: Some(lon),
            lat: Some(lat),
            zoom: Some(zoom),
            heading: Some(heading),
            pitch: pitch.map(engine_pitch),
            view3d: Some(pitch.is_some()),
            ..CameraChange::default()
        }));
        while map.easing() {
            map.step(1.0);
        }
        map
    }

    fn fly_to(
        center: Option<(f64, f64)>,
        zoom: Option<f64>,
        heading: Option<f64>,
        turn: Option<f64>,
        pitch: Option<f64>,
        duration: Option<f64>,
    ) -> FlyTo {
        FlyTo {
            change: CameraChange {
                lon: center.map(|(lon, _)| lon),
                lat: center.map(|(_, lat)| lat),
                zoom,
                heading,
                pitch: pitch.map(engine_pitch),
                view3d: None,
                ..CameraChange::default()
            },
            turn,
            duration,
        }
    }

    fn angle(a: f64, b: f64) -> f64 {
        ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs()
    }

    type Row = (u32, f64, f64, f64, f64, f64);

    /// Stepped a tenth of a second at a time, each flight passes where
    /// `ttymap.animation`'s Lua flight of #572 / #578 passed (step,
    /// lon, lat, zoom, heading, pitch as Lua counts it) and arrives at
    /// the same step.
    #[test]
    fn flies_the_arc_the_lua_flight_flew() {
        let cases: Vec<(&str, MapState, FlyTo, u32, &[Row])> = vec![
            (
                "dxb_par",
                start(55.2708, 25.2048, 15.0, 0.0, Some(60.0)),
                fly_to(Some((2.3522, 48.8566)), Some(15.0), None, None, None, None),
                61,
                &[
                    (
                        1,
                        55.270799999707,
                        25.204800000151,
                        14.999501936490,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        5,
                        55.270799961788,
                        25.204800019659,
                        14.937742061271,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        9,
                        55.270799722655,
                        25.204800142688,
                        14.636911702821,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        13,
                        55.270798491595,
                        25.204800776042,
                        13.905754491720,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        17,
                        55.270787819882,
                        25.204806266413,
                        12.553014267329,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        21,
                        55.270546726119,
                        25.204930303978,
                        10.387440663201,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        25,
                        55.250265861113,
                        25.215363921085,
                        7.218317449973,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        29,
                        47.782246302128,
                        28.994385832523,
                        3.072856972423,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        33,
                        2.688504939980,
                        48.730623947549,
                        5.205813553854,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        37,
                        2.354086300265,
                        48.855894295166,
                        8.940112600756,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        41,
                        2.352247886946,
                        48.856582084603,
                        11.583783634444,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        45,
                        2.352203934401,
                        48.856598528068,
                        13.319035733463,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        49,
                        2.352200638751,
                        48.856599761031,
                        14.337077474740,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        53,
                        2.352200113280,
                        48.856599957620,
                        14.829164216359,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        57,
                        2.352200007977,
                        48.856599997016,
                        14.986552285227,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        61,
                        2.352200000000,
                        48.856600000000,
                        15.000000000000,
                        0.000000000000,
                        60.000000000000,
                    ),
                ],
            ),
            (
                "tyo_nyc",
                start(139.6917, 35.6895, 15.0, 0.0, Some(60.0)),
                fly_to(Some((-74.006, 40.7128)), Some(15.0), None, None, None, None),
                61,
                &[
                    (
                        1,
                        139.691700000392,
                        35.689500000014,
                        14.999481481485,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        5,
                        139.691700051239,
                        35.689500001820,
                        14.935185185666,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        9,
                        139.691700375410,
                        35.689500013331,
                        14.622000003557,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        13,
                        139.691702099028,
                        35.689500074540,
                        13.860814835076,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        17,
                        139.691718082195,
                        35.689500642129,
                        12.452518695850,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        21,
                        139.692123588012,
                        35.689515042310,
                        10.198004175187,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        25,
                        139.732822952265,
                        35.690960330746,
                        6.898553717737,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        29,
                        159.113707843255,
                        36.376217937057,
                        2.559336298123,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        33,
                        -74.762456377180,
                        40.687724975056,
                        4.801478805372,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        37,
                        -74.009424656292,
                        40.712686500723,
                        8.691218953883,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        41,
                        -74.006074903125,
                        40.712797517578,
                        11.443482218740,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        45,
                        -74.006005621162,
                        40.712799813705,
                        13.250000054759,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        49,
                        -74.006000873784,
                        40.712799971041,
                        14.309851860203,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        53,
                        -74.006000152392,
                        40.712799994949,
                        14.822148149583,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        57,
                        -74.006000010681,
                        40.712799999646,
                        14.986000000100,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        61,
                        -74.006000000000,
                        40.712800000000,
                        15.000000000000,
                        0.000000000000,
                        60.000000000000,
                    ),
                ],
            ),
            (
                "hop",
                start(139.7671, 35.6812, 15.0, 0.0, Some(60.0)),
                fly_to(
                    Some((139.7454, 35.6586)),
                    Some(15.0),
                    None,
                    None,
                    None,
                    None,
                ),
                23,
                &[
                    (
                        1,
                        139.767098629971,
                        35.681198573352,
                        14.998092963065,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        5,
                        139.766897530695,
                        35.680989162924,
                        14.763708444872,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        9,
                        139.764285814153,
                        35.678269457875,
                        13.740384103734,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        13,
                        139.748613496513,
                        35.661947178772,
                        13.673464920641,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        17,
                        139.745632000226,
                        35.658841656192,
                        14.735207782941,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        21,
                        139.745402343505,
                        35.658602441046,
                        14.996741118705,
                        0.000000000000,
                        60.000000000000,
                    ),
                    (
                        23,
                        139.745400000000,
                        35.658600000000,
                        15.000000000000,
                        0.000000000000,
                        60.000000000000,
                    ),
                ],
            ),
            (
                "zoom_only",
                start(10.0, 20.0, 5.0, 0.0, None),
                fly_to(None, Some(11.0), None, None, None, None),
                25,
                &[
                    (
                        1,
                        10.000000000000,
                        20.000000000000,
                        5.001650782585,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        5,
                        10.000000000000,
                        20.000000000000,
                        5.206347823170,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        9,
                        10.000000000000,
                        20.000000000000,
                        6.203420504730,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        13,
                        10.000000000000,
                        20.000000000000,
                        8.550048584958,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        17,
                        10.000000000000,
                        20.000000000000,
                        10.329274304880,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        21,
                        10.000000000000,
                        20.000000000000,
                        10.934739588017,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        25,
                        10.000000000000,
                        20.000000000000,
                        11.000000000000,
                        0.000000000000,
                        0.000000000000,
                    ),
                ],
            ),
            (
                "turn_pitch",
                start(10.0, 20.0, 8.0, 350.0, Some(20.0)),
                fly_to(
                    Some((11.0, 21.0)),
                    None,
                    Some(10.0),
                    None,
                    Some(60.0),
                    Some(1.0),
                ),
                11,
                &[
                    (
                        1,
                        10.002422225533,
                        20.002430057051,
                        7.992371932811,
                        350.080000000000,
                        20.160000000000,
                    ),
                    (
                        5,
                        10.500000000000,
                        20.500815717889,
                        7.464845140589,
                        0.000000000000,
                        40.000000000000,
                    ),
                    (
                        9,
                        10.997577774467,
                        20.997585711002,
                        7.992371932811,
                        9.920000000000,
                        59.840000000000,
                    ),
                    (
                        11,
                        11.000000000000,
                        21.000000000000,
                        8.000000000000,
                        10.000000000000,
                        60.000000000000,
                    ),
                ],
            ),
            (
                "spin",
                start(10.0, 20.0, 8.0, 30.0, None),
                fly_to(None, None, None, Some(360.0), None, Some(1.0)),
                11,
                &[
                    (
                        1,
                        10.000000000000,
                        20.000000000000,
                        8.000000000000,
                        31.440000000000,
                        0.000000000000,
                    ),
                    (
                        5,
                        10.000000000000,
                        20.000000000000,
                        8.000000000000,
                        210.000000000000,
                        0.000000000000,
                    ),
                    (
                        9,
                        10.000000000000,
                        20.000000000000,
                        8.000000000000,
                        28.560000000000,
                        0.000000000000,
                    ),
                    (
                        11,
                        10.000000000000,
                        20.000000000000,
                        8.000000000000,
                        30.000000000000,
                        0.000000000000,
                    ),
                ],
            ),
            (
                "long10",
                start(0.0, 0.0, 3.0, 0.0, None),
                fly_to(
                    Some((170.0, -60.0)),
                    Some(9.0),
                    None,
                    None,
                    None,
                    Some(10.0),
                ),
                101,
                &[
                    (
                        1,
                        0.000559375512,
                        -0.000248284182,
                        2.999964397118,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        5,
                        0.070136281669,
                        -0.031130659277,
                        2.995551580539,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        9,
                        0.415186505343,
                        -0.184284191831,
                        2.974112616363,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        13,
                        1.297640163740,
                        -0.575960322881,
                        2.922405637762,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        17,
                        3.105099445098,
                        -1.378095254582,
                        2.828355283848,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        21,
                        6.526548000142,
                        -2.895637453639,
                        2.682796861490,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        25,
                        12.904853457855,
                        -5.718425534764,
                        2.483426788847,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        29,
                        24.866756918547,
                        -10.969710009292,
                        2.244058759562,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        33,
                        46.836745132784,
                        -20.347257316986,
                        2.014899556427,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        37,
                        82.431380144616,
                        -34.328170330597,
                        1.913184392325,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        41,
                        124.301434235671,
                        -48.209394407819,
                        2.114300118026,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        45,
                        153.907918373155,
                        -56.231425513131,
                        2.724026423738,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        49,
                        166.082048398476,
                        -59.118995858209,
                        3.691284526755,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        53,
                        169.193573963414,
                        -59.820545319116,
                        4.817204828070,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        57,
                        169.794177018514,
                        -59.954290201373,
                        5.793543062075,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        61,
                        169.935062285030,
                        -59.985585246815,
                        6.607001306747,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        65,
                        169.975578846907,
                        -59.994579774569,
                        7.270191849417,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        69,
                        169.989519391285,
                        -59.997673958913,
                        7.798018967916,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        73,
                        169.995099832405,
                        -59.998912488949,
                        8.205831479684,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        77,
                        169.997619615147,
                        -59.999471717466,
                        8.509081422261,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        81,
                        169.998858267328,
                        -59.999746614535,
                        8.723248953814,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        85,
                        169.999492723602,
                        -59.999887420063,
                        8.863823040140,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        89,
                        169.999811297467,
                        -59.999958121259,
                        8.946295751230,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        93,
                        169.999952706690,
                        -59.999989504204,
                        8.986160351971,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        97,
                        169.999996310015,
                        -59.999999181082,
                        8.998910581380,
                        0.000000000000,
                        0.000000000000,
                    ),
                    (
                        101,
                        170.000000000000,
                        -60.000000000000,
                        9.000000000000,
                        0.000000000000,
                        0.000000000000,
                    ),
                ],
            ),
        ];
        for (name, mut map, to, steps, rows) in cases {
            map.process_action(&MapAction::Fly { id: 1, to });
            let mut rows = rows.iter().peekable();
            for step in 1..=steps {
                assert!(map.easing(), "{name}: landed before step {step}");
                map.step(0.1);
                let Some(&&(n, lon, lat, zoom, heading, pitch)) = rows.peek() else {
                    continue;
                };
                if n != step {
                    continue;
                }
                rows.next();
                let vp = map.viewport();
                let got_heading = vp.view3d.map_or(vp.heading, |v| v.heading);
                let got_pitch = vp.view3d.map_or(0.0, |v| v.user_pitch());
                assert!(
                    angle(vp.center.lon, lon) < 1e-9,
                    "{name} {n}: lon {} {lon}",
                    vp.center.lon
                );
                assert!(
                    (vp.center.lat - lat).abs() < 1e-9,
                    "{name} {n}: lat {} {lat}",
                    vp.center.lat
                );
                assert!(
                    (vp.zoom - zoom).abs() < 1e-9,
                    "{name} {n}: zoom {} {zoom}",
                    vp.zoom
                );
                assert!(
                    angle(got_heading, heading) < 1e-9,
                    "{name} {n}: heading {got_heading} {heading}"
                );
                assert!(
                    (got_pitch - pitch).abs() < 1e-9,
                    "{name} {n}: pitch {got_pitch} {pitch}"
                );
            }
            assert!(!map.easing(), "{name}: still flying after {steps} steps");
            assert_eq!(map.take_ended(), [(1, crate::map::Ended::Done)], "{name}");
        }
    }

    /// Fly `to` in steps of a tenth of a second until it lands. Returns
    /// the steps it took, the lowest zoom on the way, and the map.
    fn land(mut map: MapState, to: FlyTo) -> (u32, f64, MapState) {
        map.process_action(&MapAction::Fly { id: 7, to });
        let (mut steps, mut low) = (0, f64::INFINITY);
        while map.take_ended().is_empty() {
            map.step(0.1);
            steps += 1;
            low = low.min(map.zoom());
            assert!(steps < 1000, "never landed");
        }
        (steps, low, map)
    }

    fn view(map: &MapState) -> crate::map::View3d {
        map.view3d().expect("3D is on")
    }

    #[test]
    fn a_long_flight_climbs_high_and_lands_exactly_on_the_target() {
        let (steps, low, map) = land(
            start(55.2708, 25.2048, 15.0, 0.0, None),
            fly_to(
                Some((2.3522, 48.8566)),
                Some(15.0),
                None,
                None,
                None,
                Some(2.0),
            ),
        );
        assert_eq!(steps, 20);
        assert!(low < 5.0, "lowest zoom {low}");
        assert_eq!(
            (map.center(), map.zoom()),
            (
                LonLat {
                    lon: 2.3522,
                    lat: 48.8566
                },
                15.0
            )
        );
    }

    #[test]
    fn a_short_hop_barely_leaves_its_zoom() {
        let (steps, low, map) = land(
            start(0.0, 0.0, 15.0, 0.0, None),
            fly_to(Some((0.002, 0.0)), None, None, None, None, None),
        );
        assert_eq!(steps, 5);
        assert!(low > 14.95, "lowest zoom {low}");
        assert_eq!((map.center().lon, map.zoom()), (0.002, 15.0));
    }

    #[test]
    fn without_a_duration_the_farther_the_longer_up_to_six_seconds() {
        let far = |lon| {
            land(
                start(0.0, 0.0, 15.0, 0.0, None),
                fly_to(Some((lon, 0.0)), None, None, None, None, None),
            )
            .0
        };
        let (near, mid, farthest) = (far(0.001), far(0.03), far(100.0));
        assert!(near < mid && mid < farthest, "{near} {mid} {farthest}");
        assert_eq!(farthest, 61);
    }

    #[test]
    fn a_given_duration_holds_for_any_distance_and_length() {
        for (lon, duration, steps) in [(100.0, 0.4, 4), (100.0, 10.0, 101), (0.001, 3.0, 31)] {
            let (got, _, map) = land(
                start(0.0, 0.0, 15.0, 0.0, None),
                fly_to(Some((lon, 40.0)), None, None, None, None, Some(duration)),
            );
            assert!(got.abs_diff(steps) <= 1, "{lon} {duration}: {got}");
            assert_eq!(map.center().lon, lon);
        }
    }

    #[test]
    fn even_across_the_world_the_climb_stops_at_zoom_2() {
        let (_, low, _) = land(
            start(139.69, 35.69, 15.0, 0.0, None),
            fly_to(Some((-40.31, -35.69)), None, None, None, None, Some(2.0)),
        );
        assert!((1.99..2.1).contains(&low), "lowest zoom {low}");
    }

    #[test]
    fn targets_past_the_mercator_limit_or_the_antimeridian_land() {
        let (_, _, map) = land(
            start(0.0, 0.0, 5.0, 0.0, None),
            fly_to(Some((-180.0, 89.0)), None, None, None, None, Some(0.3)),
        );
        assert_eq!(map.center().lon, 180.0);
        assert!((map.center().lat - geo::MAX_LAT).abs() < 1e-9);
    }

    #[test]
    fn a_turn_goes_the_way_and_the_amount_asked() {
        let mut map = start(0.0, 0.0, 5.0, 10.0, Some(40.0));
        for (turn, mid, end) in [(360.0, 190.0, 10.0), (-270.0, 235.0, 100.0)] {
            map.process_action(&MapAction::Fly {
                id: 1,
                to: fly_to(None, None, None, Some(turn), None, Some(0.2)),
            });
            map.step(0.1);
            assert!(angle(view(&map).heading, mid) < 1e-9, "{turn}");
            map.step(0.1);
            assert!(angle(view(&map).heading, end) < 1e-9, "{turn}");
            assert!(!map.easing());
        }
    }

    #[test]
    fn in_3d_a_target_without_heading_or_pitch_leaves_them_alone() {
        let (_, _, map) = land(
            start(0.0, 0.0, 5.0, 30.0, Some(50.0)),
            fly_to(Some((5.0, 0.0)), None, None, None, None, Some(0.2)),
        );
        assert!(angle(view(&map).heading, 30.0) < 1e-9);
        assert!((view(&map).user_pitch() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn a_pitch_out_of_range_lands_at_the_limit() {
        let (_, _, map) = land(
            start(0.0, 0.0, 5.0, 0.0, Some(30.0)),
            fly_to(None, None, None, None, Some(0.0), Some(0.3)),
        );
        assert_eq!(view(&map).pitch, crate::map::camera::MAX_PITCH);
    }

    #[test]
    fn a_3d_target_while_easing_out_goes_back_into_3d() {
        let mut map = start(0.0, 0.0, 5.0, 120.0, Some(60.0));
        map.process_action(&MapAction::Toggle3d);
        map.step(0.02);
        assert!(!map.mode_3d() && map.view3d().is_some());
        map.process_action(&MapAction::Fly {
            id: 1,
            to: FlyTo {
                change: CameraChange {
                    view3d: Some(true),
                    ..fly_to(
                        Some((5.0, 0.0)),
                        None,
                        Some(200.0),
                        None,
                        Some(40.0),
                        Some(0.2),
                    )
                    .change
                },
                turn: None,
                duration: Some(0.2),
            },
        });
        assert!(map.mode_3d());
        for _ in 0..20 {
            map.step(0.1);
        }
        assert_eq!(map.center().lon, 5.0);
        assert!(angle(view(&map).heading, 200.0) < 1e-9);
        assert!((view(&map).user_pitch() - 40.0).abs() < 1e-9);
    }

    #[test]
    fn a_flight_takes_its_duration_at_any_step_rate() {
        for n in [5, 60] {
            let mut map = start(0.0, 0.0, 3.0, 0.0, None);
            map.process_action(&MapAction::Fly {
                id: 1,
                to: fly_to(Some((10.0, 20.0)), Some(5.0), None, None, None, Some(1.0)),
            });
            for _ in 0..n {
                map.step(0.9 / f64::from(n));
            }
            assert!(map.take_ended().is_empty(), "{n}: landed before 1 s");
            assert!((0.0..10.0).contains(&map.center().lon), "{n}");
            for _ in 0..n {
                map.step(0.2 / f64::from(n));
            }
            assert_eq!(map.take_ended(), [(1, crate::map::Ended::Done)], "{n}");
        }
    }
}
