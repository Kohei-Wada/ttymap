//! Bare ground under cities. Where the DEM is SRTM, a surface model,
//! clusters of buildings stand up as hills; on z14 tiles, the only ones
//! with building heights, those hills are taken down to the ground
//! around them. See docs/3d-renderer.md (Terrain, "Bare ground").

use super::grid::N;
use crate::map::tile::TileKey;
use crate::map::tile::decode::DecodedTile;
use crate::map::tile::property::PropertyValue;

/// The zoom whose tiles carry building heights.
pub(crate) const ZOOM: u32 = 14;
/// Half the width, in cells, of the square the ground is the highest
/// low point of (a morphological opening): about 370 m at 35°.
const OPEN: usize = 6;
/// The lowering is smoothed over this many cells around each corner.
const SMOOTH: usize = 1;
/// A corner is lowered at most `SHARE` of the tallest building within
/// `REACH` cells, so a hill with houses on it keeps its height.
const REACH: usize = 3;
const SHARE: f32 = 0.5;
/// Half the width, in cells, over which the DEM is judged to be SRTM:
/// its heights are whole metres, those of the bare-earth sources
/// (3DEP, lidar) are not. Lowered fully from `SRTM.1` of the pixels
/// whole, not at all under `SRTM.0`.
const WINDOW: usize = 8;
const SRTM: (f32, f32) = (0.3, 0.6);
/// Corners read around the tile for the opening.
pub(crate) const PAD: usize = 2 * OPEN + SMOOTH;

/// The tallest building over each cell of the 3×3 tiles around a z14
/// tile, row by row, `3N` cells across.
pub(crate) struct Tall(Vec<f32>);

impl Tall {
    /// From the tiles around `key` ([`around`]), each the tallest
    /// building over its cells ([`tallest`]); `None` while one is not in.
    pub(crate) fn new(
        key: &TileKey,
        mut tile: impl FnMut(&TileKey) -> Option<std::sync::Arc<[f32]>>,
    ) -> Option<Tall> {
        let w = 3 * N;
        let mut cells = vec![0.0; w * w];
        let mut all = true;
        for k in around(key) {
            // Each asked for, so the missing ones come together.
            let Some(t) = tile(&k) else {
                all = false;
                continue;
            };
            let dx = (k.x - key.x + 1).rem_euclid(1 << key.z) as usize;
            let (ox, oy) = (dx * N, (k.y - key.y + 1) as usize * N);
            for j in 0..N {
                cells[(oy + j) * w + ox..][..N].copy_from_slice(&t[j * N..][..N]);
            }
        }
        all.then_some(Tall(cells))
    }

    /// The tallest building within `REACH` cells of corner `(i, j)` of
    /// the middle tile.
    fn near(&self, i: i64, j: i64) -> f32 {
        let w = 3 * N as i64;
        let r = REACH as i64;
        let mut top = 0.0f32;
        for y in (N as i64 + j - r).max(0)..(N as i64 + j + r).min(w) {
            for x in (N as i64 + i - r).max(0)..(N as i64 + i + r).min(w) {
                top = top.max(self.0[(y * w + x) as usize]);
            }
        }
        top
    }

    /// Whether any building stands near enough to lower the tile.
    pub(crate) fn any(&self) -> bool {
        let r = (REACH + SMOOTH) as i64;
        (-r..=N as i64 + r).any(|j| (-r..=N as i64 + r).any(|i| self.near(i, j) > 0.0))
    }
}

/// A tile and the tiles around it.
pub(crate) fn around(key: &TileKey) -> Vec<TileKey> {
    let rows = 1i32 << key.z;
    let mut keys = Vec::with_capacity(9);
    for y in key.y - 1..=key.y + 1 {
        if (0..rows).contains(&y) {
            for x in key.x - 1..=key.x + 1 {
                keys.push(TileKey::new(key.z, x.rem_euclid(rows), y));
            }
        }
    }
    keys
}

/// The tallest building over each of a tile's N² cells, row by row.
pub(crate) fn tallest(tile: &DecodedTile) -> Vec<f32> {
    let mut cells = vec![0.0f32; N * N];
    let Some(layer) = tile.layers.get("building") else {
        return cells;
    };
    let scale = N as f64 / f64::from(layer.extent);
    let cell = |v: i32| ((f64::from(v) * scale).floor() as i64).clamp(0, N as i64 - 1) as usize;
    for f in layer.tree.iter() {
        if matches!(f.properties.get("hide_3d"), Some(PropertyValue::Bool(true))) {
            continue;
        }
        let top = f
            .properties
            .get("render_height")
            .and_then(PropertyValue::as_f64)
            .unwrap_or(5.0) as f32;
        if top <= 0.0 {
            continue;
        }
        for ring in f.points.iter() {
            let Some(first) = ring.first() else { continue };
            let (mut lo, mut hi) = ((first.x, first.y), (first.x, first.y));
            for p in ring {
                lo = (lo.0.min(p.x), lo.1.min(p.y));
                hi = (hi.0.max(p.x), hi.1.max(p.y));
            }
            let (lo, hi) = (
                (i32::from(lo.0), i32::from(lo.1)),
                (i32::from(hi.0), i32::from(hi.1)),
            );
            let extent = layer.extent as i32;
            if hi.0 < 0 || hi.1 < 0 || lo.0 >= extent || lo.1 >= extent {
                continue;
            }
            for y in cell(lo.1)..=cell(hi.1) {
                for x in cell(lo.0)..=cell(hi.0) {
                    let c = &mut cells[y * N + x];
                    *c = c.max(top);
                }
            }
        }
    }
    cells
}

/// The tile's (N+1)² corners lowered to the ground under its buildings,
/// from `h`, its corners with `PAD` more on each side, and `whole`, the
/// share of whole-metre DEM pixels read for each of them.
pub(crate) fn lower(h: &[f32], whole: &[f32], tall: &Tall) -> Vec<f32> {
    let p = N + 1 + 2 * PAD;
    debug_assert_eq!(h.len(), p * p);
    let ground = filter(&filter(h, p, OPEN, f32::min), p, OPEN, f32::max);
    let srtm = mean(whole, p, WINDOW);
    let q = N + 1 + 2 * SMOOTH;
    let mut off = vec![0.0f32; q * q];
    for j in 0..q {
        for i in 0..q {
            let k = (j + PAD - SMOOTH) * p + i + PAD - SMOOTH;
            let share = ((srtm[k] - SRTM.0) / (SRTM.1 - SRTM.0)).clamp(0.0, 1.0);
            if share == 0.0 {
                continue;
            }
            let cap = SHARE * tall.near(i as i64 - SMOOTH as i64, j as i64 - SMOOTH as i64);
            off[j * q + i] = (h[k] - ground[k]).clamp(0.0, cap) * share;
        }
    }
    let off = mean(&off, q, SMOOTH);
    let w = N + 1;
    let mut out = Vec::with_capacity(w * w);
    for j in 0..w {
        for i in 0..w {
            let k = (j + PAD) * p + i + PAD;
            // Never below the ground the opening found.
            let off = off[(j + SMOOTH) * q + i + SMOOTH].min((h[k] - ground[k]).max(0.0));
            out.push(h[k] - off);
        }
    }
    out
}

/// `f` folded over the square of half-width `r` around each point of a
/// `w`-wide square grid, cut at its edges.
fn filter(a: &[f32], w: usize, r: usize, f: fn(f32, f32) -> f32) -> Vec<f32> {
    let pass = |a: &[f32], step: usize| {
        let mut out = vec![0.0; a.len()];
        for (k, o) in out.iter_mut().enumerate() {
            let (line, at) = if step == 1 {
                (k / w * w, k % w)
            } else {
                (k % w, k / w)
            };
            let (lo, hi) = (at.saturating_sub(r), (at + r).min(w - 1));
            *o = (lo..=hi).map(|t| a[line + t * step]).fold(a[k], f);
        }
        out
    };
    pass(&pass(a, 1), w)
}

/// The mean over the square of half-width `r` around each point, cut at
/// the edges.
fn mean(a: &[f32], w: usize, r: usize) -> Vec<f32> {
    let pass = |a: &[f32], step: usize| {
        let mut out = vec![0.0; a.len()];
        for (k, o) in out.iter_mut().enumerate() {
            let (line, at) = if step == 1 {
                (k / w * w, k % w)
            } else {
                (k % w, k / w)
            };
            let (lo, hi) = (at.saturating_sub(r), (at + r).min(w - 1));
            *o = (lo..=hi).map(|t| a[line + t * step]).sum::<f32>() / (hi - lo + 1) as f32;
        }
        out
    };
    pass(&pass(a, 1), w)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::*;
    use crate::map::tile::decode::{Feature, TileLayer, TilePoint};

    fn building(ring: &[(i16, i16)], props: &[(&str, PropertyValue)]) -> Feature {
        let props: HashMap<Arc<str>, PropertyValue> = props
            .iter()
            .map(|(k, v)| (Arc::from(*k), v.clone()))
            .collect();
        Feature {
            layer_name: Arc::from("building"),
            properties: Arc::new(props),
            points: Arc::new(vec![
                ring.iter().map(|&(x, y)| TilePoint { x, y }).collect(),
            ]),
            min_x: 0.0,
            max_x: 0.0,
            min_y: 0.0,
            max_y: 0.0,
        }
    }

    #[test]
    fn the_tallest_building_over_each_cell() {
        // Cells are 128 units of a 4096 extent across.
        let tower = [(130, 130), (250, 130), (250, 250), (130, 250)];
        let low = [(140, 140), (160, 140), (160, 160)];
        let hidden = [(3000, 3000), (3100, 3000), (3100, 3100)];
        let spill = [(-200, 4000), (100, 4000), (100, 4200)];
        let n = PropertyValue::Number;
        let mut tile = DecodedTile::empty();
        tile.layers.insert(
            "building".to_string(),
            TileLayer {
                extent: 4096,
                tree: rstar::RTree::bulk_load(vec![
                    building(&tower, &[("render_height", n(120.0))]),
                    building(&low, &[("render_height", n(10.0))]),
                    building(
                        &hidden,
                        &[
                            ("render_height", n(50.0)),
                            ("hide_3d", PropertyValue::Bool(true)),
                        ],
                    ),
                    building(&spill, &[]),
                ]),
            },
        );
        let cells = tallest(&tile);
        assert_eq!((cells[N + 1], cells[2 * N + 1]), (120.0, 0.0));
        assert_eq!(cells[23 * N + 23], 0.0);
        // A building cut by the tile's edge counts on its side, 5 m
        // without a height.
        assert_eq!((cells[31 * N], cells[31 * N + 1]), (5.0, 0.0));
        assert!(tallest(&DecodedTile::empty()).iter().all(|&c| c == 0.0));
    }
}
