//! Where world coordinates land on a 3D frame: on the ground drawn
//! around the map center, and on the screen.

use super::camera::{Anchor, Camera, Dot};
use super::globe::Globe;
use super::relief::Relief;
use crate::geo::LonLat;

/// Where world coordinates land around the map center.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    pub(super) cam: &'a Camera,
    /// The terrain marks stand on.
    pub(super) relief: &'a Relief,
    pub(super) at: Anchor,
    /// The ball, seen from far out: what lies past its seam stands on it.
    pub(super) globe: Option<&'a Globe>,
}

impl Place<'_> {
    /// Height above the pivot of the ground drawn `east` and `north`
    /// metres from the center, lowered by the earth's curve.
    pub(super) fn height(&self, east: f32, north: f32) -> f32 {
        self.relief.height(&self.at, east, north) - self.drop(east, north)
    }

    /// Metres the earth's curve lowers the ground `east` and `north`
    /// metres from the center.
    pub(super) fn drop(&self, east: f32, north: f32) -> f32 {
        let [x, y] = self.cam.turn(east, north);
        self.cam.bend().drop(x, y)
    }

    /// Height above the pivot of a point `alt` metres above the sea,
    /// lowered by the earth's curve as the far ground is.
    pub(super) fn over_sea(&self, east: f32, north: f32, alt: f32) -> f32 {
        alt - self.relief.pivot - self.drop(east, north)
    }

    /// Screen dots of a point `up` meters above the ground at the center,
    /// or `None` behind the camera or past the far end.
    pub(super) fn screen(&self, east: f32, north: f32, up: f32) -> Option<(f32, f32)> {
        let [x, y] = self.cam.turn(east, north);
        let (sx, sy, _) = self.cam.project(x, y, up, self.cam.near_end)?;
        Some((sx, sy))
    }

    pub(super) fn spot(&self, g: &Globe, ll: LonLat, alt: f32, sea: bool) -> Option<Dot> {
        let cam = self.cam;
        if let Some(p) = self.near(ll, alt, sea)
            && cam.depth(p[1], p[2]) < g.seam
        {
            let (x, y, d) = cam.project(p[0], p[1], p[2], f32::MAX)?;
            return Some((x, y, 1.0 / d));
        }
        let p = g.place(ll, alt)?;
        let (x, y, d) = cam.project(p[0], p[1], p[2], f32::MAX)?;
        Some((x, y, 1.0 / d))
    }

    /// A point `alt` metres above the ground (the sea with `sea`) at `ll`
    /// on the turned ground, as nearer ground has it.
    pub(super) fn near(&self, ll: LonLat, alt: f32, sea: bool) -> Option<[f32; 3]> {
        let [east, north] = self.at.place(ll)?;
        let (east, north) = (east as f32, north as f32);
        let up = if sea {
            self.over_sea(east, north, alt)
        } else {
            alt + self.height(east, north)
        };
        let [x, y] = self.cam.turn(east, north);
        Some([x, y, up])
    }

    /// Screen dots of a point `alt` meters above the ground, or `None`
    /// behind the camera, past the far end or off screen. With `sea`,
    /// `alt` meters above the sea, with no far end.
    pub(super) fn at(&self, ll: LonLat, alt: f32, sea: bool) -> Option<(f32, f32)> {
        if let Some(g) = self.globe {
            let (x, y, _) = self.spot(g, ll, alt, sea)?;
            return self.cam.on_screen(x, y).then_some((x, y));
        }
        let [east, north] = self.at.place(ll)?;
        let (east, north) = (east as f32, north as f32);
        let (x, y) = if sea {
            let [tx, ty] = self.cam.turn(east, north);
            let up = self.over_sea(east, north, alt);
            let (x, y, _) = self.cam.project(tx, ty, up, f32::INFINITY)?;
            (x, y)
        } else {
            self.screen(east, north, alt + self.height(east, north))?
        };
        self.cam.on_screen(x, y).then_some((x, y))
    }
}
