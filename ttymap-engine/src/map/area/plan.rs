//! Which tiles make an area whole: the flat map at every zoom, and the
//! 3D view with its terrain and its horizon.

use std::collections::BTreeSet;

use crate::geo::{self, MAX_TILE_ZOOM};
use crate::map::tile::TileKey;

/// An area's edges in degrees.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bounds {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

impl Bounds {
    fn center(&self) -> (f64, f64) {
        (
            (self.west + self.east) / 2.0,
            (self.south + self.north) / 2.0,
        )
    }

    /// Grown by `m` metres on every side.
    fn grown(&self, m: f64) -> Bounds {
        let lat = self.center().1.to_radians();
        let dlat = (m / geo::EARTH_RADIUS_M).to_degrees();
        let dlon = dlat / lat.cos().max(0.01);
        Bounds {
            west: (self.west - dlon).max(-180.0),
            south: (self.south - dlat).max(-85.0),
            east: (self.east + dlon).min(180.0),
            north: (self.north + dlat).min(85.0),
        }
    }

    /// The tiles of zoom `z` it touches, as first and last x and y.
    fn range(&self, z: u32) -> Range {
        let nw = geo::ll2tile(self.west, self.north, z);
        let se = geo::ll2tile(self.east, self.south, z);
        let last = geo::tile_grid_size(z) - 1;
        let clamp = |v: f64| (v.floor() as i32).clamp(0, last);
        Range {
            z,
            x: (clamp(nw.x), clamp(se.x - 1e-9)),
            y: (clamp(nw.y), clamp(se.y - 1e-9)),
        }
    }
}

/// Tiles of one zoom, from first to last x and y.
#[derive(Debug, Clone, Copy)]
struct Range {
    z: u32,
    x: (i32, i32),
    y: (i32, i32),
}

impl Range {
    fn is_empty(&self) -> bool {
        self.x.0 > self.x.1 || self.y.0 > self.y.1
    }

    fn insert(&self, out: &mut BTreeSet<(u32, i32, i32)>) {
        for x in self.x.0..=self.x.1 {
            for y in self.y.0..=self.y.1 {
                out.insert((self.z, x, y));
            }
        }
    }

    /// The tiles of zoom `zd` a terrain grid over these reads: a grid's
    /// last corners and its padding lie on the next tile's first pixels.
    fn under(&self, zd: u32) -> Range {
        let s = self.z - zd;
        let last = geo::tile_grid_size(zd) - 1;
        let at = |v: i32| (v >> s).clamp(0, last);
        Range {
            z: zd,
            x: (at(self.x.0 - 1), at(self.x.1 + 1)),
            y: (at(self.y.0 - 1), at(self.y.1 + 1)),
        }
    }
}

/// How far the 3D view's terrain reaches at least (`view3d::HORIZON_M`).
const HORIZON_M: f64 = 150_000.0;
/// A far tile is split while it is nearer than this many of its widths
/// (`view3d::camera::FAR_LOD`), so one of zoom `f` is drawn up to twice
/// that from the eye.
const FAR_LOD: f64 = 3.0;
/// The coarsest far tile (`view3d::camera::FAR_MIN_ZOOM`).
const FAR_MIN_ZOOM: u32 = 3;
/// The DEM is read at a tile's zoom − 4, and near tiles also at − 2.
const DEM_COARSER: u32 = 4;
const DEM_FINER: u32 = 2;
/// Metres short of which the 3D view's near tiles never end
/// (`view3d::camera::NEAR_FLOOR_M`): kept around the area, so a camera
/// over its edge has the ground in front of it.
const NEAR_M: f64 = 2_000.0;
/// Far tiles take major roads and water from tiles this much coarser.
const FAR_VECTOR_COARSER: u32 = 2;

/// The tiles an area keeps: map tiles and elevation tiles, coarse first.
#[derive(Debug, Default, Clone)]
pub struct Plan {
    pub vector: Vec<TileKey>,
    pub dem: Vec<TileKey>,
}

/// The tiles that let the flat map at any zoom and the 3D view, its
/// horizon included, draw `b` without the network.
///
/// - Map tiles at z0–z14 over `b`, never fewer than two tiles across,
///   so zooming out from it shows a whole screen.
/// - The 3D view's near tiles over `b` and [`NEAR_M`] around it, with the
///   elevation their terrain reads.
/// - Around it, the far ring: for each far zoom `f`, terrain at `f − 4`
///   and roads and water at `f − 2` as far as tiles of `f` are drawn,
///   up to the horizon.
pub fn plan(b: &Bounds) -> Plan {
    let (ranges, dem_ranges) = ranges(b);
    let (mut vector, mut dem) = (BTreeSet::new(), BTreeSet::new());
    ranges.iter().for_each(|r| r.insert(&mut vector));
    dem_ranges.iter().for_each(|r| r.insert(&mut dem));
    let (cx, cy) = b.center();
    let order = |set: BTreeSet<(u32, i32, i32)>| {
        let mut keys: Vec<TileKey> = set
            .into_iter()
            .map(|(z, x, y)| TileKey::new(z, x, y))
            .collect();
        keys.sort_by(|a, b| {
            let d = |k: &TileKey| {
                let c = geo::ll2tile(cx, cy, k.z);
                (f64::from(k.x) + 0.5 - c.x).powi(2) + (f64::from(k.y) + 0.5 - c.y).powi(2)
            };
            a.z.cmp(&b.z).then(d(a).total_cmp(&d(b)))
        });
        keys
    };
    Plan {
        vector: order(vector),
        dem: order(dem),
    }
}

/// How many tiles [`plan`] gives for `b`, counted without making them:
/// quick at any size, the whole earth included.
pub fn size(b: &Bounds) -> usize {
    let (vector, dem) = ranges(b);
    tiles_in(&vector) + tiles_in(&dem)
}

/// The tiles in the union of `ranges`, zoom by zoom.
fn tiles_in(ranges: &[Range]) -> usize {
    (0..=MAX_TILE_ZOOM)
        .map(|z| {
            let at_z: Vec<&Range> = ranges
                .iter()
                .filter(|r| r.z == z && !r.is_empty())
                .collect();
            let mut xs: Vec<i32> = at_z.iter().flat_map(|r| [r.x.0, r.x.1 + 1]).collect();
            xs.sort_unstable();
            xs.dedup();
            xs.windows(2)
                .map(|w| {
                    let mut ys: Vec<(i32, i32)> = at_z
                        .iter()
                        .filter(|r| r.x.0 <= w[0] && w[0] <= r.x.1)
                        .map(|r| r.y)
                        .collect();
                    ys.sort_unstable();
                    let (mut rows, mut end) = (0, i32::MIN);
                    for (first, last) in ys {
                        rows += (last + 1 - first.max(end)).max(0) as usize;
                        end = end.max(last + 1);
                    }
                    rows * (w[1] - w[0]) as usize
                })
                .sum::<usize>()
        })
        .sum()
}

/// The rectangles of map tiles and of elevation tiles [`plan`] takes.
fn ranges(b: &Bounds) -> (Vec<Range>, Vec<Range>) {
    let (mut vector, mut dem) = (Vec::new(), Vec::new());
    let lat = b.center().1;
    let near = b.grown(NEAR_M);
    for z in 0..=MAX_TILE_ZOOM {
        let width = geo::tile_meters(lat, z);
        let span = (b.east - b.west).to_radians() * geo::EARTH_RADIUS_M * lat.to_radians().cos();
        let tall = (b.north - b.south).to_radians() * geo::EARTH_RADIUS_M;
        let short = (2.0 * width - span.min(tall)).max(0.0) / 2.0;
        vector.push(b.grown(short).range(z));
        if z >= FAR_MIN_ZOOM {
            let tiles = near.range(z);
            vector.push(tiles);
            dem.push(tiles.under(z.saturating_sub(DEM_COARSER)));
            dem.push(tiles.under(z - DEM_FINER));
            let far = b.grown(HORIZON_M.min(2.0 * FAR_LOD * width));
            dem.push(far.range(z).under(z.saturating_sub(DEM_COARSER)));
            vector.push(far.range(z - FAR_VECTOR_COARSER));
        }
    }
    dem.retain(|r| r.z < MAX_TILE_ZOOM);
    (vector, dem)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO_23: Bounds = Bounds {
        west: 139.56,
        south: 35.52,
        east: 139.92,
        north: 35.82,
    };

    #[test]
    fn an_area_has_every_zoom_and_its_horizon() {
        let p = plan(&TOKYO_23);
        // 306 over the wards, and the near band 2 km around them.
        let z14 = p.vector.iter().filter(|k| k.z == 14).count();
        assert_eq!(z14, 380);
        for z in 0..=14 {
            assert!(p.vector.iter().any(|k| k.z == z), "no z{z}");
        }
        for z in 0..=12 {
            assert!(p.dem.iter().any(|k| k.z == z), "no DEM z{z}");
        }
        // The horizon ring reaches past the area at the far zooms.
        let edge = geo::ll2tile(TOKYO_23.west, TOKYO_23.north, 8);
        assert!(
            p.dem
                .iter()
                .any(|k| k.z == 8 && k.x < edge.x.floor() as i32)
        );
    }

    #[test]
    fn the_size_is_the_plan_counted() {
        let thin = Bounds {
            west: 130.0,
            south: 33.0,
            east: 140.0,
            north: 33.01,
        };
        let town = Bounds {
            west: 139.52,
            south: 35.30,
            east: 139.57,
            north: 35.33,
        };
        for b in [TOKYO_23, thin, town] {
            let p = plan(&b);
            assert_eq!(size(&b), p.vector.len() + p.dem.len(), "{b:?}");
        }
        let earth = Bounds {
            west: -180.0,
            south: -85.0,
            east: 180.0,
            north: 85.0,
        };
        assert!(size(&earth) > 300_000_000);
    }

    #[test]
    fn coarse_tiles_come_first() {
        let p = plan(&TOKYO_23);
        assert!(p.vector.windows(2).all(|w| w[0].z <= w[1].z));
        assert_eq!(p.vector[0], TileKey::new(0, 0, 0));
    }
}
