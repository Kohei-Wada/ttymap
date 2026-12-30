//! What a 3D frame was drawn on besides its view, as the frame carries it
//! to the parent: the grids and buildings, each sent once and kept.

use std::num::NonZeroUsize;
use std::sync::Arc;

use lru::LruCache;
use serde::{Deserialize, Serialize};

use super::blocks::{self, Blocks, FRAME_POINTS, KeptBlocks, SentBlocks};
use super::camera::Anchor;
use super::stands::Stands;
use super::terrain::TileGround;
use crate::geo;
use crate::map::Held;
use crate::map::terrain::grid::{Grid, N};
use crate::map::tile::TileKey;

/// Grids of each kind an engine remembers having sent: a few times those
/// of one frame.
const SENT: usize = 256;

/// What a 3D frame was drawn on besides its view: its size in dots,
/// where its near ground ends, and the terrain under plugin marks.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relief {
    pub(super) width: usize,
    pub(super) height: usize,
    /// How many times taller than wide a dot was.
    #[serde(default = "square")]
    pub(super) aspect: f64,
    /// Where the near ground ends, in camera distances.
    pub(super) near_end: f32,
    /// Elevation the camera turns around.
    pub(super) pivot: f32,
    /// Metres the camera climbed over the ground around it.
    pub(super) lift: f32,
    /// Metres the point the camera circled, or the eye, stood over the
    /// ground at the center.
    pub(super) rise: f64,
    /// Grids of the near tiles at the frame's tile zoom, by wrapped
    /// `(x, y)`, sorted; empty on flat ground.
    pub(super) grids: Vec<((i32, i32), NearGrid)>,
    /// Grids of the far terrain drawn past them, coarser with distance,
    /// by `(z, wrapped x, y)`, sorted, each with the cells across and
    /// down it was meshed with.
    #[serde(default)]
    pub(super) far_grids: Vec<((u32, i32, i32), FarGrid)>,
    /// The buildings of the near tiles with a scene, by wrapped `(x, y)`,
    /// sorted.
    #[serde(default)]
    pub(super) blocks: Vec<((i32, i32), blocks::Shared)>,
    /// The trees of the near tiles on terrain about the eye, by wrapped
    /// `(x, y)`, sorted.
    #[serde(default)]
    pub(super) trees: Vec<((i32, i32), NearStands)>,
    /// The height the camera was held at through a pan, if it was.
    #[serde(default)]
    pub(super) held: Option<Held>,
}

fn square() -> f64 {
    1.0
}

type NearGrid = Shared<Arc<Grid>>;
type NearStands = Shared<Arc<Stands>>;

/// A far tile's grid and the cells across and down it was meshed with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct FarGrid {
    pub(super) grid: Shared<Metres>,
    cells: [u8; 2],
}

/// A tile's grid as a frame carries it: left out when the parent has it
/// already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Shared<G> {
    id: u64,
    pub(super) grid: Option<G>,
}

impl<G> Shared<G> {
    fn new(id: u64, grid: G) -> Self {
        Shared {
            id,
            grid: Some(grid),
        }
    }
}

/// The grids an engine has sent, the near ones, and the far ones, which
/// cross in whole metres; and the trees.
pub struct SentGrids {
    near: LruCache<u64, ()>,
    far: LruCache<u64, ()>,
    trees: LruCache<u64, ()>,
}

impl Default for SentGrids {
    fn default() -> Self {
        let n = NonZeroUsize::new(SENT).expect("nonzero");
        SentGrids {
            near: LruCache::new(n),
            far: LruCache::new(n),
            trees: LruCache::new(n),
        }
    }
}

impl SentGrids {
    /// Leave `shared` out if it was sent before.
    fn strip<G>(sent: &mut LruCache<u64, ()>, shared: &mut Shared<G>) {
        if sent.get(&shared.id).is_some() {
            shared.grid = None;
        } else {
            sent.put(shared.id, ());
        }
    }
}

/// The grids and trees the parent was sent.
pub struct KeptGrids {
    near: LruCache<u64, Arc<Grid>>,
    far: LruCache<u64, Metres>,
    trees: LruCache<u64, Arc<Stands>>,
}

impl Default for KeptGrids {
    fn default() -> Self {
        let n = NonZeroUsize::new(2 * SENT).expect("nonzero");
        KeptGrids {
            near: LruCache::new(n),
            far: LruCache::new(n),
            trees: LruCache::new(n),
        }
    }
}

impl KeptGrids {
    /// Keep what `shared` brings, or fill it in from what was kept.
    fn fill<G: Clone>(kept: &mut LruCache<u64, G>, shared: &mut Shared<G>) {
        match &shared.grid {
            Some(g) => {
                kept.put(shared.id, g.clone());
            }
            None => shared.grid = kept.get(&shared.id).cloned(),
        }
    }
}

/// A far tile's grid, sent in whole metres, two bytes each: half the
/// size of the heights it is drawn with.
#[derive(Clone, Debug)]
pub(super) struct Metres(pub(super) Arc<Grid>);

impl Serialize for Metres {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = self
            .0
            .h
            .iter()
            .flat_map(|&h| (h.round().clamp(0.0, f32::from(u16::MAX)) as u16).to_le_bytes())
            .collect();
        s.serialize_bytes(&bytes)
    }
}

impl<'de> Deserialize<'de> for Metres {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Bytes;
        impl serde::de::Visitor<'_> for Bytes {
            type Value = Metres;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "{} bytes of far terrain", 2 * (N + 1) * (N + 1))
            }

            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Metres, E> {
                if v.len() != 2 * (N + 1) * (N + 1) {
                    return Err(E::invalid_length(v.len(), &self));
                }
                let h: Vec<f32> = v
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&b| f32::from(u16::from_le_bytes(b)))
                    .collect();
                Ok(Metres(Arc::new(Grid::new(h))))
            }
        }
        d.deserialize_bytes(Bytes)
    }
}

impl Relief {
    /// Flat ground under a frame `width` by `height` dots whose near
    /// ground ends `near_end` camera distances away.
    pub fn new(width: usize, height: usize, near_end: f32, pivot: f32) -> Self {
        Relief {
            width,
            height,
            aspect: 1.0,
            near_end,
            pivot,
            lift: 0.0,
            rise: 0.0,
            grids: Vec::new(),
            far_grids: Vec::new(),
            blocks: Vec::new(),
            trees: Vec::new(),
            held: None,
        }
    }

    pub(super) fn add_trees(&mut self, key: &TileKey, trees: &Arc<Stands>) {
        let k = (key.x, key.y);
        if let Err(i) = self.trees.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.trees
                .insert(i, (k, Shared::new(trees.id(), trees.clone())));
        }
    }

    pub(super) fn trees(&self, x: i32, y: i32) -> Option<&Stands> {
        let i = self
            .trees
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        self.trees[i].1.grid.as_deref()
    }

    pub(super) fn add_blocks(&mut self, key: &TileKey, blocks: &Arc<Blocks>) {
        let k = (key.x, key.y);
        if let Err(i) = self.blocks.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.blocks
                .insert(i, (k, blocks::Shared::new(blocks.clone())));
        }
    }

    /// Leave out the buildings, grids and trees sent before.
    pub fn strip_sent(&mut self, sent: &mut SentBlocks, grids: &mut SentGrids) {
        let mut budget = FRAME_POINTS;
        for (_, s) in &mut self.blocks {
            sent.strip(s, &mut budget);
        }
        for (_, s) in &mut self.grids {
            SentGrids::strip(&mut grids.near, s);
        }
        for (_, far) in &mut self.far_grids {
            SentGrids::strip(&mut grids.far, &mut far.grid);
        }
        for (_, s) in &mut self.trees {
            SentGrids::strip(&mut grids.trees, s);
        }
    }

    /// Fill in the buildings, grids and trees left out from those kept.
    pub fn fill_kept(&mut self, kept: &mut KeptBlocks, grids: &mut KeptGrids) {
        for (_, s) in &mut self.blocks {
            kept.fill(s);
        }
        for (_, s) in &mut self.grids {
            KeptGrids::fill(&mut grids.near, s);
        }
        for (_, far) in &mut self.far_grids {
            KeptGrids::fill(&mut grids.far, &mut far.grid);
        }
        for (_, s) in &mut self.trees {
            KeptGrids::fill(&mut grids.trees, s);
        }
    }

    pub(super) fn blocks(&self, x: i32, y: i32) -> Option<&Blocks> {
        let i = self
            .blocks
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        self.blocks[i].1.blocks.as_deref()
    }

    /// Each near tile's blocks that are in, by wrapped `(x, y)`.
    pub(super) fn all_blocks(&self) -> impl Iterator<Item = ((i32, i32), &Blocks)> {
        self.blocks
            .iter()
            .filter_map(|(k, s)| Some((*k, s.blocks.as_deref()?)))
    }

    /// What the road tunnels drawn from it are made of: each near tile's
    /// blocks and the ground they stand on, the pivot's where no grid is.
    pub(super) fn bores_key(&self) -> Vec<(i32, i32, u64, u64)> {
        self.blocks
            .iter()
            .filter(|(_, s)| s.blocks.is_some())
            .map(|&((x, y), ref s)| {
                let grid = match self.grids.binary_search_by(|(at, _)| at.cmp(&(x, y))) {
                    Ok(i) if self.grids[i].1.grid.is_some() => self.grids[i].1.id,
                    _ => u64::from(self.pivot.to_bits()) | 1 << 32,
                };
                (x, y, s.id, grid)
            })
            .collect()
    }

    /// Metres above sea of the ground the buildings of near tile `x`,
    /// `y` stand on at `p` (tile units): as drawn, the grid's, else flat
    /// at the pivot.
    pub(super) fn footing(&self, x: i32, y: i32, p: [f32; 2]) -> f32 {
        self.grid(x, y).map_or(self.pivot, |g| g.at(p))
    }

    pub(super) fn add(&mut self, key: &TileKey, grid: &Arc<Grid>) {
        let k = (key.x, key.y);
        if let Err(i) = self.grids.binary_search_by(|(at, _)| at.cmp(&k)) {
            self.grids
                .insert(i, (k, Shared::new(grid.id(), grid.clone())));
        }
    }

    pub(super) fn add_far(&mut self, key: &TileKey, grid: &Arc<Grid>, [u, v]: [usize; 2]) {
        let k = (key.z, key.x, key.y);
        if let Err(i) = self.far_grids.binary_search_by(|(at, _)| at.cmp(&k)) {
            let far = FarGrid {
                grid: Shared::new(grid.id(), Metres(grid.clone())),
                cells: [u as u8, v as u8],
            };
            self.far_grids.insert(i, (k, far));
        }
    }

    pub(super) fn grid(&self, x: i32, y: i32) -> Option<&Grid> {
        let i = self
            .grids
            .binary_search_by(|(at, _)| at.cmp(&(x, y)))
            .ok()?;
        self.grids[i].1.grid.as_deref()
    }

    /// A far tile's grid and the cells across and down it was meshed with.
    pub(super) fn far_grid(&self, z: u32, x: i32, y: i32) -> Option<(&Grid, [usize; 2])> {
        let i = self
            .far_grids
            .binary_search_by(|(at, _)| at.cmp(&(z, x, y)))
            .ok()?;
        let FarGrid { grid, cells } = &self.far_grids[i].1;
        Some((&grid.grid.as_ref()?.0, cells.map(usize::from)))
    }

    /// Metres above the ground at the map center of the ground `east`
    /// and `north` metres from it: flat where a grid is missing, like
    /// the ground drawn there. Marks stand this high plus their own
    /// altitude.
    pub(super) fn height(&self, at: &Anchor, east: f32, north: f32) -> f32 {
        self.near(at, east, north).unwrap_or(0.0)
    }

    /// As [`Relief::height`], but `None` where no grid is in.
    pub(super) fn near(&self, at: &Anchor, east: f32, north: f32) -> Option<f32> {
        if self.grids.is_empty() {
            return None;
        }
        let (x, y) = at.tile(east, north);
        let (tx, ty) = (x.floor(), y.floor());
        let size = geo::tile_grid_size(at.z);
        if !(tx.is_finite() && (0.0..f64::from(size)).contains(&ty)) {
            return None;
        }
        let ground = TileGround {
            grid: Some(self.grid((tx as i32).rem_euclid(size), ty as i32)?),
            pivot: self.pivot,
            curve: None,
            far: None,
        };
        Some(ground.lift([(x - tx) as f32, (y - ty) as f32]))
    }
}
