//! Land cover under the 3D view's terrain: parks and woods of the near
//! tiles, and the water of the far ground.

use std::sync::Arc;

use super::scene::{Ground, Scene};
use super::stands::Stands;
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

/// Land cover cell: none, park, wood, wet (near ground only), or water
/// (far ground only).
pub(super) const PARK: u8 = 1;
pub(super) const WOOD: u8 = 2;
pub(super) const WET: u8 = 3;
pub(super) const WATER: u8 = 4;
/// What a far tile without its water mask yet lies on.
pub(super) const UNKNOWN: u8 = u8::MAX;
/// A cell holding `EDGE + k` reads the k-th block of finer cells.
const EDGE: u16 = 5;

/// Which land cover lies under each of COVER² cells of a tile.
pub(super) struct Cover {
    cells: Vec<u16>,
    /// FINE² classes of 2 bits for each cell an edge crosses.
    fine: Vec<u8>,
    /// The trees in its woods.
    pub(super) trees: Arc<Stands>,
}

impl Cover {
    /// Parks, woods and water of the near tile `key`, and its trees.
    pub(super) fn new(key: &TileKey, scene: &Scene) -> Self {
        let shapes: Vec<_> = (scene.ground.iter())
            .map(|g| {
                let class = match g.what {
                    Ground::Green => PARK,
                    Ground::Wood => WOOD,
                    Ground::Water | Ground::River => WET,
                };
                (&g.rings[..], class)
            })
            .collect();
        let mut c = Self::near(&shapes);
        c.trees = Arc::new(Stands::new(key, scene, &c));
        c
    }

    /// `shapes`' rings (tile units) with their class, later ones on top.
    /// Only the cells an edge crosses are drawn fine.
    fn near(shapes: &[(&[Vec<[f32; 2]>], u8)]) -> Self {
        let n = COVER * FINE;
        // Each cell's class at its middle: right where no edge crosses it.
        let mut mid = vec![0u8; COVER * COVER];
        // By row, the cells an edge may cross.
        let mut crossed = [0u64; COVER];
        for &(rings, class) in shapes {
            fill(&mut mid, COVER, rings, class);
            edges(rings, |q, p| mark(&mut crossed, q, p));
        }
        let mut cells: Vec<u16> = mid.iter().map(|&c| u16::from(c)).collect();
        let mut blocks = 0;
        for (r, &row) in crossed.iter().enumerate() {
            for c in bits(row) {
                cells[r * COVER + c] = EDGE + blocks;
                blocks += 1;
            }
        }
        let mut dots = vec![0u8; usize::from(blocks) * FINE * FINE];
        // A shape's edges by the row of cells they reach.
        let mut rows: Vec<Vec<[[f32; 2]; 2]>> = vec![Vec::new(); COVER];
        let mut xs = Vec::new();
        let row_of = |y: f32| ((y * COVER as f32).max(0.0) as usize).min(COVER - 1);
        for &(rings, class) in shapes {
            rows.iter_mut().for_each(Vec::clear);
            edges(rings, |q, p| {
                for row in &mut rows[row_of(q[1].min(p[1]))..=row_of(q[1].max(p[1]))] {
                    row.push([q, p]);
                }
            });
            for r in (0..COVER).filter(|&r| crossed[r] != 0 && !rows[r].is_empty()) {
                for j in 0..FINE {
                    let y = ((r * FINE + j) as f32 + 0.5) / n as f32;
                    xs.clear();
                    for &[q, p] in &rows[r] {
                        if (q[1] <= y) != (p[1] <= y) {
                            xs.push(q[0] + (y - q[1]) / (p[1] - q[1]) * (p[0] - q[0]));
                        }
                    }
                    xs.sort_unstable_by(f32::total_cmp);
                    for &[a, b] in xs.as_chunks::<2>().0 {
                        let c0 = (a * n as f32 - 0.5).ceil().max(0.0) as usize;
                        let c1 = ((b * n as f32 - 0.5).ceil().max(0.0) as usize).min(n);
                        if c0 >= c1 {
                            continue;
                        }
                        let span = (u64::MAX >> (63 - (c1 - 1) / FINE)) & (u64::MAX << (c0 / FINE));
                        for c in bits(crossed[r] & span) {
                            let k = usize::from(cells[r * COVER + c] - EDGE);
                            let at = k * FINE * FINE + j * FINE;
                            let (lo, hi) = (
                                c0.max(c * FINE) - c * FINE,
                                c1.min(c * FINE + FINE) - c * FINE,
                            );
                            dots[at + lo..at + hi].fill(class);
                        }
                    }
                }
            }
        }
        // A block all of one class after all is that class.
        let mut fine = Vec::new();
        for cell in &mut cells {
            if *cell < EDGE {
                continue;
            }
            let block = &dots[usize::from(*cell - EDGE) * FINE * FINE..][..FINE * FINE];
            if block.iter().all(|&d| d == block[0]) {
                *cell = u16::from(block[0]);
                continue;
            }
            *cell = EDGE + (fine.len() / (FINE * FINE / 4)) as u16;
            fine.extend(
                (block.as_chunks::<4>().0)
                    .iter()
                    .map(|d| d[0] | d[1] << 2 | d[2] << 4 | d[3] << 6),
            );
        }
        fine.shrink_to_fit();
        Cover {
            cells,
            fine,
            trees: Arc::default(),
        }
    }

    fn coarse(cells: Vec<u8>) -> Self {
        Cover {
            cells: cells.into_iter().map(u16::from).collect(),
            fine: Vec::new(),
            trees: Arc::default(),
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
        self.cells.len() * 2 + self.fine.len() + self.trees.bytes()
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

/// Each edge `q` to `p` of `rings`.
fn edges(rings: &[Vec<[f32; 2]>], mut f: impl FnMut([f32; 2], [f32; 2])) {
    for ring in rings {
        let Some(&last) = ring.last() else { continue };
        let mut prev = last;
        for &p in ring {
            f(std::mem::replace(&mut prev, p), p);
        }
    }
}

/// Mark in `crossed` every cell the edge `q` to `p` reaches, in pieces
/// no longer than a cell, each marking the cells around it.
fn mark(crossed: &mut [u64; COVER], q: [f32; 2], p: [f32; 2]) {
    let k = ((p[0] - q[0]).abs().max((p[1] - q[1]).abs()) * COVER as f32)
        .ceil()
        .max(1.0) as usize;
    let at = |t: f32| [q[0] + (p[0] - q[0]) * t, q[1] + (p[1] - q[1]) * t];
    let cells = |a: f32, b: f32| {
        let (lo, hi) = (
            (a.min(b) * COVER as f32).floor(),
            (a.max(b) * COVER as f32).floor(),
        );
        (hi >= 0.0 && lo < COVER as f32)
            .then(|| (lo.max(0.0) as usize, (hi as usize).min(COVER - 1)))
    };
    for s in 0..k {
        let (a, b) = (at(s as f32 / k as f32), at((s + 1) as f32 / k as f32));
        let (Some((c0, c1)), Some((r0, r1))) = (cells(a[0], b[0]), cells(a[1], b[1])) else {
            continue;
        };
        for row in &mut crossed[r0..=r1] {
            *row |= (u64::MAX >> (63 - c1)) & (u64::MAX << c0);
        }
    }
}

/// The places of the bits set in `m`, lowest first.
fn bits(mut m: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (m != 0).then(|| {
            let c = m.trailing_zeros() as usize;
            m &= m - 1;
            c
        })
    })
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
    fn every_finer_cell_reads_as_the_whole_tile_drawn_fine() {
        let star: Vec<[f32; 2]> = (0..40)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 40.0;
                let r = if i % 2 == 0 { 0.3 } else { 0.11 };
                [0.47 + r * a.cos(), 0.52 + r * a.sin()]
            })
            .collect();
        let square =
            |x0: f32, y0: f32, x1: f32, y1: f32| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        // A wood cut by the tile's edges with a clearing, a park over it and one past the tile.
        let wood = [square(0.0, 0.0, 1.0, 0.6), square(0.2, 0.1, 0.33, 0.27)];
        let past = [square(-0.2, 0.7, 0.3, 1.3)];
        let shapes: [(&[Vec<[f32; 2]>], u8); 3] = [(&wood, WOOD), (&[star], PARK), (&past, PARK)];
        let cover = Cover::near(&shapes);
        let n = COVER * FINE;
        let mut dots = vec![0u8; n * n];
        for (rings, class) in shapes {
            fill(&mut dots, n, rings, class);
        }
        for y in 0..n {
            for x in 0..n {
                let at = [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32];
                assert_eq!(cover.at(at), dots[y * n + x], "{x}, {y}");
            }
        }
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
        let cover = Cover::near(&[(&[ring][..], PARK)]);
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
