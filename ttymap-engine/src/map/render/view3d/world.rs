//! What the latest frame loaded of the world: the terrain, buildings
//! and place names, asked about without its camera.

use std::sync::Arc;

use super::blocks::Hit;
use super::lens::Relief;
use crate::geo::{self, LonLat};
use crate::map::render::frame::MapFrame;
use crate::map::render::places::{Recent, SharedPlaces, place_at};

/// The first building in the way of a path: metres along it, its roof
/// in metres above sea, and the bearing in degrees its wall faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub distance: f64,
    pub top: f32,
    pub facing: f64,
}

/// The terrain and buildings a 3D frame was drawn on, at its tile zoom,
/// and the place names of the tiles about its center. Empty before the
/// first frame; without terrain or buildings on the flat map.
#[derive(Clone, Default)]
pub struct World {
    z: u32,
    relief: Option<Arc<Relief>>,
    /// Zooms of the far grids, finest first.
    pub(super) far_zooms: Vec<u32>,
    places: Vec<SharedPlaces>,
}

impl World {
    /// What `frame` loaded.
    pub fn new(frame: &MapFrame) -> Self {
        let mut world = match frame.view3d.zip(frame.relief.clone()) {
            Some((view, relief)) => {
                let screen = (relief.width, relief.height, relief.aspect);
                let rise = relief.rise as f32;
                let (_, at, _) = super::camera::frame(frame.center, frame.zoom, view, screen, rise);
                Self::ground(at.z, relief)
            }
            None => Self::default(),
        };
        world.places = frame.places.clone();
        world
    }

    /// The terrain and buildings of `relief`, drawn on tiles at zoom `z`.
    pub(super) fn ground(z: u32, relief: Arc<Relief>) -> Self {
        let mut far_zooms: Vec<u32> = relief
            .far_grids
            .iter()
            .map(|((z, _, _), _)| *z)
            .filter(|&t| t <= z)
            .collect();
        far_zooms.dedup();
        far_zooms.reverse();
        World {
            z,
            relief: Some(relief),
            far_zooms,
            places: Vec::new(),
        }
    }

    /// Where `ll` falls on the tiles at the frame's zoom, and how many
    /// there are across; `None` off the map or with no terrain.
    fn tile(&self, ll: LonLat) -> Option<(&Relief, geo::TileCoord, i32)> {
        let relief = self.relief.as_deref()?;
        let t = geo::ll2tile(ll.lon, ll.lat, self.z);
        let size = geo::tile_grid_size(self.z);
        (t.x.is_finite() && (0.0..f64::from(size)).contains(&t.y)).then_some((relief, t, size))
    }

    /// Metres above sea level of the terrain the frame was drawn on at
    /// `ll`: a near tile's, else a far tile's in whole metres. `None`
    /// where the frame has no terrain.
    pub fn elevation(&self, ll: LonLat) -> Option<f32> {
        let (relief, t, size) = self.tile(ll)?;
        let at = |x: f64, y: f64| [(x - x.floor()) as f32, (y - y.floor()) as f32];
        let near = (t.x.floor() as i32).rem_euclid(size);
        if let Some(g) = relief.grid(near, t.y.floor() as i32) {
            return Some(g.at(at(t.x, t.y)));
        }
        self.far_zooms.iter().find_map(|&zt| {
            let s = f64::from(1u32 << (self.z - zt));
            let (x, y) = (t.x / s, t.y / s);
            let wrap = (x.floor() as i32).rem_euclid(geo::tile_grid_size(zt));
            let (g, cells) = relief.far_grid(zt, wrap, y.floor() as i32)?;
            Some(g.on(cells, at(x, y)))
        })
    }

    /// Metres above sea of the roof of the building drawn over `ll`,
    /// the highest there: `Some(None)` over open ground, a courtyard
    /// too, and `None` where the frame has no buildings.
    pub fn roof(&self, ll: LonLat) -> Option<Option<f32>> {
        let (relief, t, size) = self.tile(ll)?;
        let (tx, ty) = (t.x.floor(), t.y.floor());
        let (x, y) = ((tx as i32).rem_euclid(size), ty as i32);
        let blocks = relief.blocks(x, y)?;
        Some(blocks.roof([t.x - tx, t.y - ty], |p| relief.footing(x, y, p)))
    }

    /// The first building whose roof stands above `alt` (metres above
    /// sea) that a disc `width` metres across meets going `distance`
    /// metres along `heading` (degrees) from `ll`: `Some(None)` when the
    /// path is clear as far as buildings are in, `None` where the frame
    /// has none at its start.
    pub fn wall(
        &self,
        ll: LonLat,
        alt: f32,
        heading: f64,
        distance: f64,
        width: f64,
    ) -> Option<Option<Wall>> {
        let (relief, t, size) = self.tile(ll)?;
        relief.blocks((t.x.floor() as i32).rem_euclid(size), t.y.floor() as i32)?;
        let m = geo::tile_meters(ll.lat, self.z);
        let h = heading.to_radians();
        let u = [h.sin(), -h.cos()];
        let (len, r) = (distance.max(0.0) / m, width.max(0.0) / 2.0 / m);
        let e = [t.x + u[0] * len, t.y + u[1] * len];
        let tiles = |a: f64, b: f64| (a.min(b) - r).floor() as i32..=(a.max(b) + r).floor() as i32;
        let mut best: Option<Hit> = None;
        for ty in tiles(t.y, e[1]) {
            if !(0..size).contains(&ty) {
                continue;
            }
            for tx in tiles(t.x, e[0]) {
                let x = tx.rem_euclid(size);
                let Some(blocks) = relief.blocks(x, ty) else {
                    continue;
                };
                let s = [t.x - f64::from(tx), t.y - f64::from(ty)];
                let limit = best.map_or(len, |b| b.t);
                if let Some(hit) = blocks.wall(s, u, limit, r, alt, |p| relief.footing(x, ty, p)) {
                    best = Some(hit);
                }
            }
        }
        Some(best.map(|b| {
            Wall {
                distance: b.t * m,
                top: b.top,
                facing: b.normal[0]
                    .atan2(-b.normal[1])
                    .to_degrees()
                    .rem_euclid(360.0),
            }
        }))
    }

    /// The name of the place at `ll` from the tiles about the frame's
    /// center; see [`place_at`].
    pub fn place(&self, ll: LonLat, recent: &mut Recent, now: f64) -> Option<String> {
        place_at(&self.places, ll, recent, now)
    }
}
