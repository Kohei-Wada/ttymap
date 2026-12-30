//! What the latest frame loaded of the world: the terrain, buildings,
//! bridge decks and place names, asked about without its camera, and the
//! trees it drew.

use std::sync::{Arc, OnceLock};

use super::blocks::{Hit, ray_circle};
use super::relief::Relief;
use super::stands::{self, CROWN_M, FAR_M, TALL, WIDE};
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

/// A path that turns into a tree by less than this, the sine of the
/// angle, runs along it.
const GRAZE: f64 = 1e-3;

/// The band of water a waterway line is drawn as at a point: metres
/// across, the metres above sea of its surface there, and the bearing in
/// degrees its line runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waterway {
    pub width: f32,
    pub surface: f32,
    pub bearing: f64,
}

/// The first building or tree in the way of a path: metres along it, its
/// top in metres above sea, and the bearing in degrees its wall faces.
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
    /// Where the frame's eye stood, on the tiles at its zoom, and its
    /// metres above sea: the trees drawn are those about it.
    eye: Option<([f64; 2], f32)>,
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
                let (mut cam, at, _) =
                    super::camera::frame(frame.center, frame.zoom, view, screen, rise);
                cam.raise(relief.lift);
                let [east, north] = cam.unturn([0.0, -cam.dist * cam.cos_p]);
                let (x, y) = at.tile(east, north);
                let eye = ([x, y], relief.pivot + cam.eye_z());
                World {
                    eye: Some(eye),
                    ..Self::ground(at.z, relief)
                }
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
            eye: None,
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
    /// sea), or deck whose slab reaches it, or with `trees` tree the frame
    /// drew, that a disc `width` metres across meets going `distance`
    /// metres along `heading` (degrees) from `ll`: `Some(None)` when the
    /// path is clear as far as buildings are in, `None` where the frame
    /// has none at its start.
    #[allow(clippy::too_many_arguments)]
    pub fn wall(
        &self,
        ll: LonLat,
        alt: f32,
        heading: f64,
        distance: f64,
        width: f64,
        trees: bool,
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
        if trees {
            let limit = best.map_or(len, |b| b.t);
            best = self.tree([t.x, t.y], u, limit, r, alt, m).or(best);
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

    /// The first tree the frame drew that a disc of radius `r` meets at
    /// `alt` going less than `len` from `s` along the unit `u` (tiles at
    /// the frame's zoom, `m` metres each). One it starts in counts only on
    /// the way further in, so nothing is held in a tree.
    fn tree(&self, s: [f64; 2], u: [f64; 2], len: f64, r: f64, alt: f32, m: f64) -> Option<Hit> {
        let relief = self.relief.as_deref()?;
        let ([ex, ey], eye_alt) = self.eye?;
        let size = geo::tile_grid_size(self.z);
        let around = f64::from(size);
        let eye = [ex + around * ((s[0] - ex) / around).round(), ey];
        let reach = r + f64::from(TALL.1 * WIDE) / m;
        // Only the stretch where trees are drawn about the eye.
        let w = [eye[0] - s[0], eye[1] - s[1]];
        let (ahead, off) = (w[0] * u[0] + w[1] * u[1], w[0] * u[1] - w[1] * u[0]);
        let far = f64::from(FAR_M) / m + reach;
        let half = (far * far - off * off).max(0.0).sqrt();
        let (from, to) = ((ahead - half).max(0.0), (ahead + half).min(len));
        if from >= to {
            return None;
        }
        let at = |t: f64| [s[0] + u[0] * t, s[1] + u[1] * t];
        let (a, b) = (at(from), at(to));
        let tiles =
            |a: f64, b: f64| (a.min(b) - reach).floor() as i32..=(a.max(b) + reach).floor() as i32;
        // The nearest, and of those it stands in the one it heads into most.
        let mut best: Option<(Hit, f64)> = None;
        for ty in tiles(a[1], b[1]).filter(|ty| (0..size).contains(ty)) {
            for tx in tiles(a[0], b[0]) {
                let x = tx.rem_euclid(size);
                let Some(stands) = relief.trees(x, ty) else {
                    continue;
                };
                let corner = [f64::from(tx), f64::from(ty)];
                let start = [a[0] - corner[0], a[1] - corner[1]];
                let footing = |p: [f64; 2]| {
                    relief.footing(
                        x,
                        ty,
                        [(p[0] - corner[0]) as f32, (p[1] - corner[1]) as f32],
                    )
                };
                stands.along(start, u, to - from, reach, |p, h| {
                    let c = [corner[0] + f64::from(p[0]), corner[1] + f64::from(p[1])];
                    let foot = relief.footing(x, ty, p);
                    let (tall, up) = (stands::tall(h), alt - foot);
                    if up >= tall {
                        return;
                    }
                    let over = (c[0] - eye[0]).hypot(c[1] - eye[1]) * m;
                    if !stands::drawn((over as f32).hypot(foot - eye_alt), h) {
                        return;
                    }
                    // On a slope what is low over its own ground is low too.
                    let along = (c[0] - s[0]) * u[0] + (c[1] - s[1]) * u[1];
                    let low = up < CROWN_M || alt - footing(at(along.clamp(0.0, len))) < CROWN_M;
                    let r = r + f64::from(stands::girth(tall, up, low)) / m;
                    let off = [s[0] - c[0], s[1] - c[1]];
                    let d = off[0].hypot(off[1]);
                    let t = if d > r {
                        ray_circle(s, u, c, r)
                    } else {
                        Some(0.0)
                    };
                    let Some(t) = t.filter(|&t| t < len) else {
                        return;
                    };
                    let q = at(t);
                    let n = [q[0] - c[0], q[1] - c[1]];
                    let l = n[0].hypot(n[1]);
                    if l == 0.0 {
                        return;
                    }
                    let normal = [n[0] / l, n[1] / l];
                    let into = normal[0] * u[0] + normal[1] * u[1];
                    if into > -GRAZE {
                        return;
                    }
                    if best.is_none_or(|(b, i)| t < b.t || t == b.t && into < i) {
                        let top = foot + tall;
                        best = Some((Hit { t, top, normal }, into));
                    }
                });
            }
        }
        best.map(|(hit, _)| hit)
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
            let w = world.wall(ll(0.75, 0.5), 106.0, heading, 50.0, 2.0, true);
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
    /// The tile and zoom of the wood below, and its flat ground's height.
    const WOOD: (u32, i32, i32, f32) = (14, 14549, 6451, 100.0);

    /// The trees of a wood over the whole tile, as `(tile units, tall)`.
    fn wood() -> Vec<([f32; 2], f32)> {
        standing(|_| true)
            .within([0.5, 0.5], 0.1)
            .map(|(p, h)| (p, stands::tall(h)))
            .collect()
    }

    fn standing(keep: impl Fn([f32; 2]) -> bool) -> stands::Stands {
        stands::Stands::of(
            &TileKey::new(WOOD.0, WOOD.1, WOOD.2),
            keep,
            &stands::Clear::default(),
        )
    }

    /// A world of the trees `keep` picks from the wood, drawn from an eye
    /// 50 m over the tile's middle, on ground rising `slope` a metre east.
    fn trees_of(slope: f32, keep: impl Fn([f32; 2]) -> bool) -> World {
        let key = TileKey::new(WOOD.0, WOOD.1, WOOD.2);
        let mut relief = Relief::new(100, 100, 1.0, WOOD.3);
        relief.add_blocks(&key, &Arc::new(Blocks::default()));
        relief.add_trees(&key, &Arc::new(standing(keep)));
        let m = metres();
        relief.add(
            &key,
            &Arc::new(Grid::from_fn(move |p| {
                WOOD.3 + 2000.0 * slope.abs() + slope * (p[0] - 0.5) * m as f32
            })),
        );
        World {
            eye: Some((
                [f64::from(WOOD.1) + 0.5, f64::from(WOOD.2) + 0.5],
                WOOD.3 + 2000.0 * slope.abs() + 50.0,
            )),
            ..World::ground(WOOD.0, Arc::new(relief))
        }
    }

    fn metres() -> f64 {
        geo::tile_meters(spot([0.5, 0.5], 0.0, 0.0).lat, WOOD.0)
    }

    /// The point `east`, `north` metres from `p` on the wood's tile.
    fn spot(p: [f32; 2], east: f64, north: f64) -> LonLat {
        let y = f64::from(WOOD.2) + f64::from(p[1]);
        let m = geo::tile_meters(geo::tile2ll(0.0, y, WOOD.0).lat, WOOD.0);
        geo::tile2ll(
            f64::from(WOOD.1) + f64::from(p[0]) + east / m,
            y - north / m,
            WOOD.0,
        )
    }

    /// Its trees nearest the tile's middle that are over 15 m tall.
    fn a_tree() -> ([f32; 2], f32) {
        let off = |p: [f32; 2]| (p[0] - 0.5).hypot(p[1] - 0.5);
        (wood().into_iter())
            .filter(|t| t.1 > 15.0)
            .min_by(|a, b| off(a.0).total_cmp(&off(b.0)))
            .unwrap()
    }

    #[test]
    fn low_down_a_tree_stops_things_by_its_trunk() {
        let (p, tall) = a_tree();
        let world = trees_of(0.0, |q| q == p);
        let meet = |north: f64, up: f32| {
            let from = spot(p, -20.0, north);
            world
                .wall(from, WOOD.3 + up, 90.0, 40.0, 2.0, true)
                .unwrap()
        };
        let w = meet(0.0, 1.0).expect("into the trunk");
        assert!((w.distance - 18.7).abs() < 0.02, "{w:?}");
        assert!((w.top - WOOD.3 - tall).abs() < 0.01, "{w:?}");
        assert!((w.facing - 270.0).abs() < 0.1, "{w:?}");
        assert_eq!(meet(1.4, 1.0), None, "beside the trunk, under the cone");
        let from = spot(p, -20.0, 0.0);
        let without = world.wall(from, WOOD.3 + 1.0, 90.0, 40.0, 2.0, false);
        assert_eq!(without, Some(None), "asked without the trees");
    }

    #[test]
    fn a_car_passes_between_two_trunks() {
        let near =
            |a: [f32; 2], b: [f32; 2]| f64::from((a[0] - b[0]).hypot(a[1] - b[1])) * metres();
        let all = wood();
        let (a, b) = (all.iter())
            .flat_map(|a| all.iter().map(move |b| (a.0, b.0)))
            .find(|&(a, b)| (4.0..4.5).contains(&near(a, b)))
            .unwrap();
        let world = trees_of(0.0, |q| q == a || q == b);
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let across = f64::from(b[0] - a[0])
            .atan2(-f64::from(b[1] - a[1]))
            .to_degrees()
            + 90.0;
        let (e, n) = (across.to_radians().sin(), across.to_radians().cos());
        let meet = |up: f32| {
            let from = spot(mid, -15.0 * e, -15.0 * n);
            world
                .wall(from, WOOD.3 + up, across, 30.0, 2.4, true)
                .unwrap()
        };
        assert_eq!(meet(1.0), None, "between the trunks");
        assert!(meet(CROWN_M + 0.1).is_some(), "their cones meet");
    }

    #[test]
    fn higher_up_its_cone_does_and_nothing_over_its_top() {
        let (p, tall) = a_tree();
        let world = trees_of(0.0, |q| q == p);
        let meet = |up: f32| {
            let from = spot(p, -20.0, 0.0);
            let w = world.wall(from, WOOD.3 + up, 90.0, 40.0, 2.0, true);
            w.unwrap().map(|w| w.distance)
        };
        for up in [6.0, 10.0, 14.0] {
            let want = 20.0 - 1.0 - f64::from((tall - up) * WIDE);
            assert!(
                (meet(up).unwrap() - want).abs() < 0.02,
                "{up}: {:?}",
                meet(up)
            );
        }
        assert_eq!(meet(tall + 0.1), None);
    }

    #[test]
    fn what_starts_in_a_tree_gets_out_of_it_but_no_further_in() {
        let (p, _) = a_tree();
        let world = trees_of(0.0, |q| q == p);
        for up in [1.0, 8.0] {
            let meet = |heading: f64| {
                let from = spot(p, -0.5, 0.0);
                world
                    .wall(from, WOOD.3 + up, heading, 10.0, 2.0, true)
                    .unwrap()
            };
            for out in [180.0, 200.0, 270.0, 340.0, 360.0] {
                assert_eq!(meet(out), None, "{up} m up, out at {out}");
            }
            assert_eq!(meet(90.0).map(|w| w.distance), Some(0.0));
            let middle = world.wall(spot(p, 0.0, 0.0), WOOD.3 + up, 90.0, 10.0, 2.0, true);
            assert_eq!(middle, Some(None), "from its very middle");
        }
    }

    #[test]
    fn down_a_steep_slope_what_is_low_over_its_ground_meets_trunks() {
        let (p, _) = a_tree();
        let world = trees_of(0.7, |q| q == p);
        let from = spot(p, 9.0, 1.5);
        let alt = world.elevation(from).unwrap() + 1.0;
        assert!(alt - world.elevation(spot(p, 0.0, 0.0)).unwrap() > CROWN_M);
        assert_eq!(world.wall(from, alt, 270.0, 4.0, 2.0, true), Some(None));
        assert!(
            world
                .wall(from, alt + 5.0, 270.0, 9.0, 2.0, true)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_tree_too_far_from_the_eye_to_be_drawn_stops_nothing() {
        let far = 1.05 * f64::from(FAR_M) / metres();
        let at = |p: [f32; 2]| f64::from(p[0] - 0.5).hypot(f64::from(p[1] - 0.5));
        let world = trees_of(0.0, |p| at(p) > far);
        let meet = |x: f32| {
            world.wall(
                spot([x, 0.5], 0.0, 0.0),
                WOOD.3 + 1.0,
                90.0,
                300.0,
                30.0,
                true,
            )
        };
        assert_eq!(meet(0.5 + far as f32), Some(None));
        let all = trees_of(0.0, |_| true);
        let near = all.wall(
            spot([0.5, 0.5], 0.0, 0.0),
            WOOD.3 + 1.0,
            90.0,
            300.0,
            30.0,
            true,
        );
        assert!(near.unwrap().is_some());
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
