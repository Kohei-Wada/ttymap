//! Terrain for the 3D view: each tile's ground is a grid raised to its
//! real elevation (AWS Terrain Tiles), rasterized into a depth buffer
//! that hides what lies behind a ridge. Slopes turned away from the
//! light get dots colored by elevation, and big ridges an outline.
//! In a city with the camera close, or wherever the terrain in sight is
//! flat, the dots thin out so a city reads as it does on flat ground.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::camera::{Camera, NEAR, Placement};
use super::scene::{Ground, Scene};
use crate::map::render::renderer::Renderer;
use crate::map::terrain::dem::{DemTile, TILE};
use crate::map::terrain::source::{DemCache, Lookup};
use crate::map::tile::decode::DecodedTile;
use crate::map::tile::{PropertyValue, TileKey};
use crate::theme::ColorPalette;
use crate::theme::palette::mix;

/// Grid cells across a tile. The DEM is read at the tile's zoom − 3, so
/// one cell is one DEM pixel.
pub(crate) const N: usize = 32;
/// Zooms finer than one pixel a cell that the ground under roads and
/// buildings is also read at, each corner the mean of the cell around
/// it. The DEM is a surface model with two kinds of false bumps: the
/// coarser Terrarium tiles ring along shores (single pixels hundreds of
/// metres off, where the finer ones are calm), and the finer tiles stand
/// clusters of tall buildings up as hills (the coarser ones blur them).
/// The ground takes the lower of the two reads.
const FINER: u32 = 2;
/// Inverse-depth jump a ridge outline needs.
const RIDGE: f32 = 0.15;
/// Ridge outlines shorter than this many braille dots are dropped.
const RIDGE_MIN_LEN: usize = 16;
/// Metres per ramp color.
const RAMP_STEP: u16 = 100;
/// Where the ramp turns to snow; lit ground above it gets sparse dots too.
const SNOW: u16 = 3500;
/// Light from the north-west, 45 degrees up, fixed to the world.
const LIGHT: [f32; 3] = [-0.5, 0.5, std::f32::consts::FRAC_1_SQRT_2];
/// Lighting of flat ground, 0 dark to 255 lit.
pub(super) const FLAT: u8 = 180;
/// Dither density, in eighths, of a slope lit less than each bound.
const DOTS: [(u8, u8); 3] = [(77, 3), (128, 2), (166, 1)];
/// Land cover cells across a tile.
const COVER: usize = 64;

/// Earth's radius in metres, bent by refraction (k = 0.13) as the eye
/// sees it, for the drop of far terrain below the horizon.
const EARTH_R: f32 = 6_371_000.0 / (1.0 - 0.13);
/// Share of braille cells that keep their dots on far terrain where it
/// starts and at the horizon.
const FAR_DOTS: (f32, f32) = (0.8, 0.25);
/// Zooms between a far terrain tile and the vector tile its water
/// comes from.
const FAR_COVER_UP: u32 = 2;
/// Share of braille cells that keep the far ground's dots where the
/// fog starts and where it is thickest.
const FOG_DOTS: (f32, f32) = (1.0, 0.3);
/// How far toward the sky's color the fog turns what it covers.
const FOG_TINT: f32 = 0.7;
/// Share of the way to the horizon from which the top of the ground is
/// taken for the horizon, not a nearer edge.
pub(super) const HORIZON_SHARE: f32 = 0.6;
/// Share of the way to the horizon past which far terrain gets no
/// outline, so its cut edge does not draw a false skyline.
const FAR_OUTLINE: f32 = 0.85;

/// Relief in sight, in metres, from which the dots start to show and at
/// which all of them do, with the camera close (buildings stand) and far.
const RELIEF_CLOSE: (f32, f32) = (900.0, 1800.0);
const RELIEF_FAR: (f32, f32) = (250.0, 800.0);
/// Camera distances, in metres, between close and far.
const DIST: (f32, f32) = (6000.0, 20000.0);
/// Relief in sight, in metres, over which countryside gets its dots at
/// any distance.
const RELIEF_COUNTRY: (f32, f32) = (300.0, 600.0);
/// Ways per tile in sight over which the view turns from countryside
/// to city.
const WAYS_CITY: (f32, f32) = (40.0, 160.0);

/// How much of the slope dots and ridge outlines to keep, 0 to 1.
/// `relief` is the span of elevation in sight, `dist` the camera's
/// distance from the map center, both in metres, and `ways` the mean
/// count of ways on a tile in sight. Close up, a city's hills stay a
/// hint and only mountains keep their dots; from afar, hills show too.
/// Countryside, with few ways, keeps the dots of low mountains close up.
pub(super) fn quiet(relief: f32, dist: f32, ways: f32) -> f32 {
    let t = smooth(dist, DIST);
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let city = smooth(
        relief,
        (
            lerp(RELIEF_CLOSE.0, RELIEF_FAR.0),
            lerp(RELIEF_CLOSE.1, RELIEF_FAR.1),
        ),
    );
    let country = smooth(relief, RELIEF_COUNTRY) * (1.0 - smooth(ways, WAYS_CITY));
    city.max(country)
}

fn smooth(x: f32, (lo, hi): (f32, f32)) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Elevations in metres at the (N+1)² corners of an N×N grid over a tile.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Grid {
    pub(super) h: Vec<f32>,
    pub(super) lo: f32,
    pub(super) hi: f32,
}

impl Grid {
    #[cfg(test)]
    pub(crate) fn from_fn(f: impl Fn([f32; 2]) -> f32) -> Self {
        let w = N + 1;
        let h: Vec<f32> = (0..w * w)
            .map(|k| f([(k % w) as f32 / N as f32, (k / w) as f32 / N as f32]))
            .collect();
        let lo = h.iter().copied().fold(f32::MAX, f32::min);
        let hi = h.iter().copied().fold(f32::MIN, f32::max);
        Grid { h, lo, hi }
    }

    /// Bilinear height at a point in tile units.
    pub(super) fn at(&self, p: [f32; 2]) -> f32 {
        let n = N as f32;
        let u = (p[0] * n).clamp(0.0, n);
        let v = (p[1] * n).clamp(0.0, n);
        let i = (u as usize).min(N - 1);
        let j = (v as usize).min(N - 1);
        let (fu, fv) = (u - i as f32, v - j as f32);
        let w = N + 1;
        let h = |i: usize, j: usize| self.h[j * w + i];
        let top = h(i, j) + (h(i + 1, j) - h(i, j)) * fu;
        let bot = h(i, j + 1) + (h(i + 1, j + 1) - h(i, j + 1)) * fu;
        top + (bot - top) * fv
    }
}

/// The grid for one tile, or `None` while a DEM tile it needs is on its
/// way. `center` (tile units at zoom `cz`) orders the fetches by distance,
/// so near terrain comes before the coarser far terrain. Tiles at `cz`
/// carry roads and buildings and are also read [`FINER`].
pub(crate) fn grid(key: &TileKey, dem: &mut DemCache, center: (f64, f64), cz: u32) -> Option<Grid> {
    grid_from(key, &mut |k, d| dem.lookup(k, d), center, cz)
}

/// [`grid`] reading DEM tiles from `dem` (a key and its squared distance
/// from the view, in tiles at its zoom, to order fetches).
fn grid_from(
    key: &TileKey,
    dem: &mut impl FnMut(&TileKey, f64) -> Lookup,
    center: (f64, f64),
    cz: u32,
) -> Option<Grid> {
    let shift = (TILE / N).trailing_zeros();
    let coarse = key.z.saturating_sub(shift).min(15);
    let mut h = corners(key, dem, center, cz, coarse);
    if key.z >= cz && coarse < 15 {
        let fine = corners(key, dem, center, cz, (coarse + FINER).min(15));
        h = h
            .zip(fine)
            .map(|(h, fine)| h.iter().zip(fine).map(|(&a, b)| a.min(b)).collect());
    }
    let h = h?;
    let lo = h.iter().copied().fold(f32::MAX, f32::min);
    let hi = h.iter().copied().fold(f32::MIN, f32::max);
    Some(Grid { h, lo, hi })
}

/// Elevations at a tile's grid corners read from the DEM at zoom `zd`:
/// at one pixel a cell, between the pixels around each corner; finer,
/// the mean of the cell around it. `None` while a DEM tile is on its way.
fn corners(
    key: &TileKey,
    dem: &mut impl FnMut(&TileKey, f64) -> Lookup,
    center: (f64, f64),
    cz: u32,
    zd: u32,
) -> Option<Vec<f32>> {
    let shift = (TILE / N).trailing_zeros();
    let sub = 1i64 << (zd + shift - key.z.min(zd + shift));
    let s = f64::from(1u32 << (key.z - zd));
    // A DEM tile across, in tiles at `cz`.
    let unit = (f64::from(cz) - f64::from(zd)).exp2();
    let center = (center.0 / unit, center.1 / unit);
    let px = TILE as f64 / s;
    let world = (1i64 << zd) * TILE as i64;
    let mut tiles: HashMap<(i64, i64), Option<Arc<DemTile>>> = HashMap::new();
    let mut pending = false;
    let mut pixel = |gx: i64, gy: i64| -> f32 {
        let gx = gx.rem_euclid(world);
        let gy = gy.clamp(0, world - 1);
        let (tx, ty) = (gx / TILE as i64, gy / TILE as i64);
        let t = tiles.entry((tx, ty)).or_insert_with(|| {
            let k = TileKey::new(zd, tx as i32, ty as i32);
            let d = (tx as f64 - center.0).powi(2) + (ty as f64 - center.1).powi(2);
            match dem(&k, d * unit * unit) {
                Lookup::Ready(t) => Some(t),
                Lookup::Missing => None,
                Lookup::Pending => {
                    pending = true;
                    None
                }
            }
        });
        t.as_ref().map_or(0.0, |t| {
            t.heights[(gy % TILE as i64) as usize * TILE + (gx % TILE as i64) as usize]
        })
    };
    let w = N + 1;
    let mut h = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            let height = if sub == 1 {
                let gx = (f64::from(key.x) + i as f64 / N as f64) * px - 0.5;
                let gy = (f64::from(key.y) + j as f64 / N as f64) * px - 0.5;
                let (x0, y0) = (gx.floor(), gy.floor());
                let (fx, fy) = ((gx - x0) as f32, (gy - y0) as f32);
                let (x0, y0) = (x0 as i64, y0 as i64);
                // The sea floor is drawn as the sea.
                let mut at = |x, y| pixel(x, y).max(0.0);
                let a = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
                let b = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
                a + (b - a) * fy
            } else {
                // The corner lies between pixels: the cell around it is
                // `sub` whole pixels across.
                let x0 = (i64::from(key.x) * N as i64 + i as i64) * sub - sub / 2;
                let y0 = (i64::from(key.y) * N as i64 + j as i64) * sub - sub / 2;
                let mut sum = 0.0;
                for y in y0..y0 + sub {
                    for x in x0..x0 + sub {
                        sum += pixel(x, y);
                    }
                }
                // Averaged before the sea floor is cut away, so a shore's
                // ringing cancels.
                (sum / (sub * sub) as f32).max(0.0)
            };
            h.push(height);
        }
    }
    (!pending).then_some(h)
}

/// Height of a point on a tile above the frame's pivot, in metres; 0 on
/// a tile whose grid has not arrived.
pub(super) fn lift(g: Option<&Grid>, pivot: f32, p: [f32; 2]) -> f32 {
    g.map_or(0.0, |g| g.at(p) - pivot)
}

/// Where the camera turns: the elevation around the map center (tile
/// units), averaged over about a tile so that a pan does not bob the
/// view over every bump. `grid` hands out the grid of a tile, if in.
/// `None` until a grid near the center is in.
pub(super) fn pivot(
    center: (f64, f64),
    mut grid: impl FnMut(i32, i32) -> Option<Arc<Grid>>,
) -> Option<f32> {
    const SAMPLES: i32 = 4;
    const REACH: f64 = 0.75;
    const SIGMA: f64 = 0.4;
    let (mut sum, mut weight) = (0.0, 0.0);
    let mut grids: HashMap<(i32, i32), Option<Arc<Grid>>> = HashMap::new();
    for j in -SAMPLES..=SAMPLES {
        for i in -SAMPLES..=SAMPLES {
            let dx = REACH * f64::from(i) / f64::from(SAMPLES);
            let dy = REACH * f64::from(j) / f64::from(SAMPLES);
            let (x, y) = (center.0 + dx, center.1 + dy);
            let (tx, ty) = (x.floor() as i32, y.floor() as i32);
            let g = grids.entry((tx, ty)).or_insert_with(|| grid(tx, ty));
            let Some(g) = g else { continue };
            let w = (-(dx * dx + dy * dy) / (2.0 * SIGMA * SIGMA)).exp();
            let p = [(x - f64::from(tx)) as f32, (y - f64::from(ty)) as f32];
            sum += f64::from(g.at(p)) * w;
            weight += w;
        }
    }
    (weight > 0.0).then(|| (sum / weight) as f32)
}

/// Land cover cell: none, park, wood, or water (far ground only).
pub(super) const PARK: u8 = 1;
pub(super) const WOOD: u8 = 2;
pub(super) const WATER: u8 = 3;
/// What a far tile without its water mask yet lies on.
pub(super) const UNKNOWN: u8 = u8::MAX;

/// Which land cover lies under each of COVER² cells of a tile.
pub(super) struct Cover(Vec<u8>);

impl Cover {
    /// Parks and woods of a near tile.
    pub(super) fn new(scene: &Scene) -> Self {
        let mut cells = vec![0u8; COVER * COVER];
        for g in &scene.ground {
            let class = match g.what {
                Ground::Green => PARK,
                Ground::Wood => WOOD,
                Ground::Water => continue,
            };
            fill(&mut cells, &g.rings, class);
        }
        Cover(cells)
    }

    /// The sea and lakes of a low-zoom tile, for the far ground.
    pub(super) fn water(tile: &DecodedTile, renderer: &Renderer) -> Self {
        let mut cells = vec![0u8; COVER * COVER];
        if let Some(layer) = tile.layers.get("water")
            && !renderer.is_layer_hidden("water")
        {
            let scale = 1.0 / layer.extent as f32;
            for f in layer.tree.iter() {
                if !matches!(
                    f.properties.get("$type"),
                    Some(PropertyValue::String(t)) if &**t == "Polygon"
                ) {
                    continue;
                }
                let rings: Vec<Vec<[f32; 2]>> = f
                    .points
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|p| [p.x as f32 * scale, p.y as f32 * scale])
                            .collect()
                    })
                    .collect();
                fill(&mut cells, &rings, WATER);
            }
        }
        Cover(cells)
    }

    pub(super) fn at(&self, [u, v]: [f32; 2]) -> u8 {
        let c = ((u * COVER as f32).max(0.0) as usize).min(COVER - 1);
        let r = ((v * COVER as f32).max(0.0) as usize).min(COVER - 1);
        self.0[r * COVER + c]
    }
}

/// Set the cells inside `rings` (tile units, even-odd) to `class`.
fn fill(cells: &mut [u8], rings: &[Vec<[f32; 2]>], class: u8) {
    let mut xs = Vec::new();
    for row in 0..COVER {
        let y = (row as f32 + 0.5) / COVER as f32;
        xs.clear();
        for ring in rings {
            let Some(&last) = ring.last() else { continue };
            let mut prev = last;
            for &p in ring {
                let q = std::mem::replace(&mut prev, p);
                if (q[1] <= y) != (p[1] <= y) {
                    xs.push(q[0] + (y - q[1]) / (p[1] - q[1]) * (p[0] - q[0]));
                }
            }
        }
        xs.sort_unstable_by(f32::total_cmp);
        for &[a, b] in xs.as_chunks::<2>().0 {
            let c0 = (a * COVER as f32 - 0.5).ceil().max(0.0) as usize;
            let c1 = ((b * COVER as f32 - 0.5).ceil().max(0.0) as usize).min(COVER);
            for c in c0..c1 {
                cells[row * COVER + c] = class;
            }
        }
    }
}

/// A tile's share of a cover read from a coarser (or the same) tile:
/// tile units `p` read the cover at `off + p * scale`.
#[derive(Clone, Copy)]
pub(super) struct Patch<'a> {
    pub(super) cover: &'a Cover,
    pub(super) off: [f32; 2],
    pub(super) scale: f32,
}

impl<'a> Patch<'a> {
    pub(super) fn whole(cover: &'a Cover) -> Self {
        Patch {
            cover,
            off: [0.0, 0.0],
            scale: 1.0,
        }
    }

    /// Where `key` lies on the coarser tile `on`.
    pub(super) fn of(cover: &'a Cover, key: &TileKey, on: &TileKey) -> Self {
        let s = 1u32 << key.z.saturating_sub(on.z);
        let scale = 1.0 / s as f32;
        Patch {
            cover,
            off: [
                (key.x - on.x * s as i32) as f32 * scale,
                (key.y - on.y * s as i32) as f32 * scale,
            ],
            scale,
        }
    }

    pub(super) fn at(&self, [u, v]: [f32; 2]) -> u8 {
        self.cover
            .at([self.off[0] + u * self.scale, self.off[1] + v * self.scale])
    }
}

/// The vector tile a far terrain tile reads its water from:
/// `FAR_COVER_UP` zooms coarser, so one serves several far tiles.
pub(super) fn cover_key(key: &TileKey) -> TileKey {
    let z = key.z.saturating_sub(FAR_COVER_UP);
    let s = 1 << (key.z - z);
    TileKey::new(z, key.x.div_euclid(s), key.y.div_euclid(s))
}

/// The terrain's colors: one per `RAMP_STEP` metres from the sea up, and
/// the ridge outline.
pub(super) struct Colors {
    ramp: Vec<u8>,
    pub(super) ridge: u8,
}

impl Colors {
    pub(super) fn new(p: &ColorPalette) -> Self {
        let stops = [
            (0.0, p.terrain_low),
            (700.0, mix(p.terrain_low, p.terrain_mid, 0.5)),
            (1300.0, p.terrain_mid),
            (2000.0, p.terrain_high),
            (3100.0, p.terrain_rock),
            (f32::from(SNOW), p.terrain_snow),
        ];
        let ramp = (0..=SNOW / RAMP_STEP)
            .map(|i| {
                let m = f32::from(i * RAMP_STEP);
                let k = stops.iter().rposition(|s| s.0 <= m).unwrap_or(0);
                match stops.get(k + 1) {
                    Some(&(m1, c1)) => {
                        let (m0, c0) = stops[k];
                        mix(c0, c1, (m - m0) / (m1 - m0))
                    }
                    None => stops[k].1,
                }
            })
            .collect();
        Colors {
            ramp,
            ridge: p.terrain_ridge,
        }
    }

    pub(super) fn at(&self, metres: u16) -> u8 {
        self.ramp[usize::from(metres / RAMP_STEP).min(self.ramp.len() - 1)]
    }
}

/// Dither density of a dot by its lighting and elevation.
pub(super) fn dots(shade: u8, metres: u16) -> u8 {
    match DOTS.iter().find(|&&(below, _)| shade < below) {
        Some(&(_, d)) => d,
        None if metres >= SNOW => 1,
        None => 0,
    }
}

/// Which depth jumps get an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ridges {
    /// Inverse-depth jump an outline needs.
    pub(super) jump: f32,
    /// Outlines of fewer connected dots are dropped.
    pub(super) min_len: usize,
    /// So are outlines spanning less elevation, in metres.
    pub(super) relief: f32,
}

/// The ridge outline on far terrain: there at any quiet factor, since a
/// city's quiet holds only for what is close. A plain's or the sea's
/// horizon spans little elevation and gets none.
pub(super) const FAR_RIDGES: Ridges = Ridges {
    jump: 0.06,
    min_len: RIDGE_MIN_LEN,
    relief: 200.0,
};

/// The ridge outline for a quiet factor, or `None` when only a hint of
/// terrain is left.
pub(super) fn ridges(quiet: f32) -> Option<Ridges> {
    (quiet >= 0.5).then(|| Ridges {
        jump: RIDGE,
        min_len: (RIDGE_MIN_LEN as f32 / quiet).round() as usize,
        relief: 0.0,
    })
}

/// How the ground past the near tiles drops with the earth's curve:
/// nothing up to `from` metres from the camera's foot, `back` metres
/// behind the map center on the turned ground, then more and more.
#[derive(Clone, Copy)]
pub(super) struct Bend {
    pub(super) back: f32,
    pub(super) from: f32,
}

impl Bend {
    /// Metres the ground at a turned point lies below a flat earth.
    pub(super) fn drop(&self, x: f32, y: f32) -> f32 {
        let d = x.hypot(y + self.back).max(self.from);
        (d * d - self.from * self.from) / (2.0 * EARTH_R)
    }
}

/// Far terrain on screen: where it starts and the horizon, as inverse
/// depths.
#[derive(Clone, Copy)]
pub(super) struct Far {
    pub(super) seam: f32,
    pub(super) horizon: f32,
}

impl Far {
    /// Share of braille cells that keep their dots at inverse depth `g`,
    /// fading toward the horizon; `None` on near ground.
    pub(super) fn dots(&self, g: f32) -> Option<f32> {
        if g >= self.seam {
            return None;
        }
        let t =
            ((1.0 / g - 1.0 / self.seam) / (1.0 / self.horizon - 1.0 / self.seam)).clamp(0.0, 1.0);
        Some(FAR_DOTS.0 + (FAR_DOTS.1 - FAR_DOTS.0) * t)
    }

    /// Whether far terrain at inverse depth `g` may get an outline.
    pub(super) fn outlined(&self, g: f32) -> bool {
        g * FAR_OUTLINE > self.horizon
    }
}

/// How far the sea's horizon lies from an eye `height` metres above
/// it, in metres: the earth's curve, bent by refraction.
pub(super) fn horizon(height: f32) -> f32 {
    (2.0 * EARTH_R * height.max(0.0)).sqrt()
}

/// Distance fog: nothing up to `start` metres of depth, thickest at
/// `end`, the horizon. It thickens with inverse depth, as the screen
/// shows depth: fast past the start, slowly toward the horizon.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fog {
    pub(super) start: f32,
    pub(super) end: f32,
}

impl Fog {
    /// How thick the fog is at `depth` metres, 0 to 1.
    pub(super) fn at(&self, depth: f32) -> f32 {
        let end = self.end.max(self.start + 1.0);
        ((1.0 / self.start - 1.0 / depth) / (1.0 / self.start - 1.0 / end)).clamp(0.0, 1.0)
    }

    /// Share of braille cells that keep their dots under fog `t`.
    pub(super) fn keep(t: f32) -> f32 {
        FOG_DOTS.0 + (FOG_DOTS.1 - FOG_DOTS.0) * t
    }

    /// How far toward the sky's color fog `t` turns a color.
    pub(super) fn tint(t: f32) -> f32 {
        t * FOG_TINT
    }
}

/// A projected point: screen x, y and inverse depth; `None` past the near plane.
fn project(cam: &Camera, x: f32, y: f32, z: f32) -> Option<(f32, f32, f32)> {
    let d = cam.depth(y, z);
    if d < cam.dist * NEAR {
        return None;
    }
    let (sx, sy) = cam.screen(x, y, z, d);
    Some((sx, sy, 1.0 / d))
}

/// A corner of a terrain triangle: screen x, y and inverse depth, its
/// elevation in metres and where it is on its tile.
#[derive(Clone, Copy)]
pub(super) struct Corner {
    pub(super) p: (f32, f32, f32),
    pub(super) metres: f32,
    pub(super) uv: [f32; 2],
}

/// Rasterize one tile's grid into the layers' terrain buffers; a tile
/// without its grid yet lies flat at the pivot. Far terrain (`bend`)
/// drops with the earth's curve and hangs a skirt from its edges, so
/// the cracks toward coarser or finer neighbours stay shut.
#[allow(clippy::too_many_arguments)]
pub(super) fn mesh(
    cam: &Camera,
    place: Placement,
    g: Option<&Grid>,
    pivot: f32,
    cover: Option<Patch<'_>>,
    layers: &mut super::layers::Layers,
    pts: &mut Vec<Option<(f32, f32, f32)>>,
    bend: Option<Bend>,
) {
    let w = N + 1;
    pts.clear();
    for j in 0..w {
        for i in 0..w {
            let p = [i as f32 / N as f32, j as f32 / N as f32];
            let [x, y] = place.ground(cam, p);
            let z = g.map_or(0.0, |g| g.h[j * w + i] - pivot) - bend.map_or(0.0, |b| b.drop(x, y));
            pts.push(project(cam, x, y, z));
        }
    }
    let cell = place.scale / N as f32;
    let metres = |k: usize| g.map_or(pivot.max(0.0), |g| g.h[k]);
    for j in 0..N {
        for i in 0..N {
            let k = j * w + i;
            let (Some(a), Some(b), Some(c), Some(d)) =
                (pts[k], pts[k + 1], pts[k + w], pts[k + w + 1])
            else {
                continue;
            };
            let shade = match g {
                Some(g) => {
                    let h = |k: usize| g.h[k];
                    // East and south gradients over the cell; north is -y.
                    let dx = (h(k + 1) + h(k + w + 1) - h(k) - h(k + w)) / (2.0 * cell);
                    let dy = (h(k + w) + h(k + w + 1) - h(k) - h(k + 1)) / (2.0 * cell);
                    // Normal of z = f(east, north): (-dz/de, -dz/dn, 1) with dn = -dy.
                    let len = (dx * dx + dy * dy + 1.0).sqrt();
                    let l = (-dx * LIGHT[0] + dy * LIGHT[1] + LIGHT[2]) / len;
                    (l.clamp(0.0, 1.0) * 255.0) as u8
                }
                None => FLAT,
            };
            let corner = |p, k: usize, i: usize, j: usize| Corner {
                p,
                metres: metres(k),
                uv: [i as f32 / N as f32, j as f32 / N as f32],
            };
            let (ca, cb, cc, cd) = (
                corner(a, k, i, j),
                corner(b, k + 1, i + 1, j),
                corner(c, k + w, i, j + 1),
                corner(d, k + w + 1, i + 1, j + 1),
            );
            let none = if bend.is_some() { UNKNOWN } else { 0 };
            layers.tri([ca, cb, cc], shade, cover, none);
            layers.tri([cb, cd, cc], shade, cover, none);
        }
    }
    if let Some(bend) = bend {
        skirt(cam, place, g, pivot, layers, pts, bend);
    }
}

/// Walls hanging one cell deep from the edges of a far tile.
fn skirt(
    cam: &Camera,
    place: Placement,
    g: Option<&Grid>,
    pivot: f32,
    layers: &mut super::layers::Layers,
    pts: &[Option<(f32, f32, f32)>],
    bend: Bend,
) {
    let w = N + 1;
    let deep = place.scale / N as f32;
    let metres = |k: usize| g.map_or(pivot.max(0.0), |g| g.h[k]);
    let foot = |i: usize, j: usize| {
        let k = j * w + i;
        let uv = [i as f32 / N as f32, j as f32 / N as f32];
        let [x, y] = place.ground(cam, uv);
        let z = metres(k) - pivot - bend.drop(x, y) - deep;
        let p = project(cam, x, y, z)?;
        Some(Corner {
            p,
            metres: metres(k),
            uv,
        })
    };
    let top = |i: usize, j: usize| {
        let k = j * w + i;
        pts[k].map(|p| Corner {
            p,
            metres: metres(k),
            uv: [i as f32 / N as f32, j as f32 / N as f32],
        })
    };
    let edges: [&dyn Fn(usize) -> (usize, usize); 4] =
        [&|s| (s, 0), &|s| (s, N), &|s| (0, s), &|s| (N, s)];
    for at in edges {
        for s in 0..N {
            let ((i0, j0), (i1, j1)) = (at(s), at(s + 1));
            let (Some(a), Some(b), Some(c), Some(d)) =
                (top(i0, j0), top(i1, j1), foot(i0, j0), foot(i1, j1))
            else {
                continue;
            };
            layers.tri([a, b, c], FLAT, None, UNKNOWN);
            layers.tri([b, d, c], FLAT, None, UNKNOWN);
        }
    }
}

/// A 3D segment on the turned ground, clipped to the near plane and drawn
/// where the terrain does not hide it.
pub(super) fn segment(
    cam: &Camera,
    layers: &mut super::layers::Layers,
    p: [f32; 3],
    q: [f32; 3],
    far: f32,
    color: u8,
) {
    let (dp, dq) = (cam.depth(p[1], p[2]), cam.depth(q[1], q[2]));
    if dp.min(dq) > cam.dist * far {
        return;
    }
    if let Some((a, b)) = clip(cam, p, q) {
        layers.terrain_line(a, b, color);
    }
}

/// Screen x, y and inverse depth.
pub(super) type Dot = (f32, f32, f32);

/// A 3D segment on the turned ground clipped to the near plane, as its
/// ends on screen; `None` when all of it is behind.
pub(super) fn clip(cam: &Camera, p: [f32; 3], q: [f32; 3]) -> Option<(Dot, Dot)> {
    let near = cam.dist * NEAR;
    let (dp, dq) = (cam.depth(p[1], p[2]), cam.depth(q[1], q[2]));
    if dp < near && dq < near {
        return None;
    }
    let cut = |a: [f32; 3], b: [f32; 3], da: f32, db: f32| {
        if da >= near {
            return (a, da);
        }
        let t = (near - da) / (db - da);
        (
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ],
            near,
        )
    };
    let (a, da) = cut(p, q, dp, dq);
    let (b, db) = cut(q, p, dq, dp);
    let (ax, ay) = cam.screen(a[0], a[1], a[2], da);
    let (bx, by) = cam.screen(b[0], b[1], b[2], db);
    Some(((ax, ay, 1.0 / da), (bx, by, 1.0 / db)))
}

/// The part of the segment from `a` to `b` (tile units) that lies on the
/// tile, or `None`.
pub(super) fn on_tile(a: [f32; 2], b: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
    let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
    for k in 0..2 {
        let d = b[k] - a[k];
        if d == 0.0 {
            if !(0.0..=1.0).contains(&a[k]) {
                return None;
            }
            continue;
        }
        let (u, v) = (-a[k] / d, (1.0 - a[k]) / d);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
    }
    if t0 >= t1 {
        return None;
    }
    let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    Some((at(t0), at(t1)))
}

/// Pieces a ground segment from `a` to `b` (tile units) is cut into so
/// that it follows the grid.
pub(super) fn pieces(a: [f32; 2], b: [f32; 2]) -> usize {
    ((b[0] - a[0]).hypot(b[1] - a[1]) * N as f32)
        .ceil()
        .clamp(1.0, 64.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BRIGHT, DARK};

    #[test]
    fn on_tile_keeps_the_part_of_a_segment_on_the_tile() {
        assert_eq!(
            on_tile([-1.0, 0.5], [2.0, 0.5]),
            Some(([0.0, 0.5], [1.0, 0.5]))
        );
        assert_eq!(
            on_tile([0.25, 0.25], [0.75, 0.75]),
            Some(([0.25, 0.25], [0.75, 0.75]))
        );
        assert_eq!(on_tile([1.5, 0.0], [1.5, 1.0]), None);
        assert_eq!(on_tile([-1.0, 2.0], [2.0, 2.5]), None);
        // Neighbours share the cut, so the halves meet without overlap.
        let (_, end) = on_tile([0.5, 0.5], [1.5, 0.5]).unwrap();
        let (start, _) = on_tile([-0.5, 0.5], [0.5, 0.5]).unwrap();
        assert_eq!((end[0], start[0] + 1.0), (1.0, 1.0));
    }

    #[test]
    fn grid_is_bilinear_between_its_corners() {
        let g = Grid::from_fn(|[u, v]| 1000.0 * u + 10.0 * v);
        assert_eq!(g.at([0.0, 0.0]), 0.0);
        assert!((g.at([0.5, 0.25]) - 502.5).abs() < 1e-3);
        assert_eq!((g.lo, g.hi), (0.0, 1010.0));
    }

    /// A z14 tile at Ukishima, Kawasaki, and the DEM tiles under it:
    /// z11 (one pixel a cell; the tile is its pixels 0..32, 128..160) and
    /// z13 (its pixels 0..128, 0..128).
    const UKISHIMA: (u32, i32, i32) = (14, 14552, 6460);

    fn dem_tile(f: impl Fn(usize, usize) -> f32) -> Arc<DemTile> {
        let heights = (0..TILE * TILE).map(|k| f(k % TILE, k / TILE)).collect();
        Arc::new(DemTile { heights })
    }

    /// The Ukishima grid read with `fine` as the z13 tile and coarse
    /// ground at `coarse_h` m with the z11 tile's ringing there (as AWS
    /// serves it, around coarse pixel 16, 144), as a near tile or, at a
    /// coarser view, a far one.
    fn ukishima(fine: Arc<DemTile>, coarse_h: f32, near: bool) -> Grid {
        #[rustfmt::skip]
        const RINGING: [[f32; 5]; 7] = [
            [ -16.0,  60.0,   1.0,   0.0,   0.0],
            [ -36.0,  67.0, 227.0,   1.0,   0.0],
            [ -36.0,  47.0, 200.0,   2.0,   1.0],
            [  -8.0,  18.0,  66.0,  99.0,  80.0],
            [  13.0,   2.0, -35.0, -72.0,  47.0],
            [  10.0,  10.0, -27.0, -83.0,  93.0],
            [   0.0,  27.0,   8.0, -67.0, 117.0],
        ];
        let coarse = dem_tile(|x, y| {
            let (i, j) = (x.wrapping_sub(14), y.wrapping_sub(143));
            RINGING
                .get(j)
                .and_then(|r| r.get(i))
                .copied()
                .unwrap_or(coarse_h)
        });
        let (z, x, y) = UKISHIMA;
        let mut dem = |k: &TileKey, _: f64| match (k.z, k.x, k.y) {
            (11, 1819, 807) => Lookup::Ready(coarse.clone()),
            (13, 7276, 3230) => Lookup::Ready(fine.clone()),
            _ => Lookup::Missing,
        };
        let cz = if near { z } else { z + 1 };
        grid_from(&TileKey::new(z, x, y), &mut dem, (0.0, 0.0), cz).expect("all in")
    }

    /// Highest ground along a road across the tile through the ringing.
    fn road(g: &Grid) -> f32 {
        (0..=64)
            .map(|k| g.at([k as f32 / 64.0, 17.0 / 32.0]))
            .fold(f32::MIN, f32::max)
    }

    #[test]
    fn a_shores_ringing_does_not_raise_the_roads_on_it() {
        let calm = dem_tile(|_, _| 5.0);
        // Read one pixel a cell, as far tiles are, the road climbs over
        // a hundred metres.
        assert!(road(&ukishima(calm.clone(), 5.0, false)) > 100.0);
        let h = road(&ukishima(calm, 5.0, true));
        assert!((4.0..=10.0).contains(&h), "{h}");
    }

    #[test]
    fn a_cluster_of_tall_buildings_is_no_hill() {
        // Four cells of z13 pixels stood up 80 m by the buildings on them.
        let block = dem_tile(|x, y| {
            if (24..40).contains(&x) && (24..40).contains(&y) {
                85.0
            } else {
                5.0
            }
        });
        let g = ukishima(block, 5.0, true);
        let h = g.at([0.25, 0.25]);
        assert!(h < 10.0, "{h}");
    }

    #[test]
    fn real_relief_survives_both_reads() {
        // A hill 600 m high a few cells wide, the same at both zooms
        // apart from their resolution; in tile units of the z14 tile.
        let hill = |x: f32, y: f32| 600.0 * (-(x * x + y * y) / (2.0 * 0.12 * 0.12)).exp();
        let fine = dem_tile(|x, y| {
            hill(
                (x as f32 + 0.5) / 128.0 - 0.5,
                (y as f32 + 0.5) / 128.0 - 0.5,
            )
        });
        let coarse = Grid::from_fn(|[u, v]| hill(u - 0.5, v - 0.5));
        let (z, x, y) = UKISHIMA;
        let coarse_tile = dem_tile(|px, py| {
            if px < 32 && (128..160).contains(&py) {
                hill(
                    (px as f32 + 0.5) / 32.0 - 0.5,
                    (py as f32 - 128.0 + 0.5) / 32.0 - 0.5,
                )
            } else {
                0.0
            }
        });
        let mut dem = |k: &TileKey, _: f64| match (k.z, k.x, k.y) {
            (11, 1819, 807) => Lookup::Ready(coarse_tile.clone()),
            (13, 7276, 3230) => Lookup::Ready(fine.clone()),
            _ => Lookup::Missing,
        };
        let near = grid_from(&TileKey::new(z, x, y), &mut dem, (0.0, 0.0), z).expect("all in");
        assert!(near.hi > 550.0, "{}", near.hi);
        for k in 0..=32 {
            let p = [k as f32 / 32.0, 0.5];
            assert!((near.at(p) - coarse.at(p)).abs() < 30.0, "{p:?}");
        }
    }

    #[test]
    fn pivot_averages_around_the_center_and_waits_for_grids() {
        let flat = Arc::new(Grid::from_fn(|_| 500.0));
        let p = pivot((3.5, 3.5), |_, _| Some(flat.clone())).expect("pivot");
        assert!((p - 500.0).abs() < 1e-3, "{p}");
        assert_eq!(pivot((3.5, 3.5), |_, _| None), None);
        // A spike under the very center barely moves it.
        let spike = Arc::new(Grid::from_fn(|[u, v]| {
            if (u - 0.5).abs() < 0.04 && (v - 0.5).abs() < 0.04 {
                3000.0
            } else {
                500.0
            }
        }));
        let p = pivot((3.5, 3.5), |_, _| Some(spike.clone())).expect("pivot");
        assert!(p < 800.0, "{p}");
    }

    #[test]
    fn pivot_moves_smoothly_across_a_slope() {
        let slope = |x: i32| Arc::new(Grid::from_fn(move |[u, _]| 1000.0 * (x as f32 + u)));
        let at = |cx: f64| pivot((cx, 0.5), |x, _| Some(slope(x))).expect("pivot");
        let (a, b) = (at(2.50), at(2.55));
        assert!((b - a - 50.0).abs() < 5.0, "{a} {b}");
    }

    #[test]
    fn quiet_keeps_mountains_and_hushes_flat_or_close_views() {
        // Measured (relief, camera distance, ways per tile).
        // Matterhorn from Zermatt z13.5, Fuji north z13.5, Grand Canyon z12.5.
        assert!(quiet(2778.0, 6345.0, 36.0) > 0.99);
        assert!(quiet(3176.0, 7442.0, 25.0) > 0.99);
        assert!(quiet(2084.0, 14764.0, 11.0) > 0.99);
        // Kumano z12–z14 and Shingu z14 in Kii, Hakone z13–z14.
        assert!(quiet(1428.0, 21481.0, 61.0) > 0.99);
        assert!(quiet(926.0, 10740.0, 38.0) > 0.99);
        assert!(quiet(909.0, 5370.0, 14.0) > 0.99);
        assert!(quiet(672.0, 5372.0, 23.0) > 0.99);
        assert!(quiet(1376.0, 10552.0, 85.0) > 0.8);
        assert!(quiet(1100.0, 5276.0, 30.0) > 0.99);
        // SF z14, Shinjuku z14 and z15: quiet. Kobe z14: a hint; z13 as before.
        assert_eq!(quiet(271.0, 5106.0, 355.0), 0.0);
        assert_eq!(quiet(69.0, 5246.0, 364.0), 0.0);
        assert_eq!(quiet(66.0, 2623.0, 388.0), 0.0);
        let kobe = quiet(797.0, 5311.0, 130.0);
        assert!(kobe < 0.25, "{kobe}");
        assert!(quiet(897.0, 10623.0, 199.0) < 0.3);
        // Hills seen from afar, even in a city.
        assert!(quiet(700.0, 30000.0, 400.0) > 0.8);
        for ways in [0.0, 100.0, 400.0] {
            let mut last = 0.0;
            for relief in (0..3000).step_by(100) {
                let q = quiet(relief as f32, 8000.0, ways);
                assert!(q >= last, "{relief}");
                last = q;
            }
            let mut last = 0.0;
            for dist in (0..30_000).step_by(500) {
                let q = quiet(1000.0, dist as f32, ways);
                assert!(q >= last, "{dist}");
                last = q;
            }
        }
        let mut last = 1.0;
        for ways in (0..500).step_by(10) {
            let q = quiet(800.0, 5000.0, ways as f32);
            assert!(q <= last, "{ways}");
            last = q;
        }
    }

    #[test]
    fn far_ground_drops_with_the_earths_curve() {
        let b = Bend {
            back: 1000.0,
            from: 20_000.0,
        };
        assert_eq!(b.drop(0.0, 10_000.0), 0.0);
        // 100 km ahead of the foot: about 0.68 km down, less what is
        // already in from the seam.
        let d = b.drop(0.0, 99_000.0);
        let want = (100_000.0_f32.powi(2) - 20_000.0_f32.powi(2)) / (2.0 * EARTH_R);
        assert!((d - want).abs() < 1.0 && (600.0..700.0).contains(&d), "{d}");
        assert!(b.drop(30_000.0, 0.0) > 0.0);
    }

    #[test]
    fn far_dots_fade_toward_the_horizon() {
        let f = Far {
            seam: 1.0 / 10_000.0,
            horizon: 1.0 / 150_000.0,
        };
        assert_eq!(f.dots(1.0 / 5_000.0), None, "near ground keeps its own");
        let at = |m: f32| f.dots(1.0 / m).expect("far");
        assert!((at(10_001.0) - FAR_DOTS.0).abs() < 1e-3);
        assert!(at(50_000.0) > at(100_000.0));
        assert!((at(150_000.0) - FAR_DOTS.1).abs() < 1e-3);
        assert!(f.outlined(1.0 / 100_000.0));
        assert!(!f.outlined(1.0 / 140_000.0), "no outline at the cut edge");
    }

    #[test]
    fn the_horizon_lies_farther_the_higher_the_eye() {
        // About 3.57 km times the root of the height in metres, a bit
        // more with refraction.
        for (h, km) in [(2.0, 5.4), (100.0, 38.3), (600.0, 93.7), (3776.0, 235.0)] {
            let d = horizon(h) / 1000.0;
            assert!((d - km).abs() < km * 0.01, "{h} m: {d} km");
            assert!(d > 3.57 * h.sqrt() * 1.05, "{h} m: refraction");
        }
        assert_eq!(horizon(0.0), 0.0);
        assert_eq!(horizon(-50.0), 0.0, "under the sea: none");
    }

    #[test]
    fn fog_thickens_with_inverse_depth_up_to_the_horizon() {
        let f = Fog {
            start: 5_000.0,
            end: 80_000.0,
        };
        assert_eq!(f.at(1_000.0), 0.0);
        assert_eq!(f.at(5_000.0), 0.0);
        assert!((f.at(80_000.0) - 1.0).abs() < 1e-6);
        assert_eq!(f.at(200_000.0), 1.0);
        // Halfway in inverse depth, near the start in metres.
        let mid = 2.0 / (1.0 / 5_000.0 + 1.0 / 80_000.0);
        assert!((f.at(mid) - 0.5).abs() < 1e-3, "{}", f.at(mid));
        let mut last = 0.0;
        for d in (5_000..100_000).step_by(1_000) {
            let t = f.at(d as f32);
            assert!(t >= last, "{d}");
            last = t;
        }
        assert_eq!(Fog::keep(0.0), FOG_DOTS.0);
        assert_eq!(Fog::keep(1.0), FOG_DOTS.1);
        assert!(
            Fog::tint(1.0) < 1.0,
            "the far ground keeps a trace of its color"
        );
        // A horizon nearer than the start: fog all at once, no NaN.
        let f = Fog {
            start: 5_000.0,
            end: 3_000.0,
        };
        assert!(f.at(6_000.0).is_finite());
    }

    #[test]
    fn far_tiles_read_water_from_a_coarser_tile() {
        let key = TileKey::new(11, 1819, 806);
        let on = cover_key(&key);
        assert_eq!(on, TileKey::new(9, 454, 201));
        // Each far tile two zooms finer reads its own quarter.
        let mut cells = vec![0u8; COVER * COVER];
        for r in 0..COVER {
            for c in COVER / 2..COVER {
                cells[r * COVER + c] = WATER;
            }
        }
        let cover = Cover(cells);
        let p = Patch::of(&cover, &key, &on);
        assert_eq!((p.off, p.scale), ([0.75, 0.5], 0.25));
        assert_eq!(p.at([0.5, 0.5]), WATER);
        let west = Patch::of(&cover, &TileKey::new(11, 1816, 806), &on);
        assert_eq!(west.at([0.5, 0.5]), 0);
        assert_eq!(Patch::whole(&cover).at([0.9, 0.1]), WATER);
        assert_eq!(cover_key(&TileKey::new(1, 1, 0)), TileKey::new(0, 0, 0));
    }

    #[test]
    fn slopes_away_from_the_light_get_more_dots() {
        assert_eq!(dots(FLAT, 500), 0);
        assert_eq!(dots(FLAT, 3600), 1, "lit snow still shows");
        assert!(dots(40, 500) > dots(100, 500));
        assert!(dots(100, 500) > dots(150, 500));
    }

    #[test]
    fn ridges_need_a_loud_terrain_and_get_longer_as_it_quiets() {
        let full = ridges(1.0).expect("ridges");
        assert_eq!(
            (full.jump, full.min_len, full.relief),
            (RIDGE, RIDGE_MIN_LEN, 0.0)
        );
        assert_eq!(ridges(0.3), None);
        assert!(ridges(0.6).expect("ridges").min_len > RIDGE_MIN_LEN);
    }

    #[test]
    fn ramp_climbs_from_low_to_snow_in_both_styles() {
        for p in [DARK, BRIGHT] {
            let c = Colors::new(&p);
            assert_eq!(c.at(0), p.terrain_low);
            assert_eq!(c.at(1300), p.terrain_mid);
            assert_eq!(c.at(2000), p.terrain_high);
            assert_eq!(c.at(3100), p.terrain_rock);
            assert_eq!(c.at(3500), p.terrain_snow);
            assert_eq!(c.at(8000), p.terrain_snow);
            assert_eq!(c.ridge, p.terrain_ridge);
        }
    }

    #[test]
    fn the_users_colors_paint_the_terrain() {
        let p = ColorPalette {
            terrain_snow: 9,
            terrain_ridge: 10,
            ..DARK
        };
        let c = Colors::new(&p);
        assert_eq!((c.at(4000), c.ridge), (9, 10));
    }
}
