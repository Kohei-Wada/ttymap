//! Render pipeline — owns tile cache and renderer.
//! Encapsulates the full data flow: Viewport → tile fetch → draw → MapFrame.
//! thread.rs calls pipeline methods without knowing the internals.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rstar::AABB;
use serde::{Deserialize, Serialize};

use super::frame::MapFrame;
use super::objects::{ObjectOp, Objects};
use super::places::{Places, SharedPlaces};
use super::renderer::{LayerData, Renderer, TileData, Tiles};
use super::street::{self, Around, Street};
use super::view::{VisibleTile, misses, visible_tiles};
use super::view3d::View3dRenderer;
use crate::geo::ScreenTurn;
use crate::map::Viewport;
use crate::map::styler::{StyleType, Styler};
use crate::map::terrain::bare;
use crate::map::tile::decode::{DecodedTile, TileLayer};
use crate::map::tile::{Feature, MapStore, TileKey, maritime};

/// z14 tiles whose tallest buildings are kept: the 3×3 around each of
/// the at most 40 near and 24 mid tiles.
const TALLS: usize = 256;
/// Tiles whose names are kept: each frame names the 3×3 around the
/// center at every second zoom down from its own.
const PLACES: usize = 256;
/// How many zooms up a tile not in yet looks for a coarser tile in
/// memory to draw in its place: zooming in a few steps at once still
/// finds the tiles of the view it left.
const STAND_IN_DEPTH: u32 = 4;
/// Stand-ins kept, each until its tile comes: a frame's near and mid
/// tiles in 3D.
const STAND_INS: usize = 64;
/// What an inset draws: the coast, the rivers and, at an inset's zoom,
/// only the large roads; no railways.
const INSET_LAYERS: &[&str] = &["water", "waterway", "transportation"];
const INSET_WITHOUT: &[&str] = &["rail", "transit"];

pub struct RenderPipeline {
    tile_cache: MapStore,
    renderer: Renderer,
    view3d: View3dRenderer,
    /// Objects drawn in every 3D frame until removed.
    objects: Objects,
    /// Whether the last frame was 3D: its scenes are kept until a flat one.
    in_3d: bool,
    /// The tile build what is kept here was last checked against: a
    /// new one makes it stale, to be replaced tile by tile.
    built_from: u64,
    /// The tiles the frame being drawn uses.
    used: HashSet<TileKey>,
    /// The tallest building over each grid cell of recent z14 tiles,
    /// which lower the ground under them (`terrain::bare`).
    talls: lru::LruCache<TileKey, Arc<[f32]>>,
    /// What the last frame needed and did not have.
    gaps: Gaps,
    /// The names of recent tiles.
    places: lru::LruCache<TileKey, Arc<Places>>,
    /// The street the last frame gave.
    street: Option<String>,
    /// Parts of coarser tiles drawn in place of tiles not in yet, by
    /// the tile they stand in for and the tile they were cut from.
    stand_ins: lru::LruCache<TileKey, (TileKey, Arc<DecodedTile>)>,
    /// Draws the inset; made at the first one.
    inset: Option<Renderer>,
}

/// How a `Draw` treats the tiles that are not in yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrawMode {
    /// Draw at once with the tiles at hand, and again as more come in.
    /// A pass that runs long is cut short, and a later `Draw` replaces
    /// one not drawn yet.
    Hurry,
    /// Wait until every tile the view needs is in or has failed, for at
    /// most `max_ms`, then draw it whole. Always drawn, in its turn.
    Wait { max_ms: u32 },
}

/// The longest a waiting draw sleeps between looks at the tiles.
const WAIT_STEP: Duration = Duration::from_millis(50);

/// The tiles a frame was drawn without because they had not loaded.
/// A tile the source does not have (HTTP 404) is not a gap: it is drawn
/// empty.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Gaps {
    /// Map tiles, sorted.
    pub tiles: Vec<TileKey>,
    /// Elevation tiles of the 3D view's terrain, by the map tile they
    /// raise, sorted.
    pub terrain: Vec<TileKey>,
}

impl Gaps {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty() && self.terrain.is_empty()
    }

    pub fn count(&self) -> u32 {
        (self.tiles.len() + self.terrain.len()) as u32
    }

    fn from_sets(tiles: HashSet<TileKey>, terrain: HashSet<TileKey>) -> Self {
        let sorted = |set: HashSet<TileKey>| {
            let mut keys: Vec<_> = set.into_iter().collect();
            keys.sort_by_key(|k| (k.z, k.x, k.y));
            keys
        };
        Self {
            tiles: sorted(tiles),
            terrain: sorted(terrain),
        }
    }
}

impl RenderPipeline {
    /// Build a pipeline from its two owned subsystems. The caller
    /// constructs the `MapStore` (see [`crate::map::tile::build`]) so
    /// the backend selection stays visible at the composition root.
    pub fn new(
        tile_cache: MapStore,
        styler: Arc<Styler>,
        language: String,
        width: usize,
        height: usize,
    ) -> Self {
        let renderer = Renderer::new(styler, language, width, height);
        Self {
            tile_cache,
            renderer,
            view3d: View3dRenderer::new(),
            objects: Objects::default(),
            in_3d: false,
            built_from: 0,
            used: HashSet::new(),
            talls: lru::LruCache::new(std::num::NonZeroUsize::new(TALLS).expect("nonzero")),
            gaps: Gaps::default(),
            places: lru::LruCache::new(std::num::NonZeroUsize::new(PLACES).expect("nonzero")),
            street: None,
            stand_ins: lru::LruCache::new(std::num::NonZeroUsize::new(STAND_INS).expect("nonzero")),
            inset: None,
        }
    }

    /// How the 3D view draws its sky from the next frame on.
    pub fn set_sky(&mut self, sky: crate::map::render::view3d::SkyLook) {
        self.view3d.sky = sky;
    }

    /// The time the 3D view's sky is drawn for from the next frame on.
    pub fn set_sky_time(&mut self, when: crate::config::Sky) {
        self.view3d.sky.when = when;
    }

    /// The world's time the sky is drawn for from the next frame on,
    /// in place of the frame's own; `None` draws it for the frame's.
    pub fn set_clock(&mut self, clock: Option<f64>) {
        self.view3d.clock = clock;
    }

    pub fn apply_object(&mut self, op: ObjectOp) {
        self.objects.apply([op]);
    }

    /// Process a `Viewport` into a `MapFrame` drawn for `time`, unix
    /// seconds. Returns `None` if no tiles are available yet.
    pub fn render(
        &mut self,
        vp: &Viewport,
        overlays: &crate::map::render::overlay::Overlays,
        time: f64,
    ) -> Option<MapFrame> {
        let started = std::time::Instant::now();
        let mut frame = self.draw(vp, overlays, time);
        if let Some(frame) = &mut frame {
            frame.aspect = vp.aspect;
            frame.places = self.places_around(vp);
            frame.street = self.street_at(vp);
            frame.inset = overlays
                .inset
                .and_then(|inset| self.draw_inset(&inset, vp.aspect))
                .map(Box::new);
        }
        let used = std::mem::take(&mut self.used);
        self.tile_cache.refresh_in_view(&used);
        let mut frame = frame?;
        frame.render_ms = started.elapsed().as_secs_f32() * 1000.0;
        Some(frame)
    }

    fn draw(
        &mut self,
        vp: &Viewport,
        overlays: &crate::map::render::overlay::Overlays,
        time: f64,
    ) -> Option<MapFrame> {
        self.follow_build();
        if let Some(view) = vp.view3d {
            let z = super::view3d::tile_zoom(vp.zoom, self.renderer.width());
            self.tile_cache.set_view(vp.center.lon, vp.center.lat, z);
            self.follow_build();
            if !std::mem::replace(&mut self.in_3d, true) {
                self.view3d.forget();
                self.talls.clear();
            }
            let started = std::time::Instant::now();
            let center = crate::geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let cache = std::cell::RefCell::new(&mut self.tile_cache);
            let terrain = cache.borrow().has_dem();
            let missing = std::cell::RefCell::new(HashSet::new());
            let mut flat = HashSet::new();
            let talls = &mut self.talls;
            let stand_ins = std::cell::RefCell::new(&mut self.stand_ins);
            let mut stand_in =
                |key: &TileKey| stand_in(&cache.borrow(), &mut stand_ins.borrow_mut(), key);
            let mut grid = |key: &TileKey| {
                let mut cache = cache.borrow_mut();
                let tall = (key.z == bare::ZOOM).then(|| {
                    bare::Tall::new(key, |k| {
                        if let Some(t) = talls.get(k) {
                            return Some(t.clone());
                        }
                        let t: Arc<[f32]> = bare::tallest(cache.want_tile(k)?).into();
                        talls.put(k.clone(), t.clone());
                        Some(t)
                    })
                });
                let mut g = crate::map::terrain::grid::grid(
                    key,
                    cache.dem_mut()?,
                    (center.x, center.y),
                    z,
                    tall.as_ref().and_then(Option::as_ref),
                );
                if let (Some(g), Some(None)) = (&mut g, &tall) {
                    g.provisional = true;
                    flat.insert(key.clone());
                }
                if g.as_ref().is_none_or(|g| g.provisional) {
                    flat.insert(key.clone());
                }
                g
            };
            let ask = super::view3d::FrameRequest {
                vp,
                view,
                renderer: &self.renderer,
                overlays,
                objects: &self.objects,
                time,
            };
            let mut frame = self.view3d.draw(
                &ask,
                |key, f| match cache.borrow_mut().want_tile(key) {
                    Some(t) => {
                        missing.borrow_mut().remove(key);
                        stand_ins.borrow_mut().pop(key);
                        f(t)
                    }
                    None => {
                        missing.borrow_mut().insert(key.clone());
                    }
                },
                Some(&mut stand_in),
                terrain.then_some(&mut grid as super::view3d::GridSource<'_>),
            );
            self.used.extend(self.view3d.take_used());
            self.gaps = Gaps::from_sets(missing.into_inner(), flat);
            frame.missing = self.gaps.count();
            if terrain {
                frame.credits = Some(crate::map::terrain::source::ATTRIBUTION.to_string());
            }
            log::debug!("3d frame: {:?}", started.elapsed());
            return Some(frame);
        }
        if std::mem::take(&mut self.in_3d) {
            self.view3d.forget();
        }
        let z = crate::geo::base_zoom(vp.zoom);
        self.tile_cache.set_view(vp.center.lon, vp.center.lat, z);
        let turn = self.turn_for(vp);
        let visible = self.visible_tiles_for(vp);
        self.load_visible(&visible);
        self.used
            .extend(visible.iter().map(|v| TileKey::new(v.z, v.x, v.y)));
        let (missing, parts) = self.stand_ins_for(&visible);
        let tile_data = Self::collect_tile_data(
            &self.tile_cache,
            &self.renderer,
            &visible,
            vp.zoom,
            turn.as_ref(),
            &parts,
        );
        self.gaps = Gaps::from_sets(missing, HashSet::new());
        self.renderer
            .draw_still(
                Tiles {
                    changes: self.tile_cache.changes(),
                    parts: &parts,
                },
                &tile_data,
                vp.zoom,
                vp.center,
                &overlays.lines,
                turn,
            )
            .map(|mut f| {
                f.center = vp.center;
                f.zoom = vp.zoom;
                f.heading = vp.heading;
                f.missing = self.gaps.count();
                f
            })
    }

    /// On a new tile build, mark what is kept here stale; drop what was
    /// built from each tile whose new copy has come.
    fn follow_build(&mut self) {
        let generation = self.tile_cache.generation();
        if generation != self.built_from {
            self.built_from = generation;
            let mut sources = self.view3d.sources();
            sources.extend(self.stand_ins.iter().map(|(_, (from, _))| from.clone()));
            sources.extend(self.talls.iter().map(|(k, _)| k.clone()));
            sources.extend(self.places.iter().map(|(k, _)| k.clone()));
            self.tile_cache.mark_stale(sources);
        }
        for key in self.tile_cache.take_replaced() {
            self.forget_tile(&key);
        }
    }

    /// Drop what was built from tile `key`, which has been replaced.
    fn forget_tile(&mut self, key: &TileKey) {
        let cut: Vec<TileKey> = self
            .stand_ins
            .iter()
            .filter(|(k, (from, _))| *k == key || from == key)
            .map(|(k, _)| k.clone())
            .collect();
        for k in cut {
            self.stand_ins.pop(&k);
        }
        self.places.pop(key);
        self.view3d.forget_tile(key);
        let old = self.talls.pop(key);
        if key.z == bare::ZOOM {
            // The grids around only change if its tallest buildings did,
            // which a new build seldom brings.
            let now = self.tile_cache.peek_tile(key).map(bare::tallest);
            match (old, now) {
                (Some(old), Some(now)) if *old == *now => {
                    self.talls.put(key.clone(), old);
                }
                _ => self.view3d.forget_grids_around(key),
            }
        }
    }

    /// A small flat map of [`INSET_LAYERS`], without names, its water
    /// as shade. Asks for its tiles, and draws those not in yet from their stand-ins.
    fn draw_inset(
        &mut self,
        inset: &crate::map::render::overlay::Inset,
        aspect: f64,
    ) -> Option<MapFrame> {
        let (w, h) = (usize::from(inset.cols) * 2, usize::from(inset.rows) * 4);
        if w == 0 || h == 0 {
            return None;
        }
        let mut renderer = self.inset.take().unwrap_or_else(|| {
            let mut r = Renderer::new(
                self.renderer.styler_arc(),
                self.renderer.language().to_string(),
                w,
                h,
            );
            r.set_labels_visible(false);
            r.set_only_layers(INSET_LAYERS, INSET_WITHOUT);
            r.set_shade_fills(true);
            r
        });
        if (renderer.width(), renderer.height()) != (w, h) {
            renderer.set_size(w, h);
        }
        renderer.set_styler(self.renderer.styler_arc());
        renderer.hurry = self.renderer.hurry;
        let turn = ScreenTurn::new(inset.heading, aspect, w as f64, h as f64);
        let visible = visible_tiles(
            inset.center.lon,
            inset.center.lat,
            inset.zoom,
            w,
            h,
            turn.as_ref(),
        );
        self.load_visible(&visible);
        self.used
            .extend(visible.iter().map(|v| TileKey::new(v.z, v.x, v.y)));
        let (_, parts) = self.stand_ins_for(&visible);
        let tile_data = Self::collect_tile_data(
            &self.tile_cache,
            &renderer,
            &visible,
            inset.zoom,
            turn.as_ref(),
            &parts,
        );
        let frame = renderer
            .draw_still(
                Tiles {
                    changes: self.tile_cache.changes(),
                    parts: &parts,
                },
                &tile_data,
                inset.zoom,
                inset.center,
                &[],
                turn,
            )
            .map(|mut f| {
                f.center = inset.center;
                f.zoom = inset.zoom;
                f.heading = inset.heading;
                f.aspect = aspect;
                f
            });
        self.inset = Some(renderer);
        frame
    }

    /// The names of the loaded tiles about the center: the 3×3 at the
    /// frame's tile zoom and at every second zoom below. Never fetches.
    fn places_around(&mut self, vp: &Viewport) -> Vec<SharedPlaces> {
        let top = self.tile_zoom(vp);
        let mut out = Vec::new();
        for z in (0..=top).rev().step_by(2) {
            let c = crate::geo::ll2tile(vp.center.lon, vp.center.lat, z);
            let size = crate::geo::tile_grid_size(z);
            let (cx, cy) = (c.x.floor() as i32, c.y.floor() as i32);
            for y in cy - 1..=cy + 1 {
                if !(0..size).contains(&y) {
                    continue;
                }
                for x in cx - 1..=cx + 1 {
                    let key = TileKey::new(z, x.rem_euclid(size), y);
                    if out.iter().any(|(k, _)| *k == key) {
                        continue;
                    }
                    let places = match self.places.get(&key) {
                        Some(p) => p.clone(),
                        None => {
                            let Some(tile) = self.tile_cache.peek_tile(&key) else {
                                continue;
                            };
                            let p = Arc::new(Places::new(&key, tile, self.renderer.language()));
                            self.places.put(key.clone(), p.clone());
                            p
                        }
                    };
                    self.used.insert(key.clone());
                    out.push((key, SharedPlaces::new(places)));
                }
            }
        }
        out.into_iter().map(|(_, p)| p).collect()
    }

    /// The street at the center from the loaded tiles of the finest
    /// zoom about it, when the frame is drawn from them. Never fetches.
    fn street_at(&mut self, vp: &Viewport) -> Option<Street> {
        let z = crate::geo::MAX_TILE_ZOOM;
        if self.tile_zoom(vp) < z {
            self.street = None;
            return None;
        }
        let c = crate::geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let size = crate::geo::tile_grid_size(z);
        let (cx, cy) = (c.x.floor() as i32, c.y.floor() as i32);
        let mut tiles = Vec::with_capacity(9);
        for y in (cy - 1..=cy + 1).filter(|y| (0..size).contains(y)) {
            for x in cx - 1..=cx + 1 {
                if let Some(tile) =
                    self.tile_cache
                        .peek_tile(&TileKey::new(z, x.rem_euclid(size), y))
                {
                    tiles.push(Around {
                        origin: [f64::from(x), f64::from(y)],
                        tile,
                    });
                }
            }
        }
        let found = street::at(
            &tiles,
            [c.x, c.y],
            vp.center,
            self.renderer.language(),
            self.street.as_deref(),
        );
        self.street = found.as_ref().map(|s| s.name.clone());
        found
    }

    /// The zoom of the tiles a frame of `vp` is drawn from.
    fn tile_zoom(&self, vp: &Viewport) -> u32 {
        match vp.view3d {
            Some(_) => super::view3d::tile_zoom(vp.zoom, self.renderer.width()),
            None => crate::geo::base_zoom(vp.zoom),
        }
    }

    /// Draw `vp` once every tile it needs is in or has failed, or `max`
    /// has passed, whole: no pass is cut short. `wait` blocks for at
    /// most its argument, or until a tile may have come. True with the
    /// frame if `max` ran out.
    pub fn render_waiting(
        &mut self,
        vp: &Viewport,
        overlays: &crate::map::render::overlay::Overlays,
        time: f64,
        max: Duration,
        mut wait: impl FnMut(Duration),
    ) -> (Option<MapFrame>, bool) {
        let deadline = Instant::now() + max;
        // What earlier views asked for is not waited for, unless this one asks again.
        self.tile_cache.forget_waits();
        // Each draw asks for the tiles it and its inset lack; a tile that comes may
        // show that more are needed.
        self.render(vp, overlays, time);
        let mut timed_out = false;
        loop {
            // Tiles that landed after the last look while the lanes went
            // idle are still drawn, and may ask for more.
            let idle = self.is_tile_fetch_idle();
            if self.poll_tiles() {
                self.render(vp, overlays, time);
                continue;
            }
            if idle {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                timed_out = true;
                break;
            }
            wait(WAIT_STEP.min(deadline - now));
        }
        self.renderer.hurry = false;
        let frame = self.render(vp, overlays, time);
        self.renderer.hurry = true;
        (frame, timed_out)
    }

    /// Poll for completed tile fetches. Returns true if new tiles arrived.
    pub fn poll_tiles(&mut self) -> bool {
        self.tile_cache.poll_completed()
    }

    /// The tiles the last [`Self::render`] drew without.
    pub fn gaps(&self) -> &Gaps {
        &self.gaps
    }

    /// The latest errors of failed fetches: map tiles, then elevation.
    pub fn last_fetch_errors(&self) -> (Option<String>, Option<String>) {
        (
            self.tile_cache.last_fetch_error(),
            self.tile_cache.last_dem_error(),
        )
    }

    /// Whether the tile backend has finished all outstanding fetches.
    /// See [`crate::map::tile::store::MapStore::is_fetch_idle`].
    pub fn is_tile_fetch_idle(&self) -> bool {
        self.tile_cache.is_fetch_idle()
    }

    /// Prefetch tiles around the current view so pan / zoom feels
    /// instant instead of flashing black while HTTP fetches run.
    ///
    /// Three layers:
    /// 1. Outer ring at distance 2 from the center tile at the current
    ///    zoom — pre-warms tiles for short pans before they enter the
    ///    visible window.
    /// 2. **Every visible tile's four children at z+1**, so a
    ///    zoom-in lands on already-warm tiles wherever the user is
    ///    looking (not just near the center).
    /// 3. **Every visible tile's parent at z-1** (deduped because
    ///    adjacent tiles share a parent), so zoom-out is also warm.
    ///
    /// The visible tiles are those of the turned map, as drawn.
    pub fn prefetch(&mut self, vp: &Viewport) {
        if vp.view3d.is_some() {
            return;
        }
        let z = crate::geo::base_zoom(vp.zoom);
        let grid = crate::geo::tile_grid_size(z);
        let center = crate::geo::ll2tile(vp.center.lon, vp.center.lat, z);
        let cx = center.x.floor() as i32;
        let cy = center.y.floor() as i32;

        // Outer ring at distance 2 (5×5 minus inner 3×3 minus corners).
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                if (-1..=1).contains(&dx) && (-1..=1).contains(&dy) {
                    continue;
                }
                if dx.abs() == 2 && dy.abs() == 2 {
                    continue;
                }
                let ty = cy + dy;
                if ty < 0 || ty >= grid {
                    continue;
                }
                let tx = (cx + dx).rem_euclid(grid);
                self.tile_cache.request_tile(z, tx, ty);
            }
        }

        let visible = self.visible_tiles_for(vp);

        // z+1: every visible tile's four children.
        if z < 14 {
            let child_z = z + 1;
            let child_grid = crate::geo::tile_grid_size(child_z);
            for vt in &visible {
                let bx = vt.x * 2;
                let by = vt.y * 2;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let ty = by + dy;
                        if ty < 0 || ty >= child_grid {
                            continue;
                        }
                        let tx = (bx + dx).rem_euclid(child_grid);
                        self.tile_cache.request_tile(child_z, tx, ty);
                    }
                }
            }
        }

        // z-1: parent of every visible tile (adjacent tiles share
        // parents, so dedupe).
        if z > 0 {
            let parent_z = z - 1;
            let parent_grid = crate::geo::tile_grid_size(parent_z);
            let mut seen: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
            for vt in &visible {
                let up = TileKey::new(z, vt.x, vt.y).ancestor(1);
                let (px, py) = (up.x.rem_euclid(parent_grid), up.y);
                if py < 0 || py >= parent_grid {
                    continue;
                }
                if seen.insert((px, py)) {
                    self.tile_cache.request_tile(parent_z, px, py);
                }
            }
        }
    }

    /// Resize the renderer canvas.
    pub fn resize(&mut self, width: usize, height: usize) {
        self.renderer.set_size(width, height);
    }

    /// Swap the active `Styler` — used for runtime theme switching.
    /// Cached decoded tiles are theme-agnostic (`tile::decode` does not
    /// consult a styler), so no cache flush is needed.
    pub fn set_styler(&mut self, styler: Arc<Styler>) {
        self.renderer.set_styler(styler);
        self.view3d.forget();
    }

    /// Show / hide tile text labels. Forwards to the underlying
    /// `Renderer`. No tile cache flush — the styler still classifies
    /// features the same; only the second-pass symbol draw is gated.
    pub fn set_labels_visible(&mut self, visible: bool) {
        self.renderer.set_labels_visible(visible);
    }

    /// Show / hide one MVT source layer. Forwards to the underlying
    /// `Renderer`. No tile cache flush — hiding only short-circuits
    /// the per-layer draw branch; decoded features stay in cache.
    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        self.renderer.set_layer_visible(layer, visible);
        self.view3d.forget();
    }

    // ── Private ──────────────────────────────────────────────────────────

    /// Compute the set of visible tiles for a viewport against the
    /// renderer's current canvas. Centralised so `render` and
    /// `prefetch` share the same call shape (both consume the same
    /// function of the same inputs, just in different iterations of
    /// the render-thread loop).
    fn visible_tiles_for(&self, vp: &Viewport) -> Vec<VisibleTile> {
        visible_tiles(
            vp.center.lon,
            vp.center.lat,
            vp.zoom,
            self.renderer.width(),
            self.renderer.height(),
            self.turn_for(vp).as_ref(),
        )
    }

    /// How the flat map is turned on the renderer's canvas; `None`
    /// north up.
    fn turn_for(&self, vp: &Viewport) -> Option<ScreenTurn> {
        ScreenTurn::new(
            vp.heading,
            vp.aspect,
            self.renderer.width() as f64,
            self.renderer.height() as f64,
        )
    }

    /// The visible tiles not in yet, and the stand-ins of those that
    /// have one. Drops the stand-ins of those that came.
    fn stand_ins_for(
        &mut self,
        visible: &[VisibleTile],
    ) -> (HashSet<TileKey>, Vec<(TileKey, Arc<DecodedTile>)>) {
        let (missing, here): (HashSet<TileKey>, HashSet<TileKey>) = visible
            .iter()
            .map(|v| TileKey::new(v.z, v.x, v.y))
            .partition(|k| self.tile_cache.peek_tile(k).is_none());
        for k in &here {
            self.stand_ins.pop(k);
        }
        let parts = missing
            .iter()
            .filter_map(|k| {
                Some((
                    k.clone(),
                    stand_in(&self.tile_cache, &mut self.stand_ins, k)?,
                ))
            })
            .collect();
        self.used.extend(
            missing
                .iter()
                .filter_map(|k| self.stand_ins.peek(k).map(|(from, _)| from.clone())),
        );
        (missing, parts)
    }

    /// Bring the visible tiles into memory, or ask for them.
    fn load_visible(&mut self, visible: &[VisibleTile]) {
        if visible.iter().any(|v| v.z <= maritime::MAX_Z) {
            self.tile_cache.request_maritime();
        }
        let keys: Vec<TileKey> = visible
            .iter()
            .map(|v| TileKey::new(v.z, v.x, v.y))
            .collect();
        self.tile_cache.load_tiles(&keys);
    }

    /// Collect features from tile cache for visible tiles.
    /// Bridge between tile subsystem and renderer.
    ///
    /// At z0–z3 the maritime overlay's `boundary` features join the
    /// tile's own, as a second `boundary` layer right after it. A tile
    /// not in is drawn from its stand-in in `parts`, if any, without names.
    fn collect_tile_data<'a>(
        cache: &'a MapStore,
        renderer: &Renderer,
        visible: &[VisibleTile],
        zoom: f64,
        turn: Option<&ScreenTurn>,
        parts: &'a [(TileKey, Arc<DecodedTile>)],
    ) -> Vec<TileData<'a>> {
        let draw_order = renderer.draw_order(zoom);
        let (width, height) = (renderer.width(), renderer.height());
        let (w, h) = (width as f64, height as f64);
        // The north-up box the canvas covers, turned or not.
        let (reach_w, reach_h) = turn.map_or((w / 2.0, h / 2.0), |t| t.reach());
        let bounds = [
            w / 2.0 - reach_w,
            h / 2.0 - reach_h,
            w / 2.0 + reach_w,
            h / 2.0 + reach_h,
        ];
        let mut result = Vec::new();

        for vis in visible {
            let key = TileKey::new(vis.z, vis.x, vis.y);
            let found = cache.peek_tile(&key).map(|t| (t, false)).or_else(|| {
                parts
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, t)| (&**t, true))
            });
            let Some((decoded, stand_in)) = found else {
                result.push(TileData {
                    vis: vis.clone(),
                    layers: Vec::new(),
                    roads: None,
                });
                continue;
            };

            let mut layers: Vec<LayerData> = Vec::new();
            for layer_name in draw_order {
                let sources = [
                    decoded.layers.get(*layer_name),
                    (*layer_name == "boundary")
                        .then(|| cache.maritime_layer(&key))
                        .flatten(),
                ];
                for (own, tile_layer) in sources
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, l)| Some((i == 0, l?)))
                {
                    let mut features = query(tile_layer, vis, bounds);
                    if turn.is_some() {
                        // The box's corners lie off the turned screen.
                        let k = vis.size / tile_layer.extent as f64;
                        features.retain(|f| {
                            let x = |t: f64| vis.pos_x + t * k;
                            let y = |t: f64| vis.pos_y + t * k;
                            let bbox = [x(f.min_x), y(f.min_y), x(f.max_x), y(f.max_y)];
                            !misses(turn, bbox, width, height)
                        });
                    }
                    if !features.is_empty() {
                        // Maritime features belong to another tile than
                        // `decoded`, so its memo can't hold them.
                        let mut rules =
                            own.then(|| decoded.styles.resolve(renderer.styler(), &features));
                        if let Some(rules) = rules.as_mut().filter(|_| stand_in) {
                            let styler = renderer.styler();
                            let drawn = |id: &Option<_>| {
                                id.is_none_or(|id| styler.rule(id).style_type != StyleType::Symbol)
                            };
                            let mut i = 0;
                            features.retain(|_| {
                                i += 1;
                                drawn(&rules[i - 1])
                            });
                            rules.retain(drawn);
                        }
                        layers.push(LayerData {
                            name: layer_name.to_string(),
                            extent: tile_layer.extent,
                            features,
                            rules,
                        });
                    }
                }
            }

            result.push(TileData {
                vis: vis.clone(),
                layers,
                roads: (!stand_in)
                    .then(|| decoded.layers.get("transportation_name"))
                    .flatten(),
            });
        }

        result
    }
}

/// The part of the nearest coarser tile in memory, at most
/// [`STAND_IN_DEPTH`] zooms up, that covers `key`. Never fetches.
fn stand_in(
    cache: &MapStore,
    kept: &mut lru::LruCache<TileKey, (TileKey, Arc<DecodedTile>)>,
    key: &TileKey,
) -> Option<Arc<DecodedTile>> {
    for depth in 1..=STAND_IN_DEPTH.min(key.z) {
        let up = key.ancestor(depth);
        let Some(tile) = cache.peek_tile(&up) else {
            continue;
        };
        if let Some((from, part)) = kept.get(key)
            && *from == up
        {
            return Some(part.clone());
        }
        let part = Arc::new(tile.part(depth, key.offset_in_ancestor(depth)));
        kept.put(key.clone(), (up, part.clone()));
        return Some(part);
    }
    None
}

/// Features of `layer` intersecting `[x0, y0, x1, y1]` on the north-up
/// canvas.
fn query<'a>(
    layer: &'a TileLayer,
    vis: &VisibleTile,
    [x0, y0, x1, y1]: [f64; 4],
) -> Vec<&'a Feature> {
    let scale = layer.extent as f64 / vis.size;
    let envelope = AABB::from_corners(
        [(x0 - vis.pos_x) * scale, (y0 - vis.pos_y) * scale],
        [(x1 - vis.pos_x) * scale, (y1 - vis.pos_y) * scale],
    );
    layer
        .tree
        .locate_in_envelope_intersecting(envelope)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::theme::Indexed;
    use std::sync::mpsc;

    use super::*;
    use crate::geo::LonLat;
    use crate::map::View3d;
    use crate::map::render::overlay::{Inset, Overlays, UserPolyline};
    use crate::map::styler::Schema;
    use crate::map::tile::decode;
    use crate::map::tile::disk::Builds;
    use crate::map::tile::fetch::queue::PriorityFn;
    use crate::map::tile::fetch::{TileFetchLane, TilePriority};
    use crate::map::tile::store::Weighed;
    use crate::theme::ThemeId;

    /// Drawn whole, the inset too: on a loaded machine a hurried pass runs out of time.
    fn whole(cache: MapStore, styler: Arc<Styler>, width: usize, height: usize) -> RenderPipeline {
        let mut p = RenderPipeline::new(cache, styler, "en".into(), width, height);
        p.renderer.hurry = false;
        p
    }

    struct NoopLane;
    impl TileFetchLane for NoopLane {
        fn enqueue(&self, _: &TileKey, _: TilePriority) {}
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            "noop"
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    /// A lane that delivers each tile it is asked for a moment later:
    /// the fixture for its key, an empty tile for the rest.
    struct SlowLane {
        tx: std::sync::Mutex<mpsc::Sender<(TileKey, Weighed)>>,
        busy: Arc<std::sync::atomic::AtomicUsize>,
        fixture: (TileKey, Arc<Vec<u8>>),
    }
    impl TileFetchLane for SlowLane {
        fn enqueue(&self, key: &TileKey, _: TilePriority) {
            use std::sync::atomic::Ordering;
            self.busy.fetch_add(1, Ordering::SeqCst);
            let (tx, busy) = (self.tx.lock().unwrap().clone(), self.busy.clone());
            let (key, fixture) = (key.clone(), self.fixture.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                let bytes: &[u8] = if key == fixture.0 { &fixture.1 } else { &[] };
                let _ = tx.send((key, decode::decode(bytes).into()));
                busy.fetch_sub(1, Ordering::SeqCst);
            });
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            "slow"
        }
        fn is_idle(&self) -> bool {
            self.busy.load(std::sync::atomic::Ordering::SeqCst) == 0
        }
    }

    /// A lane that holds each tile it is asked for until [`Self::release`]:
    /// the fixture for its key, an empty tile for the rest.
    #[derive(Clone)]
    struct HeldLane {
        tx: mpsc::Sender<(TileKey, Weighed)>,
        held: Arc<std::sync::Mutex<Vec<TileKey>>>,
        fixture: (TileKey, Arc<Vec<u8>>),
    }
    impl HeldLane {
        fn release(&self) {
            for key in std::mem::take(&mut *self.held.lock().unwrap()) {
                let bytes: &[u8] = if key == self.fixture.0 {
                    &self.fixture.1
                } else {
                    &[]
                };
                let _ = self.tx.send((key, decode::decode(bytes).into()));
            }
        }
    }
    impl TileFetchLane for HeldLane {
        fn enqueue(&self, key: &TileKey, _: TilePriority) {
            self.held.lock().unwrap().push(key.clone());
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            "held"
        }
        fn is_idle(&self) -> bool {
            self.held.lock().unwrap().is_empty()
        }
    }

    fn shinjuku(view3d: Option<View3d>) -> Viewport {
        Viewport {
            aspect: 1.0,
            center: LonLat {
                lon: 139.6917,
                lat: 35.6896,
            },
            zoom: 15.5,
            width: 200,
            height: 120,
            heading: 0.0,
            view3d,
            hold: None,
        }
    }

    /// Records each key sent to the lane as a refresh.
    struct RefreshLog(Arc<std::sync::Mutex<Vec<TileKey>>>);
    impl TileFetchLane for RefreshLog {
        fn enqueue(&self, _: &TileKey, _: TilePriority) {}
        fn enqueue_background(&self, key: &TileKey, p: TilePriority) {
            if p.refresh {
                self.0.lock().unwrap().push(key.clone());
            }
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            "log"
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    #[test]
    fn scenes_are_forgotten_on_leaving_3d_and_kept_through_a_new_tile_build() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        let (tx, rx) = mpsc::channel();
        let tile_dir = Builds::new(Some(std::env::temp_dir().join("ttymap-no-such-build-e")));
        let refreshed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let cache = MapStore::new(
            Box::new(RefreshLog(refreshed.clone())),
            rx,
            64,
            usize::MAX,
            Some(tile_dir.clone()),
        );
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        tx.send((key.clone(), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();

        pipeline.render(&tilted, &Default::default(), 0.0);
        assert!(pipeline.view3d.kept_scenes() > 0);

        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert_eq!(pipeline.view3d.kept_scenes(), 0, "left 3D");

        let before = pipeline
            .render(&tilted, &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();
        let kept = pipeline.view3d.kept_scenes();
        assert!(kept > 0);
        assert!(refreshed.lock().unwrap().is_empty());
        assert!(tile_dir.set(std::env::temp_dir().join("ttymap-no-such-build-f")));
        let after = pipeline
            .render(&tilted, &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();
        assert_eq!(
            pipeline.view3d.kept_scenes(),
            kept,
            "a new build keeps them"
        );
        assert!(after == before, "and draws the same until new tiles come");
        assert!(
            refreshed.lock().unwrap().contains(&key),
            "the tile drawn is fetched again"
        );

        refreshed.lock().unwrap().clear();
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(
            refreshed.lock().unwrap().contains(&key),
            "the flat map refreshes what it draws too"
        );
    }

    #[test]
    fn the_tile_a_stand_in_is_cut_from_is_refreshed() {
        let bytes = include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let parent = TileKey::new(13, 7274, 3225);
        let (tx, rx) = mpsc::channel();
        let tile_dir = Builds::new(Some(std::env::temp_dir().join("ttymap-no-such-build-m")));
        let refreshed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let cache = MapStore::new(
            Box::new(RefreshLog(refreshed.clone())),
            rx,
            64,
            usize::MAX,
            Some(tile_dir.clone()),
        );
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((parent.clone(), decode::decode(bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(
            !pipeline.stand_ins.is_empty(),
            "the view is drawn from its parent"
        );

        assert!(tile_dir.set(std::env::temp_dir().join("ttymap-no-such-build-n")));
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(refreshed.lock().unwrap().contains(&parent));
    }

    #[test]
    fn a_new_build_makes_what_is_kept_from_tiles_gone_from_memory_stale() {
        let key = TileKey::new(14, 14549, 6451);
        let (tx, rx) = mpsc::channel();
        let tile_dir = Builds::new(Some(std::env::temp_dir().join("ttymap-no-such-build-k")));
        let cache = MapStore::new(
            Box::new(NoopLane),
            rx,
            64,
            usize::MAX,
            Some(tile_dir.clone()),
        );
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        pipeline.talls.put(key.clone(), Arc::from(vec![1.0f32]));
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(tile_dir.set(std::env::temp_dir().join("ttymap-no-such-build-l")));
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(pipeline.talls.contains(&key), "kept through the new build");

        tx.send((key.clone(), decode::decode(&[]).into())).unwrap();
        pipeline.poll_tiles();
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(
            !pipeline.talls.contains(&key),
            "dropped once its new copy came"
        );
    }

    #[test]
    fn a_new_copy_with_the_same_tallest_buildings_keeps_them() {
        let bytes = include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let key = TileKey::new(14, 14549, 6451);
        let (cache, tx, root) = stale_on_disk("same-talls", &key, bytes);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        pipeline.tile_cache.load_tiles(std::slice::from_ref(&key));
        let talls: Arc<[f32]> = bare::tallest(pipeline.tile_cache.peek_tile(&key).unwrap()).into();
        pipeline.talls.put(key.clone(), talls.clone());

        tx.send((key.clone(), decode::decode(bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(Arc::ptr_eq(&talls, pipeline.talls.peek(&key).unwrap()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A cache whose disk has `key` only in an older build than the
    /// current one, and the sender of the tiles its lane brings.
    fn stale_on_disk(
        name: &str,
        key: &TileKey,
        bytes: &[u8],
    ) -> (
        MapStore,
        mpsc::Sender<(TileKey, Weighed)>,
        std::path::PathBuf,
    ) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ttymap-pipeline-{name}-{nanos}"));
        crate::map::tile::disk::write_disk(&root.join("b1"), key, bytes);
        std::fs::create_dir_all(root.join("b2")).unwrap();
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(
            Box::new(NoopLane),
            rx,
            64,
            usize::MAX,
            Some(Builds::versioned(root.clone(), Some(root.join("b2")))),
        );
        (cache, tx, root)
    }

    #[test]
    fn what_was_built_from_a_replaced_tile_is_built_again() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        // Drawn in place of the z14 tiles of the view, and named at z13.
        let key = TileKey::new(14, 14549, 6451).ancestor(1);
        let (cache, tx, root) = stale_on_disk("replaced", &key, &bytes);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        let view = |zoom| Viewport {
            zoom,
            ..shinjuku(None)
        };
        let draw = |pipeline: &mut RenderPipeline| {
            pipeline.render(&view(13.5), &Default::default(), 0.0);
            pipeline.render(&view(14.5), &Default::default(), 0.0);
        };

        draw(&mut pipeline);
        let parts: Vec<(TileKey, Arc<DecodedTile>)> = pipeline
            .stand_ins
            .iter()
            .filter(|(_, (from, _))| *from == key)
            .map(|(k, (_, part))| (k.clone(), part.clone()))
            .collect();
        assert!(!parts.is_empty(), "z14 tiles stand in from it");
        let places = pipeline.places.peek(&key).cloned().expect("its names");
        pipeline.talls.put(key.clone(), Arc::from(vec![1.0f32]));
        draw(&mut pipeline);
        assert!(Arc::ptr_eq(&places, pipeline.places.peek(&key).unwrap()));

        tx.send((key.clone(), decode::decode(&bytes).into()))
            .unwrap();
        assert!(pipeline.poll_tiles());
        draw(&mut pipeline);
        for (k, part) in &parts {
            let (_, now) = pipeline.stand_ins.peek(k).expect("cut again");
            assert!(!Arc::ptr_eq(part, now), "stand-in for {k}");
        }
        assert!(!Arc::ptr_eq(&places, pipeline.places.peek(&key).unwrap()));
        assert!(!pipeline.talls.contains(&key), "tallest buildings");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_replaced_tile_draws_as_if_it_had_come_first() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));

        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let mut fresh = whole(cache, styler.clone(), 200, 120);
        tx.send((key.clone(), DecodedTile::empty().into())).unwrap();
        fresh.poll_tiles();
        let want = fresh
            .render(&tilted, &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();

        let (cache, tx, root) = stale_on_disk("redraw", &key, &bytes);
        let mut replaced = whole(cache, styler, 200, 120);
        replaced.tile_cache.load_tiles(std::slice::from_ref(&key));
        assert!(replaced.tile_cache.peek_tile(&key).is_some());
        let old = replaced
            .render(&tilted, &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();
        assert!(old != want, "the older build's tile is drawn");
        tx.send((key.clone(), DecodedTile::empty().into())).unwrap();
        assert!(replaced.poll_tiles(), "its new copy asks for a redraw");
        let now = replaced
            .render(&tilted, &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();
        assert!(now == want, "nothing of the old copy stays drawn");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Hands out an empty copy of every tile asked for, at once, and
    /// pings the render loop as the fetch lane does.
    struct Delivering {
        tx: std::sync::Mutex<mpsc::Sender<(TileKey, Weighed)>>,
        wake: crossbeam_channel::Sender<()>,
    }
    impl Delivering {
        fn deliver(&self, key: &TileKey) {
            let _ = self
                .tx
                .lock()
                .unwrap()
                .send((key.clone(), DecodedTile::empty().into()));
            let _ = self.wake.try_send(());
        }
    }
    impl TileFetchLane for Delivering {
        fn enqueue(&self, key: &TileKey, _: TilePriority) {
            self.deliver(key);
        }
        fn enqueue_background(&self, key: &TileKey, _: TilePriority) {
            self.deliver(key);
        }
        fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
        fn attribution(&self) -> &str {
            ""
        }
        fn is_idle(&self) -> bool {
            true
        }
    }

    /// Runs `pipeline` as the render thread does with no input: a
    /// frame each time a wake brings something to draw, until wakes
    /// stop. Returns the frames drawn and the last one.
    fn draw_on_wakes(
        pipeline: &mut RenderPipeline,
        wake: &crossbeam_channel::Receiver<()>,
        vp: &Viewport,
        overlays: &Overlays,
        mut last: String,
    ) -> (usize, String) {
        let mut draws = 0;
        while wake.recv_timeout(Duration::from_millis(300)).is_ok() {
            if pipeline.poll_tiles() {
                last = frame_and_inset(pipeline.render(vp, overlays, 0.0).expect("frame"));
                draws += 1;
            }
        }
        (draws, last)
    }

    fn frame_and_inset(frame: MapFrame) -> String {
        let inset = frame.inset.as_ref().expect("inset").to_ansi();
        frame.to_ansi() + &inset
    }

    /// A still view, flat or 3D, and its minimap follow a new build
    /// with no input: they end as if drawn from the new copies alone,
    /// and then the render loop is quiet.
    #[test]
    fn a_still_view_follows_a_new_build_on_its_own() {
        let bytes = include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let inset_key = TileKey::new(11, 1818, 806);
        for vp in [shinjuku(None), tilted] {
            let overlays = Overlays {
                inset: Some(Inset {
                    center: vp.center,
                    zoom: 11.5,
                    heading: 0.0,
                    cols: 40,
                    rows: 15,
                }),
                ..Default::default()
            };
            let start = |disk: Option<Builds>| {
                let (tx, rx) = mpsc::channel();
                let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
                let lane = Delivering {
                    tx: std::sync::Mutex::new(tx),
                    wake: wake_tx.clone(),
                };
                let cache =
                    MapStore::new(Box::new(lane), rx, 4096, usize::MAX, disk).with_wake(wake_tx);
                let mut pipeline = whole(cache, styler.clone(), 200, 120);
                let first = frame_and_inset(pipeline.render(&vp, &overlays, 0.0).expect("frame"));
                let (_, last) = draw_on_wakes(&mut pipeline, &wake_rx, &vp, &overlays, first);
                (pipeline, wake_rx, last)
            };
            let (_, _, want) = start(None);

            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!("ttymap-pipeline-still-{nanos}"));
            for k in [&key, &inset_key] {
                crate::map::tile::disk::write_disk(&root.join("b1"), k, bytes);
            }
            let dir = Builds::versioned(root.clone(), Some(root.join("b1")));
            let (mut pipeline, wake, old) = start(Some(dir.clone()));
            assert!(old != want, "{:?}: the old copy is drawn", vp.view3d);

            assert!(dir.set(root.join("b2")));
            let (draws, now) = draw_on_wakes(&mut pipeline, &wake, &vp, &overlays, old);
            let _ = std::fs::remove_dir_all(&root);
            assert!(draws > 0, "{:?}: the new build woke it", vp.view3d);
            assert!(
                now == want,
                "{:?}: nothing of the old copy stays",
                vp.view3d
            );
            assert!(!pipeline.poll_tiles(), "{:?}: and it is quiet", vp.view3d);
            assert!(
                pipeline.tile_cache.is_fetch_idle(),
                "{:?}: refreshes leave the fetch idle",
                vp.view3d
            );
        }
    }

    #[test]
    fn gaps_list_the_tiles_a_frame_was_drawn_without() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        for vp in [shinjuku(None), tilted] {
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);

            let frame = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            assert!(pipeline.gaps().tiles.contains(&key), "{:?}", vp.view3d);
            assert!(pipeline.gaps().terrain.is_empty());
            assert_eq!(frame.missing, pipeline.gaps().count());

            tx.send((key.clone(), decode::decode(&bytes).into()))
                .unwrap();
            pipeline.poll_tiles();
            let frame = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            assert!(!pipeline.gaps().tiles.contains(&key), "{:?}", vp.view3d);
            assert_eq!(frame.missing, pipeline.gaps().count());
        }
    }

    /// A tile not in yet is drawn from a coarser tile in memory, still
    /// counted as missing, until it comes.
    #[test]
    fn a_tile_not_in_is_drawn_from_a_coarser_one_until_it_comes() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let at = |view3d| Viewport {
            zoom: 14.5,
            ..shinjuku(view3d)
        };
        let tilted = Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        });
        for vp in [at(None), at(tilted)] {
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut pipeline = whole(cache, styler, 200, 120);
            let blank = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            let wanted = pipeline.gaps().tiles.clone();
            assert!(wanted.iter().all(|k| k.z == 14), "{wanted:?}");

            tx.send((TileKey::new(13, 7274, 3225), decode::decode(&bytes).into()))
                .unwrap();
            pipeline.poll_tiles();
            let stood = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            assert_eq!(pipeline.gaps().tiles, wanted, "{:?}", vp.view3d);
            assert_eq!(stood.missing, blank.missing);
            let look =
                |f: &MapFrame| -> Vec<_> { f.cells.iter().map(|c| (c.ch, c.fg, c.bg)).collect() };
            assert_ne!(look(&stood), look(&blank), "{:?}", vp.view3d);
            assert!(stood.labels.is_empty(), "{:?}", stood.labels);
            assert!(!pipeline.stand_ins.is_empty());

            for k in &wanted {
                tx.send((k.clone(), decode::decode(&[]).into())).unwrap();
            }
            pipeline.tile_cache.poll_all();
            let came = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            assert_eq!(came.missing, 0);
            assert_eq!(look(&came), look(&blank), "{:?}", vp.view3d);
            assert_eq!(pipeline.stand_ins.len(), 0, "{:?}", vp.view3d);
        }
    }

    /// A pipeline whose disk cache holds the Shinjuku fixture, its
    /// other tiles coming from `lane`, and the cache's directory.
    fn shinjuku_on_disk(
        name: &str,
        lane: Box<dyn TileFetchLane>,
        rx: mpsc::Receiver<(TileKey, Weighed)>,
    ) -> (RenderPipeline, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ttymap-{name}-{}", std::process::id()));
        crate::map::tile::disk::write_disk(
            &dir,
            &TileKey::new(14, 14549, 6451),
            include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf"),
        );
        let cache = MapStore::new(
            lane,
            rx,
            4096,
            usize::MAX,
            Some(Builds::new(Some(dir.clone()))),
        );
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        (
            RenderPipeline::new(cache, styler, "en".into(), 200, 120),
            dir,
        )
    }

    /// A near tile on disk is read off the render thread: the frame is
    /// drawn without it, and the next one, once it is in, with it.
    #[test]
    fn a_near_tile_on_disk_does_not_hold_up_the_frame() {
        let key = TileKey::new(14, 14549, 6451);
        let (_tx, rx) = mpsc::channel();
        let (mut pipeline, dir) = shinjuku_on_disk("near-disk", Box::new(NoopLane), rx);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));

        let frame = pipeline.render(&tilted, &Default::default(), 0.0).unwrap();
        assert!(pipeline.gaps().tiles.contains(&key));
        assert_eq!(frame.missing, pipeline.gaps().count());
        assert_eq!(pipeline.view3d.kept_scenes(), 0);

        let deadline = Instant::now() + Duration::from_secs(20);
        while !pipeline.poll_tiles() {
            assert!(Instant::now() < deadline, "never read");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&dir);
        let frame = pipeline.render(&tilted, &Default::default(), 0.0).unwrap();
        assert!(pipeline.view3d.kept_scenes() > 0);
        assert!(
            !pipeline.gaps().tiles.contains(&key),
            "{:?}",
            pipeline.gaps().tiles
        );
        assert_eq!(frame.missing, pipeline.gaps().count());
    }

    /// The frame's buildings answer where they stand, as they cross to
    /// the parent: whole the first time, from what it kept after.
    #[test]
    fn a_frame_tells_its_buildings_once_across_the_pipe() {
        use crate::ipc::{EngineEvent, Fill, Trim};
        use crate::map::render::view3d::Lens;
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);
        let vp = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        pipeline.render(&vp, &Default::default(), 0.0);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        // The Tokyo Metropolitan Government Building's north tower, a
        // street west of it, and a tile not loaded.
        let tower = LonLat {
            lon: 139.69164,
            lat: 35.68978,
        };
        let street = LonLat {
            lon: 139.6890,
            lat: 35.6898,
        };
        let away = LonLat {
            lon: 139.75,
            lat: 35.69,
        };
        let (mut trim, mut fill) = (Trim::default(), Fill::default());
        let mut sizes = Vec::new();
        for _ in 0..2 {
            let mut frame = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            trim.frame(&mut frame);
            let wire = postcard::to_allocvec(&EngineEvent::FrameReady(Box::new(frame), 0)).unwrap();
            sizes.push(wire.len());
            let EngineEvent::FrameReady(frame, _) =
                fill.event(postcard::from_bytes(&wire).unwrap())
            else {
                panic!("a frame")
            };
            let relief = frame.relief.expect("relief");
            let lens = Lens::new(vp.center, vp.zoom, vp.view3d.unwrap(), relief);
            let top = lens.world().roof(tower).flatten().expect("a roof");
            assert!((200.0..260.0).contains(&top), "{top}");
            assert_eq!(lens.world().roof(street), Some(None), "open");
            assert_eq!(lens.world().roof(away), None, "not loaded");
            let wall = lens
                .world()
                .wall(street, 100.0, 90.0, 1000.0, 30.0)
                .flatten()
                .expect("in the way");
            assert!((50.0..200.0).contains(&wall.distance), "{wall:?}");
            assert!(
                (200.0..300.0).contains(&wall.facing),
                "faces west: {wall:?}"
            );
            assert_eq!(
                lens.world().wall(street, 300.0, 90.0, 1000.0, 30.0),
                Some(None),
                "over it"
            );
        }
        assert!(sizes[0] > sizes[1] + 100_000, "{sizes:?}");
    }

    /// Every name the frame lists is written in its cells where it says
    /// (cut at the right edge), and lies by the fixture's tile.
    #[test]
    fn a_frame_lists_the_names_written_into_it() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        // The tile and its neighbours, where its buffered edges reach.
        let tile = |x: f64, y: f64| crate::geo::tile2ll(x, y, 14);
        let (nw, se) = (tile(14548.0, 6450.0), tile(14551.0, 6453.0));
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        for vp in [shinjuku(None), tilted] {
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut pipeline = whole(cache, styler, 200, 120);
            pipeline.render(&vp, &Default::default(), 0.0);
            tx.send((key.clone(), decode::decode(&bytes).into()))
                .unwrap();
            pipeline.poll_tiles();
            let frame = pipeline.render(&vp, &Default::default(), 0.0).unwrap();

            assert!(
                frame.labels.len() > 3,
                "{:?}: {:?}",
                vp.view3d,
                frame.labels
            );
            for l in &frame.labels {
                let row = usize::from(l.row) * usize::from(frame.cols);
                let end = row + usize::from(frame.cols);
                let mut written = String::new();
                let mut i = row + usize::from(l.col);
                for ch in l.text.chars() {
                    if i >= end {
                        break;
                    }
                    written.push(frame.cells[i].ch);
                    i += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                }
                assert!(
                    l.text.starts_with(&written),
                    "{:?}: {l:?} {written:?}",
                    vp.view3d
                );
                assert!(!written.is_empty());
                assert!((nw.lon..=se.lon).contains(&l.ll.lon), "{l:?}");
                assert!((se.lat..=nw.lat).contains(&l.ll.lat), "{l:?}");
            }
        }
    }

    /// The flat map draws plugin lines as before: altitudes and marks,
    /// which only the 3D view draws, change nothing.
    #[test]
    fn the_flat_map_ignores_altitude_and_marks() {
        use crate::map::render::overlay::{Overlays, UserMark, UserPolyline};

        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        let vp = shinjuku(None);
        let line = |alts: Vec<f32>| UserPolyline {
            coords: vec![
                vp.center,
                LonLat {
                    lon: vp.center.lon + 0.003,
                    lat: vp.center.lat + 0.002,
                },
            ],
            color: Indexed(201),
            alts,
            halo: true,
        };
        let plain = Overlays {
            inset: None,
            lines: vec![line(Vec::new())],
            marks: Vec::new(),
        };
        let raised = Overlays {
            inset: None,
            lines: vec![line(vec![0.0, 3000.0])],
            marks: vec![UserMark {
                at: vp.center,
                alt: 100.0,
                sea: false,
                text: "X".into(),
                color: Indexed(201),
                skip: 0,
            }],
        };
        let a = pipeline.render(&vp, &plain, 0.0).expect("frame").to_ansi();
        let b = pipeline.render(&vp, &raised, 0.0).expect("frame").to_ansi();
        assert!(a.contains("38;5;201m"));
        assert_eq!(a, b);
    }

    #[test]
    fn kept_objects_draw_in_3d_until_removed_and_not_on_the_flat_map() {
        use crate::map::render::objects::{Model, Object, ObjectOp, Pose};

        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        let tilted = shinjuku(Some(View3d {
            heading: 0.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        let frame = |pipeline: &mut RenderPipeline, vp: &Viewport| {
            pipeline
                .render(vp, &Default::default(), 0.0)
                .expect("frame")
                .to_ansi()
        };
        let none = frame(&mut pipeline, &tilted);
        let flat = frame(&mut pipeline, &shinjuku(None));
        let pose = Pose {
            at: tilted.center,
            alt: 60.0,
            sea: false,
            heading: 30.0,
            pitch: 0.0,
            roll: 0.0,
        };
        pipeline.apply_object(ObjectOp::Put {
            id: 1,
            object: Object::Model(Model {
                pose,
                segments: Arc::from([[-40.0, 0.0, 0.0, 40.0, 0.0, 0.0]]),
                scale: 1.0,
                color: Indexed(201),
                faces: std::sync::Arc::from([]),
                face_colors: std::sync::Arc::from([]),
                unlit: false,
                shadow: false,
            }),
        });
        let one = frame(&mut pipeline, &tilted);
        assert!(one.contains("38;5;201m"));
        assert_eq!(frame(&mut pipeline, &shinjuku(None)), flat);

        pipeline.apply_object(ObjectOp::Move {
            id: 1,
            pose: Pose {
                heading: 120.0,
                ..pose
            },
        });
        let turned = frame(&mut pipeline, &tilted);
        assert!(turned.contains("38;5;201m"));
        assert_ne!(turned, one);

        pipeline.apply_object(ObjectOp::Remove { id: 1 });
        assert_eq!(frame(&mut pipeline, &tilted), none);
    }

    #[test]
    fn kept_marks_draw_in_3d_under_the_frames_marks_until_removed() {
        use crate::map::render::objects::{Object, ObjectOp};
        use crate::map::render::overlay::{Overlays, UserMark};

        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        let tilted = shinjuku(Some(View3d {
            heading: 0.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        let mark = |text: &str, color| UserMark {
            at: tilted.center,
            alt: 0.0,
            sea: false,
            text: text.into(),
            color,
            skip: 0,
        };
        let cell = |pipeline: &mut RenderPipeline, overlays: &Overlays| {
            let f = pipeline.render(&tilted, overlays, 0.0).expect("frame");
            f.cells
                .iter()
                .find(|c| c.ch == 'K' || c.ch == 'F')
                .map(|c| (c.ch, c.fg))
        };
        let none = Overlays::default();
        assert_eq!(cell(&mut pipeline, &none), None);
        pipeline.apply_object(ObjectOp::Put {
            id: 1,
            object: Object::Marks(Arc::from([mark("K", Indexed(201))])),
        });
        assert_eq!(cell(&mut pipeline, &none), Some(('K', Indexed(201))));
        assert_eq!(
            cell(&mut pipeline, &none),
            Some(('K', Indexed(201))),
            "kept"
        );
        let frame_mark = Overlays {
            marks: vec![mark("F", Indexed(202))],
            ..Overlays::default()
        };
        assert_eq!(
            cell(&mut pipeline, &frame_mark),
            Some(('F', Indexed(202))),
            "a mark drawn this frame covers a kept one"
        );
        pipeline.apply_object(ObjectOp::Remove { id: 1 });
        assert_eq!(cell(&mut pipeline, &none), None);
    }

    /// Facing north after whole turns draws the golden frame. A half
    /// turn draws the same ground upside down: about as many dots, in
    /// other cells.
    #[test]
    fn the_flat_map_turns_about_its_center() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        let at = |pipeline: &mut RenderPipeline, heading: f64| {
            let vp = Viewport {
                heading,
                ..shinjuku(None)
            };
            pipeline
                .render(&vp, &Default::default(), 0.0)
                .expect("frame")
        };
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/shinjuku-flat.txt"
        );
        let want = std::fs::read_to_string(path).expect("golden");
        for heading in [360.0, -720.0] {
            let f = at(&mut pipeline, heading);
            assert!(f.to_ansi() == want, "{heading}");
            assert_eq!(f.heading, heading);
        }

        pipeline.set_labels_visible(false);
        let dots = |f: &MapFrame| -> u32 {
            f.cells
                .iter()
                .filter(|c| ('\u{2800}'..='\u{28ff}').contains(&c.ch))
                .map(|c| (c.ch as u32 - 0x2800).count_ones())
                .sum()
        };
        let north = at(&mut pipeline, 0.0);
        let south = at(&mut pipeline, 180.0);
        let (n, s) = (dots(&north), dots(&south));
        assert!(n > 1000, "{n}");
        assert!((f64::from(s) / f64::from(n) - 1.0).abs() < 0.05, "{n} {s}");
        assert!(north.to_ansi() != south.to_ansi());
        assert_eq!(south.heading, 180.0);
    }

    /// The flat map is drawn as the golden frame says, also after a 3D
    /// frame asked for the low-zoom tiles of its far ground.
    #[test]
    fn the_flat_map_stays_as_it_was() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let (tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = whole(cache, styler, 200, 120);
        tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        let flat = pipeline
            .render(&shinjuku(None), &Default::default(), 0.0)
            .expect("frame")
            .to_ansi();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/shinjuku-flat.txt"
        );
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(path, &flat).expect("write golden");
        }
        let want = std::fs::read_to_string(path).expect("golden; run with UPDATE_GOLDEN=1");
        assert!(flat == want, "{path} differs");

        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 80.0,
            alt: None,
            ..View3d::default()
        }));
        pipeline.render(&tilted, &Default::default(), 0.0);
        tx.send((TileKey::new(12, 3637, 1612), decode::decode(&bytes).into()))
            .unwrap();
        pipeline.poll_tiles();
        pipeline.render(&tilted, &Default::default(), 0.0);
        let again = pipeline.render(&shinjuku(None), &Default::default(), 0.0);
        assert!(again.expect("frame").to_ansi() == want);
    }

    /// A flat map and its inset drawn over the maps they keep are the ones
    /// drawn afresh, whatever changes; a map is kept from a change's third frame.
    #[test]
    fn a_kept_flat_map_draws_as_a_fresh_one_whatever_changes() {
        type Tx = mpsc::Sender<(TileKey, Weighed)>;
        type Change = fn(&mut RenderPipeline, &Tx, &mut Viewport, &mut Inset);
        let start = || {
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            (whole(cache, styler, 200, 120), tx)
        };
        let (mut kept, kept_tx) = start();
        let (mut fresh, fresh_tx) = start();
        let mut vp = shinjuku(None);
        let mut inset = Inset {
            center: vp.center,
            zoom: 13.0,
            heading: 0.0,
            cols: 40,
            rows: 15,
        };
        let coarse = |_: &mut RenderPipeline, tx: &Tx, _: &mut Viewport, _: &mut Inset| {
            let tile = decode::decode(include_bytes!(
                "../../../tests/fixtures/shinjuku-14-14549-6451.pbf"
            ));
            tx.send((TileKey::new(13, 7274, 3225), tile.into()))
                .unwrap();
        };
        let own = |_: &mut RenderPipeline, tx: &Tx, _: &mut Viewport, _: &mut Inset| {
            let tile = decode::decode(include_bytes!(
                "../../../tests/fixtures/shinjuku-14-14549-6451.pbf"
            ));
            tx.send((TileKey::new(14, 14549, 6451), tile.into()))
                .unwrap();
        };
        let replaced = |_: &mut RenderPipeline, tx: &Tx, _: &mut Viewport, _: &mut Inset| {
            let tile = decode::decode(&[]);
            tx.send((TileKey::new(14, 14549, 6451), tile.into()))
                .unwrap();
        };
        // Each change, and whether it changes the map and the inset.
        let steps: [(&str, Change, bool, bool); 14] = [
            ("nothing but the lines", |_, _, _, _| {}, true, true),
            ("a coarser tile comes", coarse, true, true),
            ("the tile comes", own, true, true),
            ("the tile is replaced", replaced, true, true),
            ("the tile again", own, true, true),
            ("zoom", |_, _, v, _| v.zoom = 15.2, true, false),
            ("center", |_, _, v, _| v.center.lon += 0.002, true, false),
            ("heading", |_, _, v, _| v.heading = 30.0, true, false),
            ("aspect", |_, _, v, _| v.aspect = 1.3, true, true),
            (
                "size",
                |p, _, v, _| {
                    (v.width, v.height) = (160, 100);
                    p.resize(160, 100);
                },
                true,
                false,
            ),
            (
                "style",
                |p, _, _, _| {
                    p.set_styler(Arc::new(Styler::new(ThemeId::Bright, Schema::OpenMapTiles)))
                },
                true,
                true,
            ),
            (
                "labels",
                |p, _, _, _| p.set_labels_visible(false),
                true,
                false,
            ),
            (
                "a layer",
                |p, _, _, _| p.set_layer_visible("water", false),
                true,
                false,
            ),
            (
                "the inset",
                |_, _, _, i| {
                    i.heading = 45.0;
                    i.center.lat += 0.01;
                    i.zoom = 12.0;
                },
                false,
                true,
            ),
        ];
        let mut t = 0.0;
        for (name, change, map, minimap) in steps {
            let (mut v, mut i) = (vp, inset);
            change(&mut fresh, &fresh_tx, &mut v, &mut i);
            change(&mut kept, &kept_tx, &mut vp, &mut inset);
            fresh.poll_tiles();
            kept.poll_tiles();
            for n in 0..3 {
                t += 0.0004;
                let overlays = Overlays {
                    lines: vec![UserPolyline {
                        coords: vec![
                            LonLat {
                                lon: vp.center.lon - 0.003 + t,
                                lat: vp.center.lat,
                            },
                            LonLat {
                                lon: vp.center.lon + t,
                                lat: vp.center.lat + 0.001,
                            },
                        ],
                        color: Indexed(9),
                        alts: Vec::new(),
                        halo: n % 2 == 0,
                    }],
                    inset: Some(inset),
                    ..Default::default()
                };
                fresh.renderer.forget();
                if let Some(r) = &mut fresh.inset {
                    r.forget();
                }
                let want = fresh.render(&vp, &overlays, 0.0).expect("frame");
                let got = kept.render(&vp, &overlays, 0.0).expect("frame");
                assert!(
                    frame_and_inset(got.clone()) == frame_and_inset(want.clone()),
                    "{name}, frame {n}"
                );
                assert_eq!(got.labels, want.labels, "{name}, frame {n}");
                let used = |r: &Renderer| r.repaints() > 0;
                let inset_used = kept.inset.as_ref().is_some_and(used);
                assert_eq!(used(&kept.renderer), !map || n == 2, "{name}, frame {n}");
                assert_eq!(inset_used, !minimap || n == 2, "{name}, frame {n}: inset");
            }
        }
    }

    /// The inset is the flat map drawn at its center, zoom and heading,
    /// with its few layers, its water shaded and no railways.
    #[test]
    fn the_inset_is_the_flat_map_of_its_layers() {
        use crate::theme::Color;
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let pipeline = |w: usize, h: usize| {
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(Box::new(NoopLane), rx, 64, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut p = whole(cache, styler, w, h);
            tx.send((TileKey::new(14, 14549, 6451), decode::decode(&bytes).into()))
                .unwrap();
            p.poll_tiles();
            p
        };
        let inset = Inset {
            center: shinjuku(None).center,
            zoom: 14.5,
            heading: 30.0,
            cols: 40,
            rows: 15,
        };
        let overlays = Overlays {
            inset: Some(inset),
            ..Default::default()
        };
        let got = pipeline(200, 120)
            .render(&shinjuku(None), &overlays, 0.0)
            .and_then(|f| f.inset)
            .expect("inset");
        assert_eq!((got.cols, got.rows), (40, 15));
        assert_eq!((got.zoom, got.heading), (14.5, 30.0));

        let flat = |without: &'static [&'static str]| {
            let mut p = pipeline(80, 60);
            p.renderer.set_labels_visible(false);
            p.renderer.set_only_layers(INSET_LAYERS, without);
            p.renderer.set_shade_fills(true);
            let vp = Viewport {
                aspect: 1.0,
                center: inset.center,
                zoom: inset.zoom,
                width: 80,
                height: 60,
                heading: inset.heading,
                view3d: None,
                hold: None,
            };
            p.render(&vp, &Overlays::default(), 0.0).expect("frame")
        };
        assert!(got.to_ansi() == flat(INSET_WITHOUT).to_ansi());
        assert!(
            got.to_ansi() != flat(&[]).to_ansi(),
            "the railways are left out"
        );
        assert!(
            got.cells.iter().any(|c| c.bg != Color::NONE),
            "water is shaded"
        );
    }

    #[test]
    fn a_waiting_draw_has_every_tile_its_view_needs() {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        for vp in [shinjuku(None), tilted] {
            let (tx, rx) = mpsc::channel();
            let lane = HeldLane {
                tx,
                held: Default::default(),
                fixture: (key.clone(), Arc::new(bytes.clone())),
            };
            let cache = MapStore::new(Box::new(lane.clone()), rx, 4096, usize::MAX, None);
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);

            let hurried = pipeline.render(&vp, &Default::default(), 0.0).unwrap();
            assert!(hurried.missing > 0, "{:?}", vp.view3d);

            let mut waits = 0;
            let (frame, timed_out) = pipeline.render_waiting(
                &vp,
                &Default::default(),
                0.0,
                Duration::from_secs(20),
                |_| {
                    waits += 1;
                    lane.release();
                },
            );
            let frame = frame.unwrap();
            assert!(!timed_out, "{:?}", vp.view3d);
            assert!(waits > 0);
            assert_eq!(frame.missing, 0, "{:?}: {:?}", vp.view3d, pipeline.gaps());
            assert!(pipeline.renderer.hurry, "hurries again after");
            assert_ne!(frame.to_ansi(), hurried.to_ansi());
        }
    }

    #[test]
    fn a_waiting_draw_has_the_tiles_it_reads_from_disk() {
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        for vp in [shinjuku(None), tilted] {
            let (tx, rx) = mpsc::channel();
            // Fetched tiles come empty: the fixture is only on disk.
            let lane = SlowLane {
                tx: std::sync::Mutex::new(tx),
                busy: Default::default(),
                fixture: (TileKey::new(0, 0, 0), Arc::new(Vec::new())),
            };
            let (mut pipeline, dir) = shinjuku_on_disk("wait-disk", Box::new(lane), rx);
            let (frame, timed_out) = pipeline.render_waiting(
                &vp,
                &Default::default(),
                0.0,
                Duration::from_secs(20),
                std::thread::sleep,
            );
            let _ = std::fs::remove_dir_all(&dir);
            assert!(!timed_out, "{:?}", vp.view3d);
            assert_eq!(
                frame.unwrap().missing,
                0,
                "{:?}: {:?}",
                vp.view3d,
                pipeline.gaps()
            );
            assert!(
                !pipeline
                    .tile_cache
                    .peek_tile(&key)
                    .unwrap()
                    .layers
                    .is_empty(),
                "{:?}",
                vp.view3d
            );
        }
    }

    /// A tile only an older build has on disk counts as there: a
    /// waiting draw draws it and does not wait for its refresh.
    #[test]
    fn a_waiting_draw_does_not_wait_for_a_refresh() {
        /// Delivers what a frame waits for at once, empty; never what
        /// nobody waits for.
        struct NoRefresh(std::sync::Mutex<mpsc::Sender<(TileKey, Weighed)>>);
        impl TileFetchLane for NoRefresh {
            fn enqueue(&self, key: &TileKey, _: TilePriority) {
                let _ = self
                    .0
                    .lock()
                    .unwrap()
                    .send((key.clone(), decode::decode(&[]).into()));
            }
            fn enqueue_background(&self, _: &TileKey, _: TilePriority) {}
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                ""
            }
            fn is_idle(&self) -> bool {
                true
            }
        }
        let bytes = include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf");
        let key = TileKey::new(14, 14549, 6451);
        let tilted = shinjuku(Some(View3d {
            heading: 30.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        }));
        for vp in [shinjuku(None), tilted] {
            let (_, _, root) = stale_on_disk("wait-stale", &key, bytes);
            let (tx, rx) = mpsc::channel();
            let cache = MapStore::new(
                Box::new(NoRefresh(std::sync::Mutex::new(tx))),
                rx,
                4096,
                usize::MAX,
                Some(Builds::versioned(root.clone(), Some(root.join("b2")))),
            );
            let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
            let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);
            let (frame, timed_out) = pipeline.render_waiting(
                &vp,
                &Default::default(),
                0.0,
                Duration::from_secs(20),
                std::thread::sleep,
            );
            let _ = std::fs::remove_dir_all(&root);
            assert!(!timed_out, "{:?}", vp.view3d);
            assert_eq!(frame.unwrap().missing, 0, "{:?}", vp.view3d);
            assert!(
                pipeline
                    .tile_cache
                    .peek_tile(&key)
                    .is_some_and(|t| !t.layers.is_empty()),
                "{:?}: drawn from the older build",
                vp.view3d
            );
        }
    }

    #[test]
    fn a_waiting_draw_gives_up_at_its_limit() {
        /// A lane whose fetches never end.
        struct StuckLane;
        impl TileFetchLane for StuckLane {
            fn enqueue(&self, _: &TileKey, _: TilePriority) {}
            fn update_view(&self, _: &dyn PriorityFn<TileKey, TilePriority>) {}
            fn attribution(&self) -> &str {
                "stuck"
            }
            fn is_idle(&self) -> bool {
                false
            }
        }
        let (_tx, rx) = mpsc::channel();
        let cache = MapStore::new(Box::new(StuckLane), rx, 64, usize::MAX, None);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);
        let (frame, timed_out) = pipeline.render_waiting(
            &shinjuku(None),
            &Default::default(),
            0.0,
            Duration::from_millis(100),
            std::thread::sleep,
        );
        assert!(timed_out);
        assert!(frame.unwrap().missing > 0, "drawn all the same");
    }

    #[test]
    fn a_waiting_draw_does_not_wait_for_an_earlier_views_tiles() {
        use crate::map::tile::fetch::{FetchError, FetchLane, TileFetcher};
        /// Serves Shinjuku's tile, and any other empty; a tile west of
        /// 140°E hangs until the test ends.
        struct HangsWest(std::sync::Mutex<mpsc::Receiver<()>>);
        impl TileFetcher for HangsWest {
            type Tile = Weighed;
            fn fetch(&self, key: &TileKey) -> Result<Weighed, FetchError> {
                if key.x < 14400 {
                    let _ = self.0.lock().unwrap().recv();
                    return Err(FetchError::Failed("hung".into()));
                }
                let bytes: &[u8] = if *key == TileKey::new(14, 14549, 6451) {
                    include_bytes!("../../../tests/fixtures/shinjuku-14-14549-6451.pbf")
                } else {
                    &[]
                };
                Ok(decode::decode(bytes).into())
            }
            fn attribution(&self) -> &str {
                ""
            }
        }
        let (release, hang) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let lane = FetchLane::new(HangsWest(std::sync::Mutex::new(hang)), 16, tx, None);
        let undelivered = lane.undelivered();
        let cache =
            MapStore::new(Box::new(lane), rx, 4096, usize::MAX, None).with_undelivered(undelivered);
        let styler = Arc::new(Styler::new(ThemeId::Dark, Schema::OpenMapTiles));
        let mut pipeline = RenderPipeline::new(cache, styler, "en".into(), 200, 120);
        let mut osaka = shinjuku(None);
        osaka.center = LonLat {
            lon: 135.5,
            lat: 34.7,
        };
        pipeline.render(&osaka, &Default::default(), 0.0);

        let (frame, timed_out) = pipeline.render_waiting(
            &shinjuku(None),
            &Default::default(),
            0.0,
            Duration::from_secs(5),
            std::thread::sleep,
        );
        drop(release);
        assert!(!timed_out);
        assert_eq!(frame.unwrap().missing, 0, "{:?}", pipeline.gaps());
    }
}
