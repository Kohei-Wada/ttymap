//! Land cover under the 3D view's terrain: parks and woods of the near
//! tiles, and the water of the far ground.

use super::scene::{Ground, Scene};
use crate::map::render::renderer::Renderer;
use crate::map::tile::decode::DecodedTile;
use crate::map::tile::{PropertyValue, TileKey};

/// Land cover cells across a tile.
const COVER: usize = 64;
/// Finer cells across a near tile's cell that an edge of its parks or
/// woods crosses: a z14 tile's 29 m cell then comes to a metre or so.
const FINE: usize = 32;
/// Zooms between a far terrain tile and the vector tile its water
/// comes from.
const FAR_COVER_UP: u32 = 2;

/// Land cover cell: none, park, wood, or water (far ground only).
pub(super) const PARK: u8 = 1;
pub(super) const WOOD: u8 = 2;
pub(super) const WATER: u8 = 3;
/// What a far tile without its water mask yet lies on.
pub(super) const UNKNOWN: u8 = u8::MAX;
/// A cell holding `EDGE + k` reads the k-th block of finer cells.
const EDGE: u16 = 4;

/// Which land cover lies under each of COVER² cells of a tile.
pub(super) struct Cover {
    cells: Vec<u16>,
    /// FINE² classes of 2 bits for each cell an edge crosses.
    fine: Vec<u8>,
}

impl Cover {
    /// Parks and woods of a near tile.
    pub(super) fn new(scene: &Scene) -> Self {
        Self::near(scene.ground.iter().filter_map(|g| match g.what {
            Ground::Green => Some((&g.rings[..], PARK)),
            Ground::Wood => Some((&g.rings[..], WOOD)),
            Ground::Water => None,
        }))
    }

    /// `shapes`' rings (tile units) with their class, later ones on top.
    fn near<'a>(shapes: impl Iterator<Item = (&'a [Vec<[f32; 2]>], u8)>) -> Self {
        let n = COVER * FINE;
        let mut dots = vec![0u8; n * n];
        for (rings, class) in shapes {
            fill(&mut dots, n, rings, class);
        }
        let mut cells = Vec::with_capacity(COVER * COVER);
        let mut fine = Vec::new();
        for r in 0..COVER {
            for c in 0..COVER {
                let row = |i: usize| &dots[(r * FINE + i) * n + c * FINE..][..FINE];
                let at = |i: usize| row(i / FINE)[i % FINE];
                let first = at(0);
                if (0..FINE).all(|i| row(i).iter().all(|&d| d == first)) {
                    cells.push(u16::from(first));
                    continue;
                }
                cells.push(EDGE + (fine.len() / (FINE * FINE / 4)) as u16);
                fine.extend(
                    (0..FINE * FINE)
                        .step_by(4)
                        .map(|i| at(i) | at(i + 1) << 2 | at(i + 2) << 4 | at(i + 3) << 6),
                );
            }
        }
        fine.shrink_to_fit();
        Cover { cells, fine }
    }

    fn coarse(cells: Vec<u8>) -> Self {
        Cover {
            cells: cells.into_iter().map(u16::from).collect(),
            fine: Vec::new(),
        }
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
                fill(&mut cells, COVER, &rings, WATER);
            }
        }
        Self::coarse(cells)
    }

    pub(super) fn bytes(&self) -> usize {
        self.cells.len() * 2 + self.fine.len()
    }

    pub(super) fn at(&self, [u, v]: [f32; 2]) -> u8 {
        let n = COVER * FINE;
        let x = ((u * n as f32).max(0.0) as usize).min(n - 1);
        let y = ((v * n as f32).max(0.0) as usize).min(n - 1);
        match self.cells[y / FINE * COVER + x / FINE] {
            k if k >= EDGE => {
                let i = usize::from(k - EDGE) * FINE * FINE + y % FINE * FINE + x % FINE;
                self.fine[i / 4] >> (i % 4 * 2) & 3
            }
            class => class as u8,
        }
    }
}

/// Set the cells inside `rings` (tile units, even-odd) of `n` by `n`
/// to `class`.
fn fill(cells: &mut [u8], n: usize, rings: &[Vec<[f32; 2]>], class: u8) {
    let mut xs = Vec::new();
    let (lo, hi) = rings
        .iter()
        .flatten()
        .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    let rows = |y: f32| ((y * n as f32).max(0.0) as usize).min(n);
    for row in rows(lo)..(rows(hi) + 1).min(n) {
        let y = (row as f32 + 0.5) / n as f32;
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
            let c0 = (a * n as f32 - 0.5).ceil().max(0.0) as usize;
            let c1 = ((b * n as f32 - 0.5).ceil().max(0.0) as usize).min(n);
            cells[row * n + c0.min(c1)..row * n + c1].fill(class);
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
    key.ancestor(FAR_COVER_UP.min(key.z))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let cover = Cover::coarse(cells);
        let p = Patch::of(&cover, &key, &on);
        assert_eq!((p.off, p.scale), ([0.75, 0.5], 0.25));
        assert_eq!(p.at([0.5, 0.5]), WATER);
        let west = Patch::of(&cover, &TileKey::new(11, 1816, 806), &on);
        assert_eq!(west.at([0.5, 0.5]), 0);
        assert_eq!(Patch::whole(&cover).at([0.9, 0.1]), WATER);
        assert_eq!(cover_key(&TileKey::new(1, 1, 0)), TileKey::new(0, 0, 0));
    }

    #[test]
    fn the_last_row_a_shape_reaches_past_its_middle_is_filled() {
        let mut cells = vec![0u8; COVER * COVER];
        let lake = [vec![[0.0, 0.0], [1.0, 0.0], [1.0, 0.605], [0.0, 0.605]]];
        fill(&mut cells, COVER, &lake, WATER);
        // Row 38's middle lies at 0.6016, inside.
        assert_eq!(cells[38 * COVER], WATER);
        assert_eq!(cells[39 * COVER], 0);
    }

    #[test]
    fn a_park_keeps_its_edge_to_a_metre() {
        // Frederick Douglass Circle: a round park 60 m across in a z14
        // tile 1,850 m wide.
        let metre = 1.0 / 1850.0;
        let (mid, r) = ([0.4013f32, 0.5987f32], 30.0 * metre);
        let ring: Vec<[f32; 2]> = (0..256)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 256.0;
                [mid[0] + r * a.cos(), mid[1] + r * a.sin()]
            })
            .collect();
        let cover = Cover::near([(&[ring][..], PARK)].into_iter());
        for i in -160..=160 {
            for j in -160..=160 {
                let (dx, dy) = (i as f32 * 0.25 * metre, j as f32 * 0.25 * metre);
                let off = (dx * dx + dy * dy).sqrt() - r;
                let got = cover.at([mid[0] + dx, mid[1] + dy]);
                if off < -metre {
                    assert_eq!(got, PARK, "{i}, {j}: {off} in");
                } else if off > metre {
                    assert_eq!(got, 0, "{i}, {j}: {off} out");
                }
            }
        }
    }
}
