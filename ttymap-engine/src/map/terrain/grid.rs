//! A tile's elevation grid, read from the DEM tiles under it.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde::{Deserialize, Serialize};

use super::bare::{self, Tall};
use super::dem::{DemTile, TILE};
use super::source::{DemCache, Lookup};
use crate::map::tile::TileKey;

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
/// Light from the north-west, 45 degrees up, fixed to the world.
const LIGHT: [f32; 3] = [-0.5, 0.5, std::f32::consts::FRAC_1_SQRT_2];

/// Elevations in metres at the (N+1)² corners of an N×N grid over a tile.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Grid {
    pub(crate) h: Vec<f32>,
    pub(crate) lo: f32,
    pub(crate) hi: f32,
    /// Read without the buildings around it, which are on their way:
    /// drawn, not kept.
    #[serde(skip)]
    pub(crate) provisional: bool,
    /// The cells' lighting and the cell size it was worked out for.
    #[serde(skip)]
    lit: Mutex<Option<(f32, Arc<[u8]>)>>,
    #[serde(skip)]
    id: OnceLock<u64>,
}

impl Grid {
    pub(crate) fn new(h: Vec<f32>) -> Self {
        let lo = h.iter().copied().fold(f32::MAX, f32::min);
        let hi = h.iter().copied().fold(f32::MIN, f32::max);
        Grid {
            h,
            lo,
            hi,
            provisional: false,
            lit: Mutex::default(),
            id: OnceLock::new(),
        }
    }

    /// A hash of its heights: what tells the grids an engine has sent
    /// apart.
    pub(crate) fn id(&self) -> u64 {
        *self.id.get_or_init(|| {
            let mut hasher = DefaultHasher::new();
            for h in &self.h {
                h.to_bits().hash(&mut hasher);
            }
            hasher.finish()
        })
    }

    /// Bytes the grid holds once its lighting is worked out.
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.h.len() * std::mem::size_of::<f32>() + N * N
    }

    #[cfg(test)]
    pub(crate) fn from_fn(f: impl Fn([f32; 2]) -> f32) -> Self {
        let w = N + 1;
        Grid::new(
            (0..w * w)
                .map(|k| f([(k % w) as f32 / N as f32, (k / w) as f32 / N as f32]))
                .collect(),
        )
    }

    /// Lighting of each of the N² cells, row by row, for cells `cell`
    /// metres across; kept until asked for another size.
    pub(crate) fn lit(&self, cell: f32) -> Arc<[u8]> {
        let mut lit = self.lit.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, l)) = &*lit
            && *at == cell
        {
            return l.clone();
        }
        let w = N + 1;
        let l: Arc<[u8]> = (0..N * N)
            .map(|c| {
                let k = c / N * w + c % N;
                let h = &self.h;
                light([h[k], h[k + 1], h[k + w], h[k + w + 1]], [cell, cell])
            })
            .collect();
        *lit = Some((cell, l.clone()));
        l
    }

    /// Height at a point in tile units, on the triangles the terrain is
    /// drawn with up close.
    pub(crate) fn at(&self, p: [f32; 2]) -> f32 {
        on_mesh([N, N], p, |k, _| self.h[k])
    }

    /// Height at a point in tile units on a mesh of `cells` across and
    /// down, as [`on_mesh`] cuts it.
    pub(crate) fn on(&self, cells: [usize; 2], p: [f32; 2]) -> f32 {
        on_mesh(cells, p, |k, _| self.h[k])
    }
}

/// The value at `p` (tile units) on the triangles of a tile meshed with
/// `cells` across and down, each a power of two up to `N`, the corners
/// those of the grid: each cell split from its north-east to its
/// south-west corner, as the terrain is drawn. `corner` gives the value
/// at the grid corner `k`, which is `[i, j]` corners across and down.
#[inline]
pub(crate) fn on_mesh(
    [cu, cv]: [usize; 2],
    p: [f32; 2],
    corner: impl Fn(usize, [usize; 2]) -> f32,
) -> f32 {
    let (nu, nv) = (cu as f32, cv as f32);
    let u = (p[0] * nu).clamp(0.0, nu);
    let v = (p[1] * nv).clamp(0.0, nv);
    let i = (u as usize).min(cu - 1);
    let j = (v as usize).min(cv - 1);
    let (fu, fv) = (u - i as f32, v - j as f32);
    let (su, sv) = (N / cu, N / cv);
    let h = |i: usize, j: usize| {
        let (i, j) = (i * su, j * sv);
        corner(j * (N + 1) + i, [i, j])
    };
    let (ne, sw) = (h(i + 1, j), h(i, j + 1));
    if fu + fv <= 1.0 {
        let nw = h(i, j);
        nw + (ne - nw) * fu + (sw - nw) * fv
    } else {
        let se = h(i + 1, j + 1);
        se + (sw - se) * (1.0 - fu) + (ne - se) * (1.0 - fv)
    }
}

/// The grid for one tile, or `None` while a DEM tile it needs is on its
/// way. `center` (tile units at zoom `cz`) orders the fetches by distance,
/// so near terrain comes before the coarser far terrain. Tiles at `cz`
/// carry roads and buildings and are also read [`FINER`]. `tall`, the
/// buildings around a z14 tile, lowers its ground under them
/// ([`bare`]).
pub(crate) fn grid(
    key: &TileKey,
    dem: &mut DemCache,
    center: (f64, f64),
    cz: u32,
    tall: Option<&Tall>,
) -> Option<Grid> {
    grid_from(key, &mut |k, d| dem.lookup(k, d), center, cz, tall)
        .or_else(|| stand_in(key, &mut |k, _| dem.peek(k), center, cz))
}

/// Zooms up that a grid whose DEM tiles are on their way is read from.
const STAND_IN_DEPTH: u32 = 3;

/// Until the DEM tiles of `key` come, its grid read from the coarser
/// ones that `dem` holds, at most [`STAND_IN_DEPTH`] zooms up: drawn,
/// not kept.
fn stand_in(
    key: &TileKey,
    dem: &mut impl FnMut(&TileKey, f64) -> Lookup,
    center: (f64, f64),
    cz: u32,
) -> Option<Grid> {
    let shift = (TILE / N).trailing_zeros();
    let coarse = key.z.saturating_sub(shift).min(15);
    (0..=STAND_IN_DEPTH.min(coarse)).find_map(|up| {
        let (h, _) = corners(key, dem, center, cz, coarse - up, 0)?;
        let mut g = Grid::new(h);
        g.provisional = true;
        Some(g)
    })
}

/// [`grid`] reading DEM tiles from `dem` (a key and its squared distance
/// from the view, in tiles at its zoom, to order fetches).
fn grid_from(
    key: &TileKey,
    dem: &mut impl FnMut(&TileKey, f64) -> Lookup,
    center: (f64, f64),
    cz: u32,
    tall: Option<&Tall>,
) -> Option<Grid> {
    let shift = (TILE / N).trailing_zeros();
    let coarse = key.z.saturating_sub(shift).min(15);
    let tall = tall.filter(|t| t.any());
    let pad = if tall.is_some() { bare::PAD } else { 0 };
    let mut read = corners(key, dem, center, cz, coarse, pad);
    if key.z >= cz && coarse < 15 {
        let fine = corners(key, dem, center, cz, (coarse + FINER).min(15), pad);
        read = read.zip(fine).map(|((h, _), (fine, whole))| {
            (h.iter().zip(fine).map(|(&a, b)| a.min(b)).collect(), whole)
        });
    }
    let (h, whole) = read?;
    Some(Grid::new(match tall {
        Some(t) => bare::lower(&h, &whole, t),
        None => h,
    }))
}

/// Lighting, 0 dark to 255 lit, of a cell `[east, south]` metres long
/// whose corners stand `[nw, ne, sw, se]` metres high.
pub(crate) fn light([nw, ne, sw, se]: [f32; 4], [east, south]: [f32; 2]) -> u8 {
    // East and south gradients over the cell; north is -y.
    let dx = (ne + se - nw - sw) / (2.0 * east);
    let dy = (sw + se - nw - ne) / (2.0 * south);
    // Normal of z = f(east, north): (-dz/de, -dz/dn, 1) with dn = -dy.
    let len = (dx * dx + dy * dy + 1.0).sqrt();
    let l = (-dx * LIGHT[0] + dy * LIGHT[1] + LIGHT[2]) / len;
    (l.clamp(0.0, 1.0) * 255.0) as u8
}

/// Elevations at a tile's grid corners, and `pad` more around it, read
/// from the DEM at zoom `zd`: at one pixel a cell, between the pixels
/// around each corner; finer, the mean of the cell around it. With them
/// the share of the pixels read that are whole metres. `None` while a
/// DEM tile is on its way.
fn corners(
    key: &TileKey,
    dem: &mut impl FnMut(&TileKey, f64) -> Lookup,
    center: (f64, f64),
    cz: u32,
    zd: u32,
    pad: usize,
) -> Option<(Vec<f32>, Vec<f32>)> {
    let shift = (TILE / N).trailing_zeros();
    let sub = 1i64 << (zd + shift - key.z.min(zd + shift));
    // A DEM tile across, in tiles at `cz`.
    let unit = (f64::from(cz) - f64::from(zd)).exp2();
    let center = (center.0 / unit, center.1 / unit);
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
    let whole = |h: f32| if h.fract() == 0.0 { 1.0 } else { 0.0 };
    let w = N + 1 + 2 * pad;
    let pad = pad as i64;
    let mut h = Vec::with_capacity(w * w);
    let mut wholes = Vec::with_capacity(w * w);
    for j in -pad..w as i64 - pad {
        for i in -pad..w as i64 - pad {
            let (height, share) = if sub == 1 {
                let px = TILE as f64 / f64::from(1u32 << (key.z - zd));
                let gx = (f64::from(key.x) + i as f64 / N as f64) * px - 0.5;
                let gy = (f64::from(key.y) + j as f64 / N as f64) * px - 0.5;
                let (x0, y0) = (gx.floor(), gy.floor());
                let (fx, fy) = ((gx - x0) as f32, (gy - y0) as f32);
                let (x0, y0) = (x0 as i64, y0 as i64);
                let p = [
                    pixel(x0, y0),
                    pixel(x0 + 1, y0),
                    pixel(x0, y0 + 1),
                    pixel(x0 + 1, y0 + 1),
                ];
                // The sea floor is drawn as the sea.
                let [a00, a10, a01, a11] = p.map(|v| v.max(0.0));
                let a = a00 + (a10 - a00) * fx;
                let b = a01 + (a11 - a01) * fx;
                (a + (b - a) * fy, p.map(whole).iter().sum::<f32>() / 4.0)
            } else {
                // The corner lies between pixels: the cell around it is
                // `sub` whole pixels across.
                let x0 = (i64::from(key.x) * N as i64 + i) * sub - sub / 2;
                let y0 = (i64::from(key.y) * N as i64 + j) * sub - sub / 2;
                let (mut sum, mut wholes) = (0.0, 0.0);
                for y in y0..y0 + sub {
                    for x in x0..x0 + sub {
                        let v = pixel(x, y);
                        sum += v;
                        wholes += whole(v);
                    }
                }
                let n = (sub * sub) as f32;
                // Averaged before the sea floor is cut away, so a shore's
                // ringing cancels.
                ((sum / n).max(0.0), wholes / n)
            };
            h.push(height);
            wholes.push(share);
        }
    }
    (!pending).then_some((h, wholes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_is_the_drawn_triangles_between_its_corners() {
        let g = Grid::from_fn(|[u, v]| 1000.0 * u + 10.0 * v);
        assert_eq!(g.at([0.0, 0.0]), 0.0);
        assert!((g.at([0.5, 0.25]) - 502.5).abs() < 1e-3);
        assert_eq!((g.lo, g.hi), (0.0, 1010.0));
        // Only the first cell's south-east corner up: its middle lies on
        // the diagonal between two corners at 0.
        let n = N as f32;
        let g = Grid::from_fn(|[u, v]| {
            if u * n == 1.0 && v * n == 1.0 {
                100.0
            } else {
                0.0
            }
        });
        assert_eq!(g.at([0.5 / n, 0.5 / n]), 0.0);
        assert!((g.at([0.75 / n, 0.75 / n]) - 50.0).abs() < 1e-3);
        // No step across the diagonal.
        for t in [0.1, 0.5, 0.9] {
            let e = 1e-4;
            let (a, b) = (
                g.at([(t - e) / n, (1.0 - t - e) / n]),
                g.at([(t + e) / n, (1.0 - t + e) / n]),
            );
            assert!((a - b).abs() < 0.1, "{t}: {a} {b}");
        }
    }

    #[test]
    fn a_grid_whose_dem_is_on_its_way_is_read_from_a_coarser_one() {
        let key = TileKey::new(14, 14552, 6460);
        let mut dem = |k: &TileKey, _: f64| match k.z {
            10 => Lookup::Ready(dem_tile(|_, _| 40.0)),
            _ => Lookup::Pending,
        };
        assert!(grid_from(&key, &mut dem, (0.0, 0.0), 14, None).is_none());
        let g = stand_in(&key, &mut dem, (0.0, 0.0), 14).expect("from z10");
        assert!(g.provisional);
        assert_eq!((g.lo, g.hi), (40.0, 40.0));
        let mut none = |_: &TileKey, _: f64| Lookup::Pending;
        assert!(stand_in(&key, &mut none, (0.0, 0.0), 14).is_none());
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
        grid_from(&TileKey::new(z, x, y), &mut dem, (0.0, 0.0), cz, None).expect("all in")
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
        let near =
            grid_from(&TileKey::new(z, x, y), &mut dem, (0.0, 0.0), z, None).expect("all in");
        assert!(near.hi > 550.0, "{}", near.hi);
        for k in 0..=32 {
            let p = [k as f32 / 32.0, 0.5];
            assert!((near.at(p) - coarse.at(p)).abs() < 30.0, "{p:?}");
        }
    }

    #[test]
    fn the_world_tiles_are_read_as_near_tiles() {
        let land = dem_tile(|_, _| 100.0);
        for z in 0..=2 {
            let mut dem = |_: &TileKey, _: f64| Lookup::Ready(land.clone());
            let g =
                grid_from(&TileKey::new(z, 0, 0), &mut dem, (0.0, 0.0), z, None).expect("all in");
            assert_eq!((g.lo, g.hi), (100.0, 100.0), "z{z}");
        }
    }

    /// The world `f` gives heights for, at each DEM pixel's centre in
    /// z14 tile units, read through any DEM tile.
    fn world(f: impl Fn(f64, f64) -> f32 + Copy) -> impl FnMut(&TileKey, f64) -> Lookup {
        move |k: &TileKey, _| {
            let unit = TILE as f64 * (f64::from(k.z) - 14.0).exp2();
            Lookup::Ready(dem_tile(|x, y| {
                f(
                    (f64::from(k.x) * TILE as f64 + x as f64 + 0.5) / unit,
                    (f64::from(k.y) * TILE as f64 + y as f64 + 0.5) / unit,
                )
            }))
        }
    }

    /// Buildings `top(x, y)` metres tall over the cells of the tiles
    /// around `key`, in z14 tile units.
    fn tall(key: &TileKey, top: impl Fn(f64, f64) -> f32) -> Tall {
        Tall::new(key, |k| {
            Some(
                (0..N * N)
                    .map(|c| {
                        let x = f64::from(k.x) + ((c % N) as f64 + 0.5) / N as f64;
                        let y = f64::from(k.y) + ((c / N) as f64 + 0.5) / N as f64;
                        top(x, y)
                    })
                    .collect(),
            )
        })
        .expect("all in")
    }

    const SHINJUKU: (i32, i32) = (14549, 6451);

    /// Within `r` tiles of the tile's middle.
    fn within(x: f64, y: f64, r: f64) -> bool {
        let (cx, cy) = (f64::from(SHINJUKU.0) + 0.5, f64::from(SHINJUKU.1) + 0.5);
        (x - cx).abs() < r && (y - cy).abs() < r
    }

    fn shinjuku(
        dem: impl Fn(f64, f64) -> f32 + Copy,
        top: impl Fn(f64, f64) -> f32,
    ) -> (Grid, Grid) {
        let key = TileKey::new(14, SHINJUKU.0, SHINJUKU.1);
        let read =
            |t: Option<&Tall>| grid_from(&key, &mut world(dem), (0.0, 0.0), 14, t).expect("all in");
        (read(None), read(Some(&tall(&key, top))))
    }

    #[test]
    fn a_cluster_of_towers_is_taken_down_to_the_ground_around_it() {
        // SRTM: whole metres, 40 m with a block of towers 300 m across
        // standing 30 m up, as in Shinjuku.
        let (raw, low) = shinjuku(
            |x, y| if within(x, y, 0.07) { 70.0 } else { 40.0 },
            |x, y| if within(x, y, 0.07) { 200.0 } else { 10.0 },
        );
        assert!(raw.at([0.5, 0.5]) > 65.0, "{}", raw.at([0.5, 0.5]));
        assert!(
            (low.at([0.5, 0.5]) - 40.0).abs() < 2.0,
            "{}",
            low.at([0.5, 0.5])
        );
        assert!(low.h.iter().all(|&h| h > 38.0), "{}", low.lo);
    }

    #[test]
    fn a_hill_with_houses_on_it_keeps_its_height() {
        // A hill 100 m high and 600 m across, houses 8 m tall all over.
        let hill = |x: f64, y: f64| {
            let (cx, cy) = (f64::from(SHINJUKU.0) + 0.5, f64::from(SHINJUKU.1) + 0.5);
            let r2 = ((x - cx).powi(2) + (y - cy).powi(2)) / 0.12f64.powi(2);
            (100.0 * (-r2).exp()).round() as f32
        };
        let (raw, low) = shinjuku(hill, |_, _| 8.0);
        let drop = raw
            .h
            .iter()
            .zip(&low.h)
            .map(|(a, b)| a - b)
            .fold(0.0, f32::max);
        assert!(raw.hi > 95.0, "{}", raw.hi);
        assert!(drop <= 4.0 + 1e-3, "{drop}");
    }

    #[test]
    fn ground_without_buildings_or_from_bare_earth_stays_as_read() {
        let towers = |x: f64, y: f64| if within(x, y, 0.07) { 70.0 } else { 40.0 };
        let (raw, low) = shinjuku(towers, |_, _| 0.0);
        assert_eq!(raw.h, low.h);
        // 3DEP and lidar give fractions of metres: a bare-earth source.
        let (raw, low) = shinjuku(|x, y| towers(x, y) + 0.25, |_, _| 200.0);
        assert_eq!(raw.h, low.h);
    }

    #[test]
    fn neighbours_agree_on_their_edge() {
        let dem = |x: f64, y: f64| {
            (40.0 + 30.0 * ((x * 17.0).sin() * (y * 11.0).cos()).max(0.0)).round() as f32
        };
        let top = |x: f64, y: f64| (60.0 * (x * 23.0).sin().abs() * (y * 29.0).cos().abs()) as f32;
        let read = |x, y| {
            let key = TileKey::new(14, x, y);
            grid_from(
                &key,
                &mut world(dem),
                (0.0, 0.0),
                14,
                Some(&tall(&key, top)),
            )
            .expect("all in")
        };
        let (x, y) = SHINJUKU;
        let (a, east, south) = (read(x, y), read(x + 1, y), read(x, y + 1));
        let w = N + 1;
        for k in 0..w {
            assert_eq!(a.h[k * w + N], east.h[k * w], "east {k}");
            assert_eq!(a.h[N * w + k], south.h[k], "south {k}");
        }
        let raw = read_raw(x, y, dem);
        assert!(raw.h.iter().zip(&a.h).any(|(r, l)| r - l > 1.0));
    }

    fn read_raw(x: i32, y: i32, dem: impl Fn(f64, f64) -> f32 + Copy) -> Grid {
        grid_from(
            &TileKey::new(14, x, y),
            &mut world(dem),
            (0.0, 0.0),
            14,
            None,
        )
        .expect("all in")
    }
}
