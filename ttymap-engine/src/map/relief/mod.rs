//! Red relief image map (赤色立体地図) layer from GSI elevation tiles.
//!
//! The layer is a raster of half-cell pixels: each terminal cell
//! shows two of them with `▀` (fg = top, bg = bottom). Heights are
//! sampled at that screen-pixel resolution first and slope / openness
//! computed on the small grid (cheaper, and less of the DEM's stripe
//! noise than computing at full DEM resolution and shrinking).
//!
//! - `dem`     — PNG elevation tile decoding
//! - `source`  — GSI fetcher + DEM memory cache (rides `FetchLane`)
//! - `terrain` — slope and openness
//! - `color`   — xterm-256 table and Bayer dither

pub mod color;
pub mod dem;
pub mod source;
pub mod terrain;

use std::f64::consts::PI;
use std::sync::Arc;

use color::{Lut, bayer_rank, luminance};
use dem::{DemTile, TILE};
use source::{DemCache, Lookup};
use terrain::Grid;

use crate::geo::{self, LonLat};
use crate::map::render::frame::MapFrame;
use crate::map::tile::key::TileKey;

/// Below this view zoom the layer draws nothing (a 200-column view
/// is then wider than ~150 km; terrain at that scale is noise and
/// the plugin shows a notice instead). Mirrored in
/// `runtime/lua/plugin/red_relief.lua`.
pub const MIN_ZOOM: f64 = 6.0;

const WEB_MERCATOR_CIRCUMFERENCE: f64 = 2.0 * PI * 6_378_137.0;

/// Half-cell pixels for one view: `cols` × `rows` (rows = 2 per
/// terminal row), row-major; `None` where there is no elevation data.
pub struct Raster {
    pub cols: usize,
    pub rows: usize,
    pub px: Vec<Option<u8>>,
}

impl Raster {
    pub fn has_data(&self) -> bool {
        self.px.iter().any(Option::is_some)
    }
}

#[derive(PartialEq)]
struct Key {
    center: (u64, u64),
    zoom: u64,
    cols: usize,
    rows: usize,
    generation: u64,
}

/// Raster builder that keeps the last result: redraws that don't move
/// the camera (overlay ticks) and don't bring new DEM tiles reuse it.
#[derive(Default)]
pub struct Relief {
    last: Option<(Key, Arc<Raster>)>,
}

impl Relief {
    /// The raster for a view `cols` × `cell_rows` terminal cells at
    /// `center` / `zoom`, or `None` below [`MIN_ZOOM`]. Missing DEM
    /// tiles are requested; until they arrive their pixels fall back
    /// to a coarser dataset or stay empty.
    pub fn raster(
        &mut self,
        dem: &mut DemCache,
        center: LonLat,
        zoom: f64,
        cols: usize,
        cell_rows: usize,
    ) -> Option<Arc<Raster>> {
        if zoom < MIN_ZOOM || cols == 0 || cell_rows == 0 {
            return None;
        }
        let key = Key {
            center: (center.lon.to_bits(), center.lat.to_bits()),
            zoom: zoom.to_bits(),
            cols,
            rows: cell_rows * 2,
            generation: dem.generation(),
        };
        if let Some((k, raster)) = &self.last
            && *k == key
        {
            return Some(raster.clone());
        }
        let view = View::new(center, zoom, cols, cell_rows * 2);
        let raster = Arc::new(view.render(&mut |key, d| match dem.lookup(key, d) {
            Lookup::Ready(t) => Some(Some(t)),
            Lookup::Missing => Some(None),
            Lookup::Pending => None,
        }));
        // `lookup` may have queued fetches but not changed `generation`
        // (only arrivals do), so the key above stays right.
        self.last = Some((key, raster.clone()));
        Some(raster)
    }
}

/// Lookup result handed to [`View::render`]: `None` pending,
/// `Some(None)` missing, `Some(Some(tile))` ready.
type TileHeights = Option<Option<Arc<DemTile>>>;

/// Screen geometry of one raster in world pixels at the view's scale.
struct View {
    /// Integer world-pixel coordinate of the top-left screen pixel.
    /// Pixels sit on the world grid, so panning shifts the raster by
    /// whole pixels and the Bayer phase never crawls.
    x0: i64,
    y0: i64,
    cols: usize,
    rows: usize,
    /// World size in pixels (2^z · relief pixels per tile).
    world: f64,
    /// Ground metres per pixel at the view centre.
    mpp: f64,
}

impl View {
    fn new(center: LonLat, zoom: f64, cols: usize, rows: usize) -> Self {
        let z = geo::base_zoom(zoom);
        // One relief pixel is two braille pixels wide.
        let per_tile = geo::tile_size_at_zoom(zoom) / 2.0;
        let c = geo::ll2tile(center.lon, center.lat, z);
        let world = per_tile * (1u64 << z) as f64;
        Self {
            x0: (c.x * per_tile - cols as f64 / 2.0).round() as i64,
            y0: (c.y * per_tile - rows as f64 / 2.0).round() as i64,
            cols,
            rows,
            world,
            mpp: WEB_MERCATOR_CIRCUMFERENCE * center.lat.to_radians().cos() / world,
        }
    }

    /// DEM zoom levels to sample, finest first: the first whose pixel
    /// is no larger than a screen pixel (box-filtered down to it), then
    /// coarser datasets as fallback. 1 m data is used down to a third
    /// of a screen pixel, since it shows terraces the 5 m data blurs.
    fn levels(&self) -> Vec<u32> {
        let ideal = (self.world / TILE as f64).log2();
        if ideal > 16.0 {
            vec![17, 15, 14]
        } else if ideal > 16.0 - 3f64.log2() {
            vec![16, 15, 14]
        } else if ideal > 14.0 {
            vec![15, 14]
        } else {
            vec![ideal.ceil().clamp(1.0, 14.0) as u32]
        }
    }

    fn render(&self, lookup: &mut dyn FnMut(&TileKey, f64) -> TileHeights) -> Raster {
        let radius = radius_m(self.mpp);
        let res = self.mpp as f32;
        let margin = ((radius / self.mpp).ceil() as usize).min(16) + 1;
        let w = self.cols + 2 * margin;
        let h = self.rows + 2 * margin;
        let gx0 = self.x0 - margin as i64;
        let gy0 = self.y0 - margin as i64;

        let mut z = vec![f32::NAN; w * h];
        for level in self.levels() {
            if !z.iter().any(|v| v.is_nan()) {
                break;
            }
            let mosaic = Mosaic::build(self, level, (gx0, gy0, w, h), lookup);
            let n = (mosaic.scale.round() as usize).clamp(1, 3);
            for gy in 0..h {
                for gx in 0..w {
                    let cell = &mut z[gy * w + gx];
                    if cell.is_nan() {
                        *cell = mosaic.area((gx0 + gx as i64) as f64, (gy0 + gy as i64) as f64, n);
                    }
                }
            }
        }

        let grid = Grid { w, h, z };
        let lut = Lut::get();
        let irange = irange(radius) as f32;
        let openness = terrain::Openness::new(res, radius as f32);
        let mut px = Vec::with_capacity(self.cols * self.rows);
        for y in 0..self.rows {
            for x in 0..self.cols {
                let (gx, gy) = (x + margin, y + margin);
                if grid.z[gy * w + gx].is_nan() {
                    px.push(None);
                    continue;
                }
                let sat = terrain::slope(&grid, gx, gy, res) / 45.0;
                let i = openness.at(&grid, gx, gy);
                let light = color::LIGHT_MIN
                    + (1.0 - color::LIGHT_MIN) * ((i + irange) / (2.0 * irange)).clamp(0.0, 1.0);
                let rank = bayer_rank(self.x0 + x as i64, self.y0 + y as i64);
                px.push(Some(lut.index(sat, light, rank)));
            }
        }
        Raster {
            cols: self.cols,
            rows: self.rows,
            px,
        }
    }
}

/// The DEM tiles of one level covering a grid, stitched into one
/// array (NaN where a tile is missing or still loading).
struct Mosaic {
    /// DEM pixels per world pixel.
    scale: f64,
    x0: i64,
    y0: i64,
    w: usize,
    h: usize,
    z: Vec<f32>,
}

impl Mosaic {
    fn build(
        view: &View,
        level: u32,
        (gx0, gy0, w, h): (i64, i64, usize, usize),
        lookup: &mut dyn FnMut(&TileKey, f64) -> TileHeights,
    ) -> Self {
        let tiles = 1i64 << level;
        let scale = (tiles * TILE as i64) as f64 / view.world;
        let dem_px = |p: i64| (p as f64 * scale).floor() as i64;
        // DEM pixel bounds of the grid, one pixel of slack for bilinear.
        let (x0, y0) = (dem_px(gx0) - 1, dem_px(gy0) - 1);
        let (x1, y1) = (dem_px(gx0 + w as i64) + 2, dem_px(gy0 + h as i64) + 2);
        let (mw, mh) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut z = vec![f32::NAN; mw * mh];
        let t = TILE as i64;
        let centre = (
            (x0 + x1) as f64 / 2.0 / TILE as f64,
            (y0 + y1) as f64 / 2.0 / TILE as f64,
        );
        for ty in y0.div_euclid(t)..=(y1 - 1).div_euclid(t) {
            if ty < 0 || ty >= tiles {
                continue;
            }
            for tx in x0.div_euclid(t)..=(x1 - 1).div_euclid(t) {
                let key = TileKey::new(level, tx.rem_euclid(tiles) as i32, ty as i32);
                let d = (tx as f64 + 0.5 - centre.0).powi(2) + (ty as f64 + 0.5 - centre.1).powi(2);
                let Some(Some(tile)) = lookup(&key, d) else {
                    continue;
                };
                // Overlap of this tile with the bounds, in DEM pixels.
                let (cx0, cx1) = ((tx * t).max(x0), ((tx + 1) * t).min(x1));
                let (cy0, cy1) = ((ty * t).max(y0), ((ty + 1) * t).min(y1));
                let len = (cx1 - cx0) as usize;
                for py in cy0..cy1 {
                    let src = ((py - ty * t) * t + (cx0 - tx * t)) as usize;
                    let dst = (py - y0) as usize * mw + (cx0 - x0) as usize;
                    z[dst..dst + len].copy_from_slice(&tile.heights[src..src + len]);
                }
            }
        }
        Self {
            scale,
            x0,
            y0,
            w: mw,
            h: mh,
            z,
        }
    }

    /// Mean of `n`×`n` bilinear samples across world pixel (`x`, `y`):
    /// a box filter when the DEM is finer than the screen.
    fn area(&self, x: f64, y: f64, n: usize) -> f32 {
        let mut sum = 0.0;
        let mut count = 0;
        for a in 0..n {
            for b in 0..n {
                let sx = (x + (a as f64 + 0.5) / n as f64) * self.scale;
                let sy = (y + (b as f64 + 0.5) / n as f64) * self.scale;
                let v = self.bilinear(sx, sy);
                if !v.is_nan() {
                    sum += v;
                    count += 1;
                }
            }
        }
        if count == 0 {
            f32::NAN
        } else {
            sum / count as f32
        }
    }

    /// Height at DEM pixel coordinate (`x`, `y`); pixel centres are at
    /// +0.5. NaN if any of the four neighbours is.
    fn bilinear(&self, x: f64, y: f64) -> f32 {
        let (u, v) = (x - 0.5, y - 0.5);
        let (fu, fv) = (u.floor(), v.floor());
        let (du, dv) = ((u - fu) as f32, (v - fv) as f32);
        let at = |px: i64, py: i64| {
            let mx = px - self.x0;
            let my = py - self.y0;
            if mx < 0 || my < 0 || mx as usize >= self.w || my as usize >= self.h {
                return f32::NAN;
            }
            self.z[my as usize * self.w + mx as usize]
        };
        let (i, j) = (fu as i64, fv as i64);
        let top = at(i, j) * (1.0 - du) + at(i + 1, j) * du;
        let bottom = at(i, j + 1) * (1.0 - du) + at(i + 1, j + 1) * du;
        top * (1.0 - dv) + bottom * dv
    }
}

/// Openness radius in metres for `mpp` metres per pixel: 5 m at
/// 0.75, 10 m at 1.5, 30 m at 6 (what read best in the prototype),
/// then about 4.5 pixels.
fn radius_m(mpp: f64) -> f64 {
    if mpp <= 1.5 {
        (mpp * 20.0 / 3.0).max(5.0)
    } else {
        10.0 + (mpp - 1.5) * 20.0 / 4.5
    }
}

/// Openness span mapped to the full lightness range: ±10° at r = 5 m,
/// ±12° from r = 10 m.
fn irange(radius: f64) -> f64 {
    10.0 + 2.0 * ((radius - 5.0) / 5.0).clamp(0.0, 1.0)
}

/// Lay `raster` under `frame`. Empty cells become `▀` with the two
/// relief pixels; cells holding line dots or text keep their glyph
/// on the top pixel's color, with the glyph switched to black or
/// white when its own color would not stand out. Pixels without
/// data show `background`.
pub fn compose(frame: &mut MapFrame, raster: &Raster, background: u8) {
    let cols = frame.cols as usize;
    if raster.cols != cols || raster.rows < frame.rows as usize * 2 {
        return;
    }
    for (i, cell) in frame.cells.iter_mut().enumerate() {
        let (row, col) = (i / cols, i % cols);
        let top = raster.px[2 * row * cols + col];
        let bottom = raster.px[(2 * row + 1) * cols + col];
        if top.is_none() && bottom.is_none() {
            continue;
        }
        if cell.ch == '\u{2800}' {
            cell.ch = '▀';
            cell.fg = top.unwrap_or(background);
            cell.bg = bottom.unwrap_or(background);
        } else {
            cell.bg = top.or(bottom).unwrap_or(background);
            cell.fg = readable(cell.fg, cell.bg);
        }
    }
}

/// `fg` if it reaches a 3:1 contrast ratio on `bg`, else black or
/// white, whichever contrasts more.
fn readable(fg: u8, bg: u8) -> u8 {
    let ratio = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);
    let lb = luminance(bg);
    if ratio(luminance(fg), lb) >= 3.0 {
        fg
    } else if ratio(0.0, lb) >= ratio(1.0, lb) {
        16
    } else {
        231
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::render::frame::MapCell;

    /// A synthetic surface sampled as DEM tiles: a ridge plus terraces,
    /// with a no-data hole and nothing beyond `ty > limit_y`.
    fn synthetic(key: &TileKey) -> TileHeights {
        let world = (TILE << key.z) as f64;
        let heights = (0..TILE * TILE)
            .map(|i| {
                let x = (key.x as usize * TILE + i % TILE) as f64 / world;
                let y = (key.y as usize * TILE + i / TILE) as f64 / world;
                let ridge = 200.0 - ((x - 0.877645).abs() * 4.0e6);
                let terrace = ((y * 2.0e5).floor() * 3.0) as f32;
                ridge as f32 + terrace
            })
            .collect();
        Some(Some(Arc::new(DemTile { heights })))
    }

    fn render_at(lon: f64, lat: f64, zoom: f64) -> (View, Raster) {
        let view = View::new(LonLat { lon, lat }, zoom, 80, 40);
        let raster = view.render(&mut |k, _| synthetic(k));
        (view, raster)
    }

    #[test]
    fn levels_follow_zoom() {
        let at = |zoom| {
            View::new(
                LonLat {
                    lon: 135.95,
                    lat: 33.9,
                },
                zoom,
                200,
                100,
            )
            .levels()
        };
        assert_eq!(at(17.4), vec![17, 15, 14]);
        assert_eq!(at(16.5), vec![16, 15, 14]);
        assert_eq!(at(15.5), vec![16, 15, 14]);
        assert_eq!(at(15.3), vec![15, 14]);
        assert_eq!(at(12.0), vec![11]);
        assert_eq!(at(11.5), vec![11]);
    }

    #[test]
    fn panning_by_whole_pixels_shifts_the_raster_unchanged() {
        let zoom = 17.4;
        let (a, ra) = render_at(135.9522, 33.8950, zoom);
        // Move the centre by exactly 5 pixels east and 3 south.
        let per_tile = geo::tile_size_at_zoom(zoom) / 2.0;
        let z = geo::base_zoom(zoom);
        let c = geo::ll2tile(135.9522, 33.8950, z);
        let ll = geo::tile2ll(c.x + 5.0 / per_tile, c.y + 3.0 / per_tile, z);
        let (b, rb) = render_at(ll.lon, ll.lat, zoom);
        assert_eq!((b.x0 - a.x0, b.y0 - a.y0), (5, 3));
        let mut compared = 0;
        for y in 0..ra.rows - 3 {
            for x in 0..ra.cols - 5 {
                assert_eq!(ra.px[(y + 3) * ra.cols + x + 5], rb.px[y * rb.cols + x]);
                compared += 1;
            }
        }
        assert!(compared > 2000);
        // And the raster is not trivially uniform.
        let distinct: std::collections::HashSet<_> = ra.px.iter().collect();
        assert!(distinct.len() > 4, "{distinct:?}");
    }

    #[test]
    fn subpixel_pan_keeps_dither_phase() {
        let zoom = 17.4;
        let (a, ra) = render_at(135.9522, 33.8950, zoom);
        let per_tile = geo::tile_size_at_zoom(zoom) / 2.0;
        let z = geo::base_zoom(zoom);
        let c = geo::ll2tile(135.9522, 33.8950, z);
        let ll = geo::tile2ll(c.x + 0.3 / per_tile, c.y, z);
        let (b, rb) = render_at(ll.lon, ll.lat, zoom);
        assert_eq!((a.x0, a.y0), (b.x0, b.y0));
        assert_eq!(ra.px, rb.px);
    }

    #[test]
    fn missing_tiles_leave_pixels_empty() {
        let view = View::new(
            LonLat {
                lon: 135.95,
                lat: 33.9,
            },
            12.0,
            40,
            20,
        );
        let raster = view.render(&mut |_, _| Some(None));
        assert!(!raster.has_data());
        let pending = view.render(&mut |_, _| None);
        assert!(pending.px.iter().all(Option::is_none));
    }

    #[test]
    fn coarser_level_fills_where_finer_is_missing() {
        let view = View::new(
            LonLat {
                lon: 135.95,
                lat: 33.9,
            },
            18.0,
            40,
            20,
        );
        let raster = view.render(&mut |k, _| if k.z == 17 { Some(None) } else { synthetic(k) });
        assert!(raster.px.iter().all(Option::is_some));
    }

    #[test]
    fn radius_and_irange_match_the_prototype() {
        assert_eq!(radius_m(0.75), 5.0);
        assert_eq!(radius_m(1.5), 10.0);
        assert!((radius_m(6.0) - 30.0).abs() < 1e-9);
        assert_eq!(irange(5.0), 10.0);
        assert_eq!(irange(30.0), 12.0);
    }

    fn frame(cells: Vec<MapCell>, cols: u16, rows: u16) -> MapFrame {
        MapFrame {
            cells,
            cols,
            rows,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 0.0,
        }
    }

    #[test]
    fn compose_fills_empty_cells_and_keeps_glyphs_readable() {
        let blank = MapCell {
            ch: '\u{2800}',
            fg: 0,
            bg: 16,
        };
        let road = MapCell {
            ch: '⠉',
            fg: 231,
            bg: 16,
        };
        let mut f = frame(vec![blank.clone(), road, blank], 3, 1);
        let raster = Raster {
            cols: 3,
            rows: 2,
            // white, white, red / white, white, nothing
            px: vec![Some(231), Some(231), Some(196), Some(255), Some(231), None],
        };
        compose(&mut f, &raster, 16);
        assert_eq!(
            (f.cells[0].ch, f.cells[0].fg, f.cells[0].bg),
            ('▀', 231, 255)
        );
        // White road dots on a white pixel turn black.
        assert_eq!(
            (f.cells[1].ch, f.cells[1].fg, f.cells[1].bg),
            ('⠉', 16, 231)
        );
        // Bottom pixel without data shows the background.
        assert_eq!(
            (f.cells[2].ch, f.cells[2].fg, f.cells[2].bg),
            ('▀', 196, 16)
        );
    }

    #[test]
    fn readable_keeps_contrasting_colors() {
        assert_eq!(readable(16, 231), 16);
        assert_eq!(readable(231, 16), 231);
        assert_eq!(readable(230, 231), 16);
        assert_eq!(readable(17, 16), 231);
    }
}
