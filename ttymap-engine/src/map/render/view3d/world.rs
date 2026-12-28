//! What the latest frame loaded of the world: the terrain, buildings,
//! bridge decks and place names, asked about without its camera.

use std::sync::{Arc, OnceLock};

use super::blocks::Hit;
use super::relief::Relief;
use super::tunnel::{Bores, ROOF};
use crate::geo::{self, LonLat};
use crate::map::render::frame::MapFrame;
use crate::map::render::places::{Recent, SharedPlaces, place_at, water_at};

/// Metres a deck may reach past its tile: the widest way's kerb, mitred,
/// stands 22 m off its line.
const DECK_REACH: f64 = 40.0;

/// Metres a waterway's band may reach past its tile: a river's kerb,
/// mitred, stands 20 m off its line.
const STREAM_REACH: f64 = 25.0;

/// The band of water a waterway line is drawn as at a point: metres
/// across, the metres above sea of its surface there, and the bearing in
/// degrees its line runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waterway {
    pub width: f32,
    pub surface: f32,
    pub bearing: f64,
}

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
    /// Its road tunnels, joined across tiles once asked about.
    bores: OnceLock<Bores>,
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
            bores: OnceLock::new(),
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
    /// sea), or deck whose slab reaches it, that a disc `width` metres across meets going `distance`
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
        // In a tunnel only its walls stand in the way.
        let bores = self.bores.get_or_init(|| Bores::new(relief, self.z));
        if let Some(hit) = bores.wall([t.x, t.y], u, len, r, alt) {
            return Some(hit.map(|(t, n, floor)| Wall {
                distance: t * m,
                top: floor + ROOF,
                facing: n[0].atan2(-n[1]).to_degrees().rem_euclid(360.0),
            }));
        }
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
                let ground = |p| relief.footing(x, ty, p);
                if let Some(hit) = blocks.wall(s, u, limit, r, alt, m as f32, ground) {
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

    /// Metres above sea of the top of the highest deck drawn over `ll`
    /// no higher than `alt`: `Some(None)` where there is none, `None`
    /// where the frame has no buildings or decks.
    pub fn deck(&self, ll: LonLat, alt: f32) -> Option<Option<f32>> {
        let (relief, t, size) = self.tile(ll)?;
        relief.blocks((t.x.floor() as i32).rem_euclid(size), t.y.floor() as i32)?;
        let m = geo::tile_meters(ll.lat, self.z);
        // A deck of the tile next door may reach over the border.
        let r = DECK_REACH / m;
        let tiles = |a: f64| (a - r).floor() as i32..=(a + r).floor() as i32;
        let mut best: Option<f32> = None;
        for ty in tiles(t.y).filter(|ty| (0..size).contains(ty)) {
            for tx in tiles(t.x) {
                let x = tx.rem_euclid(size);
                let Some(blocks) = relief.blocks(x, ty) else {
                    continue;
                };
                let p = [t.x - f64::from(tx), t.y - f64::from(ty)];
                if let Some(top) = blocks.deck(p, alt, m as f32, |p| relief.footing(x, ty, p)) {
                    best = Some(best.map_or(top, |b| b.max(top)));
                }
            }
        }
        Some(best)
    }

    /// Metres above sea of the floor of the road tunnel at `ll` whose
    /// bore, from its floor up `ROOF`, holds `alt`: `Some(None)` in none,
    /// `None` where the frame has no buildings.
    pub fn tunnel(&self, ll: LonLat, alt: f32) -> Option<Option<f32>> {
        let (relief, t, size) = self.tile(ll)?;
        relief.blocks((t.x.floor() as i32).rem_euclid(size), t.y.floor() as i32)?;
        let bores = self.bores.get_or_init(|| Bores::new(relief, self.z));
        Some(bores.floor_at([t.x, t.y], alt))
    }

    /// The band of the waterway drawn over `ll`, a river, canal or
    /// stream as wide as drawn, along all of its line, a water area's
    /// stretch too: `Some(None)` where none is, `None` where the frame
    /// has no buildings, as [`World::deck`].
    pub fn waterway(&self, ll: LonLat) -> Option<Option<Waterway>> {
        let (relief, t, size) = self.tile(ll)?;
        let (fx, fy) = (t.x.floor() as i32, t.y.floor() as i32);
        relief.blocks(fx.rem_euclid(size), fy)?;
        let m = geo::tile_meters(ll.lat, self.z);
        let r = STREAM_REACH / m;
        let tiles = |a: f64| (a - r).floor() as i32..=(a + r).floor() as i32;
        // Its own tile's first: the ground under it is that tile's.
        let mut near: Vec<(i32, i32)> = vec![(fx, fy)];
        for ty in tiles(t.y).filter(|ty| (0..size).contains(ty)) {
            near.extend(tiles(t.x).map(|tx| (tx, ty)).filter(|&k| k != (fx, fy)));
        }
        Some(near.into_iter().find_map(|(tx, ty)| {
            let x = tx.rem_euclid(size);
            let blocks = relief.blocks(x, ty)?;
            let p = [t.x - f64::from(tx), t.y - f64::from(ty)];
            let (width, surface, u) = blocks.stream(p, m as f32, |p| relief.footing(x, ty, p))?;
            Some(Waterway {
                width,
                surface,
                bearing: u[0].atan2(-u[1]).to_degrees().rem_euclid(360.0),
            })
        }))
    }

    /// Whether `ll` is water on the tiles about the frame's center; see
    /// [`water_at`].
    pub fn water(&self, ll: LonLat) -> Option<bool> {
        water_at(&self.places, ll)
    }

    /// The name of the place at `ll` from the tiles about the frame's
    /// center; see [`place_at`].
    pub fn place(&self, ll: LonLat, recent: &mut Recent, now: f64) -> Option<String> {
        place_at(&self.places, ll, recent, now)
    }
}

#[cfg(test)]
mod tests {
    use super::super::blocks::{Blocks, Slab};
    use super::super::deck::Deck;
    use super::super::tunnel::Bore;
    use super::*;
    use crate::map::terrain::grid::Grid;
    use crate::map::tile::TileKey;

    #[test]
    fn a_deck_is_nil_where_nothing_is_loaded_and_false_where_none_is() {
        let z = 15;
        let key = TileKey {
            z,
            x: 29100,
            y: 12903,
        };
        // Across the tile at its middle, 12 m over flat ground 5 m up.
        let deck = Slab {
            line: vec![[0.0, 0.5], [1.0, 0.5]],
            width: 20.0,
            high: 12.0,
            deck: Deck {
                way: 0,
                ring: 0,
                ends: [12.0, 12.0],
                inset: [0.0; 2],
                along: vec![0.0, 1.0],
                within: [0.0, 1.0],
                lift: Vec::new(),
            },
            joined: Vec::new(),
        };
        let mut relief = Relief::new(100, 100, 1.0, 5.0);
        relief.add_blocks(
            &key,
            &Arc::new(Blocks::new(&[], vec![deck], Vec::new(), 4096)),
        );
        let world = World::ground(z, Arc::new(relief));
        let at = |x: f64, y: f64| {
            let ll = geo::tile2ll(f64::from(key.x) + x, f64::from(key.y) + y, z);
            world.deck(ll, f32::INFINITY)
        };
        assert_eq!(at(0.5, 0.5), Some(Some(17.0)));
        assert_eq!(at(0.5, 0.2), Some(None), "loaded, no deck there");
        assert_eq!(at(1.5, 0.5), None, "the tile east is not loaded");
        let ll = geo::tile2ll(f64::from(key.x) + 0.5, f64::from(key.y) + 0.5, z);
        assert_eq!(World::default().deck(ll, 100.0), None, "before a frame");
    }

    #[test]
    fn a_tunnel_cut_at_a_tile_s_edge_has_a_floor_from_mouth_to_mouth_and_walls() {
        let z = 15;
        let (a, b) = (
            TileKey {
                z,
                x: 29100,
                y: 12903,
            },
            TileKey {
                z,
                x: 29101,
                y: 12903,
            },
        );
        // East from the middle of one tile to the middle of the next,
        // each tile's stretch cut at its buffer; the ground 100 m up at
        // the one mouth and 120 m at the other, a hill between.
        let bore = |line: Vec<[f32; 2]>, mouth| Bore {
            line,
            width: 10.0,
            mouth,
            way: 6,
        };
        let buffer = 64.0 / 4096.0;
        let mut relief = Relief::new(100, 100, 1.0, 5.0);
        for (key, line, mouth, ground) in [
            (
                &a,
                vec![[0.5, 0.5], [1.0 + buffer, 0.5]],
                [true, false],
                (100.0, 1.0),
            ),
            (
                &b,
                vec![[-buffer, 0.5], [0.5, 0.5]],
                [false, true],
                (120.0, -1.0),
            ),
        ] {
            let blocks = Blocks::new(&[], Vec::new(), vec![bore(line, mouth)], 4096);
            relief.add_blocks(key, &Arc::new(blocks));
            let (foot, east) = ground;
            let hill = move |[x, _]: [f32; 2]| foot + 400.0 * (east * (x - 0.5)).max(0.0);
            relief.add(key, &Arc::new(Grid::from_fn(hill)));
        }
        let world = World::ground(z, Arc::new(relief));
        let ll = |x: f64, y: f64| geo::tile2ll(f64::from(a.x) + x, f64::from(a.y) + y, z);
        let floor = |x: f64, y: f64, alt: f32| world.tunnel(ll(x, y), alt).unwrap();
        let near = |got: Option<f32>, want: f32| got.is_some_and(|g| (g - want).abs() < 0.01);
        assert!(
            near(floor(0.75, 0.5, 106.0), 105.0),
            "{:?}",
            floor(0.75, 0.5, 106.0)
        );
        assert!(
            near(floor(1.0, 0.5, 111.0), 110.0),
            "{:?}",
            floor(1.0, 0.5, 111.0)
        );
        assert!(
            near(floor(1.25, 0.5, 116.0), 115.0),
            "{:?}",
            floor(1.25, 0.5, 116.0)
        );
        assert_eq!(floor(0.75, 0.5, 300.0), None, "over the hill");
        assert_eq!(floor(0.75, 0.51, 106.0), None, "beside it");
        assert_eq!(floor(0.49, 0.5, 100.5), None, "out of its mouth");

        let wall = |heading: f64| {
            let w = world.wall(ll(0.75, 0.5), 106.0, heading, 50.0, 2.0);
            w.unwrap().map(|w| (w.distance, w.facing))
        };
        assert_eq!(wall(90.0), None, "along it");
        assert_eq!(wall(270.0), None, "out by its mouth");
        let (d, facing) = wall(0.0).unwrap();
        assert!(
            (3.5..=4.0).contains(&d) && (facing - 180.0).abs() < 1.0,
            "{d} {facing}"
        );
    }
    #[test]
    fn a_waterway_answers_its_width_surface_and_bearing_with_no_step_between_tiles() {
        use super::super::stream::Stream;

        let z = 15;
        let (a, b) = (
            TileKey {
                z,
                x: 29100,
                y: 12903,
            },
            TileKey {
                z,
                x: 29101,
                y: 12903,
            },
        );
        // North-east across the border of two tiles, each with its own
        // stretch out into its buffer; the ground falls eastward.
        let buffer = 64.0 / 4096.0;
        let mut relief = Relief::new(100, 100, 1.0, 5.0);
        for (key, line, east) in [
            (
                &a,
                vec![[0.5, 0.75], [1.0 + buffer, 0.5 - buffer / 2.0]],
                0.0,
            ),
            (&b, vec![[-buffer, 0.5 + buffer / 2.0], [0.5, 0.25]], 1.0),
        ] {
            let stream = Stream { line, width: 20.0 };
            let blocks = Blocks::new(&[], Vec::new(), Vec::new(), 4096).with_streams(vec![stream]);
            relief.add_blocks(key, &Arc::new(blocks));
            let fall = move |[x, _]: [f32; 2]| 200.0 - 50.0 * (x + east);
            relief.add(key, &Arc::new(Grid::from_fn(fall)));
        }
        let world = World::ground(z, Arc::new(relief));
        let ll = |x: f64, y: f64| geo::tile2ll(f64::from(a.x) + x, f64::from(a.y) + y, z);
        let w = world.waterway(ll(0.75, 0.625)).unwrap().unwrap();
        assert_eq!(w.width, 20.0);
        assert!((w.surface - 162.5).abs() < 0.1, "{w:?}");
        // Two east for one north, in Mercator's square tiles.
        assert!((w.bearing - 63.43).abs() < 0.01, "{w:?}");
        let mut last = None;
        for i in 0..=40 {
            let x = 0.95 + 0.1 * f64::from(i) / 40.0;
            let y = 0.5 - (x - 1.0) / 2.0;
            let w = world.waterway(ll(x, y)).unwrap().unwrap();
            if let Some(l) = last {
                let step: f32 = w.surface - l;
                assert!(step.abs() < 0.2, "{x}: {} after {l}", w.surface);
            }
            last = Some(w.surface);
        }
        assert_eq!(world.waterway(ll(0.75, 0.2)), Some(None), "beside it");
        assert_eq!(
            world.waterway(ll(0.5, 1.5)),
            None,
            "the tile south is not loaded"
        );
        assert_eq!(
            World::default().waterway(ll(0.75, 0.625)),
            None,
            "before a frame"
        );
    }
}
