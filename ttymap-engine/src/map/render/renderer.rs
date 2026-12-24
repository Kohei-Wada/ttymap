//! Renderer — transforms tile features into pixel output.
//!
//! Features arrive from `tile/` as raw MVT data (layer name + properties +
//! geometry). The renderer resolves each feature against the current `Styler`
//! to decide color / min-max zoom / whether it's a Symbol, and extracts label
//! text using the configured `language`. Keeping this at render time (rather
//! than baking it into `Feature` at decode time) means the tile cache does not
//! need to be flushed when the palette or style preset changes.

use crate::theme::Color;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{debug, trace};
use unicode_width::UnicodeWidthStr;

use super::braille::BrailleBuffer;
use super::canvas::{Canvas, clip_bounds};
use super::frame::{FrameLabel, MapFrame};
use super::geom::sutherland_hodgman_into;
use super::label::LabelBuffer;
use super::overlay::{UserPolyline, project_polyline_continuous, split_antimeridian, world_shifts};
use super::picture::Picture;
use super::polygon::classify_polygon_groups;
use super::project::scale_ring_into;
use super::roadname::{self, Cells, Line};
use super::view::VisibleTile;
use crate::geo::{LonLat, ScreenTurn};
use crate::map::styler::{RuleId, StyleRule, StyleType, Styler};
use crate::map::tile::TileKey;
use crate::map::tile::decode::{DecodedTile, Feature, TileLayer, TilePoint};
use crate::map::tile::property::{PropertyValue, Props, extract_kind, extract_label, extract_sort};

/// Pre-collected tile data ready for rendering, borrowing the features
/// from the tiles they belong to.
#[derive(Clone)]
pub struct TileData<'a> {
    pub vis: VisibleTile,
    pub layers: Vec<LayerData<'a>>,
    /// The tile's whole `transportation_name` layer, to guess a house
    /// number's street from.
    pub roads: Option<&'a TileLayer>,
}

/// One layer's worth of features plus the MVT `extent` reported by that
/// layer. Extent is per-layer (not a tile-wide constant) and varies
/// across tile servers — 4096 is common, but 2048 / 8192 are valid
/// MVT too. The draw path needs it to compute the
/// tile-coord → screen-pixel scale.
#[derive(Clone)]
pub struct LayerData<'a> {
    pub name: String,
    pub extent: u32,
    pub features: Vec<&'a Feature>,
    /// Each feature's rule, resolved against the renderer's styler
    /// ahead of time; `None` resolves them while drawing.
    pub rules: Option<Vec<Option<RuleId>>>,
}

/// Scratch buffers reused across `collect_non_symbol` calls, so a
/// fill's rings cost no allocation once warm.
///
/// - `rings` is a pool of inner Vecs for the fill path; each feature
///   may contain multiple rings and we reuse slots across features.
/// - `sh_a` / `sh_b` are the Sutherland–Hodgman ping-pong buffers.
#[derive(Default)]
struct Scratches {
    rings: Vec<Vec<(i32, i32)>>,
    sh_a: Vec<(i32, i32)>,
    sh_b: Vec<(i32, i32)>,
}

/// Per-call context bundling everything `collect_non_symbol` needs
/// to mutate (`picture`, `scratches`) and the viewport dimensions it
/// reads. Constructed fresh per feature so the borrow only covers one
/// call and doesn't fight the `&self.styler` borrow held by the
/// enclosing rule loop.
struct DrawCtx<'a> {
    picture: &'a mut Picture,
    scratches: &'a mut Scratches,
    width: usize,
    height: usize,
    turn: Option<&'a ScreenTurn>,
}

/// Time budget for one `draw`. Every pass stops early once it has
/// passed so a pathological tile or overlay can't starve the next frame.
const RENDER_BUDGET: Duration = Duration::from_millis(100);

/// Features drawn between two looks at the clock.
const DEADLINE_STRIDE: usize = 64;

/// A debug build draws afresh one in this many maps drawn from a kept one.
const CHECK_EVERY: u32 = 16;

#[derive(Clone, Copy)]
struct Deadline(Option<Instant>);

impl Deadline {
    fn after(budget: Duration) -> Self {
        Self(Some(Instant::now() + budget))
    }

    fn passed(self) -> bool {
        self.0.is_some_and(|d| Instant::now() > d)
    }
}

/// Draws a frame in two steps: `draw` collects the frame's shapes into
/// `picture` (styling, projection, clipping, label placement), then
/// `canvas` packs them into braille cells.
pub struct Renderer {
    picture: Picture,
    labels: LabelBuffer,
    cells: Cells,
    canvas: Canvas,
    styler: Arc<Styler>,
    language: String,
    width: usize,
    height: usize,
    scratches: Scratches,
    /// Toggle for tile-rendered text labels (place names, road
    /// names, etc.). When false the `draw` symbol pass is
    /// suppressed; geometry features keep rendering. Plugins flip
    /// it through `EngineCommand::SetLabelsVisible`. Default
    /// `true`.
    labels_visible: bool,
    /// Source-layer names suppressed during the per-feature loop.
    /// Checked once per `LayerData` at the outermost per-tile loop
    /// so the inner feature loop never runs for hidden layers.
    /// Plugins flip entries through `EngineCommand::SetLayerVisible`.
    /// Default: empty (every layer renders).
    hidden_layers: HashSet<String>,
    /// When set, the only source layers drawn.
    only_layers: Option<&'static [&'static str]>,
    /// Feature `class`es left out of every layer.
    without_classes: &'static [&'static str],
    /// Stop each pass at `RENDER_BUDGET`; off for a frame drawn whole.
    pub(crate) hurry: bool,
    /// What the last map was drawn from, the map and its names once two
    /// frames in a row drew the same, and maps drawn from those since.
    still: Option<Still>,
    kept: Option<(BrailleBuffer, Vec<FrameLabel>)>,
    repaints: u32,
}

/// The tiles a flat map is drawn from: those in a store after `changes`
/// of them, and stand-ins cut from them for some not in.
#[derive(Clone, Copy)]
pub(crate) struct Tiles<'a> {
    pub changes: u64,
    pub parts: &'a [(TileKey, Arc<DecodedTile>)],
}

/// Everything a flat map is drawn from but the plugin lines over it:
/// frames with equal ones draw the same map.
struct Still {
    tiles: u64,
    parts: Vec<Arc<DecodedTile>>,
    zoom: f64,
    center: LonLat,
    turn: Option<ScreenTurn>,
    styler: Arc<Styler>,
    language: String,
    width: usize,
    height: usize,
    labels_visible: bool,
    hidden_layers: HashSet<String>,
    only_layers: Option<&'static [&'static str]>,
    without_classes: &'static [&'static str],
    shade_fills: bool,
}

impl Still {
    /// What `r` draws the map from at `zoom`, `center` and `turn`, out of
    /// the tiles of `tiles`.
    fn new(
        r: &Renderer,
        tiles: Tiles,
        zoom: f64,
        center: LonLat,
        turn: Option<ScreenTurn>,
    ) -> Self {
        // Scratch each draw clears; `hurry` only cuts a map short, never kept.
        let Renderer {
            picture: _,
            labels: _,
            cells: _,
            canvas,
            styler,
            language,
            width,
            height,
            scratches: _,
            labels_visible,
            hidden_layers,
            only_layers,
            without_classes,
            hurry: _,
            still: _,
            kept: _,
            repaints: _,
        } = r;
        Still {
            tiles: tiles.changes,
            parts: tiles.parts.iter().map(|(_, p)| p.clone()).collect(),
            zoom,
            center,
            turn,
            styler: styler.clone(),
            language: language.clone(),
            width: *width,
            height: *height,
            labels_visible: *labels_visible,
            hidden_layers: hidden_layers.clone(),
            only_layers: *only_layers,
            without_classes,
            shade_fills: canvas.shades_fills(),
        }
    }
}

impl PartialEq for Still {
    fn eq(&self, o: &Self) -> bool {
        let Still {
            tiles,
            parts,
            zoom,
            center,
            turn,
            styler,
            language,
            width,
            height,
            labels_visible,
            hidden_layers,
            only_layers,
            without_classes,
            shade_fills,
        } = self;
        (*tiles, *zoom, *center, *turn) == (o.tiles, o.zoom, o.center, o.turn)
            && parts.len() == o.parts.len()
            && parts.iter().zip(&o.parts).all(|(a, b)| Arc::ptr_eq(a, b))
            && Arc::ptr_eq(styler, &o.styler)
            && *language == o.language
            && (*width, *height) == (o.width, o.height)
            && *labels_visible == o.labels_visible
            && *hidden_layers == o.hidden_layers
            && *only_layers == o.only_layers
            && *without_classes == o.without_classes
            && *shade_fills == o.shade_fills
    }
}

/// A symbol feature that survived the first pass. Holds the resolved
/// color and sort key by value (not a reference into `self.styler`) so
/// the symbols Vec doesn't extend the styler borrow into the draw loop.
struct ResolvedSymbol<'a> {
    vis: &'a VisibleTile,
    roads: Option<&'a TileLayer>,
    feature: &'a Feature,
    color: Color,
    sort: (u8, i64),
    extent: f64,
}

impl Renderer {
    pub fn new(styler: Arc<Styler>, language: String, width: usize, height: usize) -> Self {
        Renderer {
            picture: Picture::default(),
            labels: LabelBuffer::new(),
            cells: Cells::default(),
            canvas: Canvas::new(width, height),
            styler,
            language,
            width,
            height,
            scratches: Scratches::default(),
            labels_visible: true,
            hidden_layers: HashSet::new(),
            only_layers: None,
            without_classes: &[],
            hurry: true,
            still: None,
            kept: None,
            repaints: 0,
        }
    }

    pub fn set_size(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        self.canvas = Canvas::new(width, height);
    }

    /// Replace the active `Styler`. Subsequent `draw` calls use the
    /// new theme immediately; in-flight tile decodes are unaffected
    /// (they don't consult the styler).
    pub fn set_styler(&mut self, styler: Arc<Styler>) {
        self.styler = styler;
    }

    /// Show / hide tile-rendered text labels (place names, road
    /// names, …). Geometry features (roads, water, fills) are
    /// unaffected. Drives the `ttymap.map.set_labels_visible(b)`
    /// Lua API — used e.g. by the `geo_quiz` plugin's hard mode
    /// to suppress city-name hints.
    pub fn set_labels_visible(&mut self, visible: bool) {
        self.labels_visible = visible;
    }

    /// Show / hide every feature whose MVT `source_layer` matches
    /// `layer`. Checked at the outermost per-tile loop so the
    /// inner feature loop never runs for hidden layers. Drives
    /// the `ttymap.map.set_layer_visible(name, b)` Lua API — used
    /// to express view modes like roads-only or no-buildings.
    /// Orthogonal to `set_labels_visible`: a layer can be hidden
    /// independently of whether label rendering is on.
    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        if visible {
            self.hidden_layers.remove(layer);
        } else {
            self.hidden_layers.insert(layer.to_string());
        }
    }

    pub(crate) fn styler(&self) -> &Styler {
        &self.styler
    }

    pub(crate) fn language(&self) -> &str {
        &self.language
    }

    pub(crate) fn labels_visible(&self) -> bool {
        self.labels_visible
    }

    pub(crate) fn is_layer_hidden(&self, layer: &str) -> bool {
        self.hidden_layers.contains(layer)
            || self.only_layers.is_some_and(|only| !only.contains(&layer))
    }

    /// Shade fills as a cell's background instead of dots.
    pub(crate) fn set_shade_fills(&mut self, on: bool) {
        self.canvas.set_shade_fills(on);
    }

    /// Draw only these source layers, and none of their features of
    /// these `class`es.
    pub(crate) fn set_only_layers(
        &mut self,
        layers: &'static [&'static str],
        without_classes: &'static [&'static str],
    ) {
        self.only_layers = Some(layers);
        self.without_classes = without_classes;
    }

    fn is_class_left_out(&self, props: &Props) -> bool {
        !self.without_classes.is_empty()
            && matches!(props.get("class"),
                Some(PropertyValue::String(c)) if self.without_classes.contains(&&**c))
    }

    pub(crate) fn styler_arc(&self) -> Arc<Styler> {
        self.styler.clone()
    }

    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }

    /// Render pre-fetched tile data into a `MapFrame`.
    ///
    /// Always returns `Some`: if no tiles are loaded yet (e.g. panning into
    /// an un-fetched area), we still emit a background-only frame so the
    /// coords / scale-bar / place overlays keep updating with the new
    /// `center` and `zoom`. Without this, the UI would look frozen while
    /// tiles are in flight.
    ///
    /// `turn` turns the map about the canvas center; labels stay
    /// upright where their anchor turns to.
    pub fn draw(
        &mut self,
        tile_data: &[TileData],
        zoom: f64,
        center: LonLat,
        overlays: &[UserPolyline],
        turn: Option<ScreenTurn>,
    ) -> Option<MapFrame> {
        self.still = None;
        Some(self.draw_map(tile_data, zoom, center, overlays, turn, false))
    }

    /// `draw` from `tiles`. While only `overlays` change, draws them over
    /// the map it keeps.
    pub(crate) fn draw_still(
        &mut self,
        tiles: Tiles,
        tile_data: &[TileData],
        zoom: f64,
        center: LonLat,
        overlays: &[UserPolyline],
        turn: Option<ScreenTurn>,
    ) -> Option<MapFrame> {
        let still = Still::new(self, tiles, zoom, center, turn);
        // Kept once two frames in a row draw the same map.
        let again = self.still.as_ref() == Some(&still);
        self.still = Some(still);
        let frame = match self.kept.take() {
            Some(kept) if again => {
                self.repaints += 1;
                // A debug build now and then draws the map afresh too.
                let fresh = (cfg!(debug_assertions) && self.repaints % CHECK_EVERY == 1)
                    .then(|| self.draw_map(tile_data, zoom, center, overlays, turn, false));
                self.canvas.restore(&kept.0);
                self.picture.clear();
                let deadline = self.deadline();
                self.collect_overlays(overlays, center, zoom, deadline, turn.as_ref());
                self.canvas
                    .paint_over(&self.picture, 0..self.picture.shapes.len(), || false);
                let frame = self.frame(kept.1.clone());
                if let Some(fresh) = fresh {
                    assert!(
                        fresh.cells == frame.cells && fresh.labels == frame.labels,
                        "the kept map is stale"
                    );
                }
                self.kept = Some(kept);
                frame
            }
            _ => {
                self.repaints = 0;
                self.draw_map(tile_data, zoom, center, overlays, turn, again)
            }
        };
        Some(frame)
    }

    /// Draw the next map afresh.
    #[cfg(test)]
    pub(super) fn forget(&mut self) {
        self.still = None;
    }

    /// Maps drawn from the kept one since it was kept.
    #[cfg(test)]
    pub(super) fn repaints(&self) -> u32 {
        self.repaints
    }

    fn deadline(&self) -> Deadline {
        if self.hurry {
            Deadline::after(RENDER_BUDGET)
        } else {
            Deadline(None)
        }
    }

    /// Draw the map, then `overlays` over it; with `keep`, keep the map
    /// unless it was cut short.
    fn draw_map(
        &mut self,
        tile_data: &[TileData],
        zoom: f64,
        center: LonLat,
        overlays: &[UserPolyline],
        turn: Option<ScreenTurn>,
        keep: bool,
    ) -> MapFrame {
        self.picture.clear();
        self.labels.clear();
        self.cells.clear(self.width / 2, self.height / 4);
        self.picture.background = self.styler.background_color;

        let tiles_found = tile_data.iter().filter(|t| !t.layers.is_empty()).count();
        let total_features: usize = tile_data
            .iter()
            .flat_map(|t| t.layers.iter())
            .map(|l| l.features.len())
            .sum();
        trace!("draw: tiles={}, features={}", tiles_found, total_features);

        let deadline = self.deadline();
        let symbols = self.collect_features(tile_data, zoom, deadline, turn.as_ref());
        let labels = self.collect_symbols(symbols, zoom, deadline, turn.as_ref());
        let map = self.picture.shapes.len();
        self.collect_overlays(overlays, center, zoom, deadline, turn.as_ref());
        self.canvas
            .paint(&self.picture, 0..map, || deadline.passed());
        self.kept = (keep && !deadline.passed()).then(|| (self.canvas.keep(), labels.clone()));
        self.canvas
            .paint_over(&self.picture, map..self.picture.shapes.len(), || false);
        self.frame(labels)
    }

    /// The frame the canvas holds, with `labels`.
    fn frame(&self, labels: Vec<FrameLabel>) -> MapFrame {
        let mut frame = self.canvas.to_map_frame();
        frame.labels = labels;
        trace!("draw: frame ready ({}x{})", frame.cols, frame.rows);
        frame
    }

    /// First pass: non-symbol features go into the picture in tile
    /// order. Symbol features are returned so they can go on top in
    /// `sort` order.
    fn collect_features<'a>(
        &mut self,
        tile_data: &'a [TileData<'_>],
        zoom: f64,
        deadline: Deadline,
        turn: Option<&ScreenTurn>,
    ) -> Vec<ResolvedSymbol<'a>> {
        let mut symbols: Vec<ResolvedSymbol> = Vec::new();

        for td in tile_data {
            let tile_size = td.vis.size;
            for layer in &td.layers {
                if self.is_layer_hidden(&layer.name) {
                    continue;
                }
                let extent = layer.extent as f64;
                for (i, &feature) in layer.features.iter().enumerate() {
                    // The clock is read once every `DEADLINE_STRIDE` features.
                    if i % DEADLINE_STRIDE == 0 && deadline.passed() {
                        debug!("draw: time budget exceeded");
                        return symbols;
                    }
                    let rule = match &layer.rules {
                        Some(rules) => rules[i].map(|id| self.styler.rule(id)),
                        None => self
                            .styler
                            .get_style_for(&feature.layer_name, &feature.properties),
                    };
                    let Some(rule) = rule else {
                        continue;
                    };
                    if self.is_class_left_out(&feature.properties) {
                        continue;
                    }
                    if let Some(min_zoom) = rule.min_zoom
                        && zoom < min_zoom
                    {
                        continue;
                    }
                    if let Some(max_zoom) = rule.max_zoom
                        && zoom > max_zoom
                    {
                        continue;
                    }

                    if rule.style_type == StyleType::Symbol {
                        // Skip the entire symbol pass when labels
                        // are hidden — the Vec stays empty so the
                        // second-pass draw loop is a no-op.
                        if self.labels_visible {
                            symbols.push(ResolvedSymbol {
                                vis: &td.vis,
                                roads: td.roads,
                                feature,
                                color: rule.color,
                                sort: (rule.label_priority, extract_sort(&feature.properties)),
                                extent,
                            });
                        }
                    } else {
                        let mut ctx = DrawCtx {
                            picture: &mut self.picture,
                            scratches: &mut self.scratches,
                            width: self.width,
                            height: self.height,
                            turn,
                        };
                        Self::collect_non_symbol(
                            &mut ctx, &td.vis, feature, rule, tile_size, extent,
                        );
                    }
                }
            }
        }
        symbols
    }

    /// Second pass: names in `sort` order. Road names go in as one
    /// block, biggest roads first, written along their roads.
    fn collect_symbols(
        &mut self,
        mut symbols: Vec<ResolvedSymbol>,
        zoom: f64,
        deadline: Deadline,
        turn: Option<&ScreenTurn>,
    ) -> Vec<FrameLabel> {
        symbols.sort_by_key(|s| s.sort);
        let mut labels = Vec::new();
        let mut roads = Vec::new();
        for resolved in &symbols {
            if deadline.passed() {
                break;
            }
            if is_road_line(resolved.feature) {
                roads.push(resolved);
                continue;
            }
            if !roads.is_empty() {
                self.collect_roads(
                    std::mem::take(&mut roads),
                    zoom,
                    deadline,
                    turn,
                    &mut labels,
                );
            }
            labels.extend(self.collect_symbol(resolved, turn));
        }
        self.collect_roads(roads, zoom, deadline, turn, &mut labels);
        labels
    }

    fn collect_roads(
        &mut self,
        mut roads: Vec<&ResolvedSymbol>,
        zoom: f64,
        deadline: Deadline,
        turn: Option<&ScreenTurn>,
        labels: &mut Vec<FrameLabel>,
    ) {
        roads.sort_by_key(|r| roadname::rank(class(r.feature)));
        let mut pts = Vec::new();
        for resolved in roads {
            if deadline.passed() {
                return;
            }
            let feature = resolved.feature;
            if zoom < roadname::min_zoom(class(feature)) {
                continue;
            }
            let Some(text) = extract_label(&feature.properties, &self.language) else {
                continue;
            };
            let vis = resolved.vis;
            let scale = resolved.extent / vis.size;
            for ring in feature.points.iter() {
                pts.clear();
                pts.extend(ring.iter().map(|p| {
                    let (x, y) = (
                        vis.pos_x + f64::from(p.x) / scale,
                        vis.pos_y + f64::from(p.y) / scale,
                    );
                    let (x, y) = ScreenTurn::apply_or_keep(turn, x, y);
                    [x, y]
                }));
                let line = Line::new(&pts);
                let (w, h) = (self.width as f64, self.height as f64);
                let mut s = 0.0;
                while s < line.len() {
                    let Some((_, p)) = line.at(s) else {
                        break;
                    };
                    let on = (0.0..w).contains(&p[0]) && (0.0..h).contains(&p[1]);
                    let fit = on.then(|| line.fit(&text, s)).flatten();
                    let Some((glyphs, used)) = fit.filter(|(g, _)| self.cells.fits(&text, g))
                    else {
                        s += roadname::STEP;
                        continue;
                    };
                    self.cells.write(&text, &glyphs);
                    for ((at, ch), &(col, row)) in text.char_indices().zip(&glyphs) {
                        let (x, y) = (col as usize * 2, row as usize * 4);
                        self.labels
                            .reserve(&text[at..at + ch.len_utf8()], x as f64, y as f64);
                        self.picture
                            .text(&text[at..at + ch.len_utf8()], x, y, resolved.color);
                    }
                    let (x, y) = ScreenTurn::undo_or_keep(turn, p[0], p[1]);
                    let ll = crate::geo::tile2ll(
                        f64::from(vis.x) + (x - vis.pos_x) / vis.size,
                        f64::from(vis.y) + (y - vis.pos_y) / vis.size,
                        vis.z,
                    );
                    labels.push(FrameLabel {
                        col: glyphs[0].0 as u16,
                        row: glyphs[0].1 as u16,
                        ll: crate::geo::normalize(ll),
                        kind: extract_kind(&feature.layer_name, &feature.properties),
                        color: resolved.color,
                        street: None,
                        text: text.clone(),
                    });
                    s += used + roadname::REPEAT;
                }
            }
        }
    }

    /// Third pass: user overlays from Lua plugins. Painted on the same
    /// canvas as tile features so dots OR-merge / punching applies.
    ///
    /// For each polyline:
    /// 1. Split at antimeridian crossings (segments with |dlon| > 180)
    ///    so each sub-polyline takes the shorter great-circle arc.
    /// 2. Project each sub-polyline continuously (first point centre-
    ///    aware, subsequent points anchored to previous) so adjacent
    ///    points stay near each other in subpixel space — no Bresenham
    ///    "teleport" across the canvas when one point lands on the
    ///    far left and the other on the far right.
    /// 3. Draw it once for each world it reaches on screen.
    fn collect_overlays(
        &mut self,
        overlays: &[UserPolyline],
        center: LonLat,
        zoom: f64,
        deadline: Deadline,
        turn: Option<&ScreenTurn>,
    ) {
        for poly in overlays {
            if deadline.passed() {
                break;
            }
            for sub in split_antimeridian(&poly.coords) {
                if deadline.passed() {
                    break;
                }
                for shift in world_shifts(&sub, center, zoom, self.width, self.height, turn) {
                    let start = self.picture.points.len();
                    project_polyline_continuous(
                        &mut self.picture.points,
                        &sub,
                        center,
                        zoom,
                        self.width,
                        self.height,
                        turn,
                        shift,
                    );
                    self.picture.overlay(start, poly.color, poly.halo);
                }
            }
        }
    }

    // ── Feature drawing ───────────────────────────────────────────────────

    /// Line / Fill features. `StyleType::Symbol` is handled separately.
    fn collect_non_symbol(
        ctx: &mut DrawCtx,
        vis: &VisibleTile,
        feature: &Feature,
        rule: &StyleRule,
        scale_denom: f64,
        extent: f64,
    ) {
        let scale = extent / scale_denom;
        let (width, height, turn) = (ctx.width, ctx.height, ctx.turn);

        match rule.style_type {
            StyleType::Line => {
                let polygon = matches!(
                    feature.properties.get("$type"),
                    Some(PropertyValue::String(t)) if &**t == "Polygon"
                );
                for ring in feature.points.iter() {
                    for run in uncut(ring, polygon.then_some(extent as i32)) {
                        let start = ctx.picture.points.len();
                        scale_ring_into(
                            &mut ctx.picture.points,
                            vis,
                            run,
                            scale,
                            (width, height),
                            true,
                            turn,
                        );
                        ctx.picture.line(start, rule.color);
                    }
                }
            }
            StyleType::Fill => {
                // Reuse scratches.rings as a pool: ensure enough inner
                // Vecs, scale each ring into a slot, then compact
                // surviving rings (len >= 3) to the front.
                let rings = &mut ctx.scratches.rings;
                while rings.len() < feature.points.len() {
                    rings.push(Vec::new());
                }
                let mut kept = 0;
                for (i, ring) in feature.points.iter().enumerate() {
                    rings[i].clear();
                    scale_ring_into(
                        &mut rings[i],
                        vis,
                        ring,
                        scale,
                        (width, height),
                        false,
                        turn,
                    );
                    if rings[i].len() >= 3 {
                        if kept != i {
                            rings.swap(kept, i);
                        }
                        kept += 1;
                    }
                }
                if kept == 0 {
                    return;
                }
                // A single MVT polygon feature may pack multiple
                // non-overlapping outer rings (multi-polygon, common
                // for "all lakes / all parks in tile" features).
                // Group rings by winding (issue #101) and draw each
                // outer-with-its-holes independently — otherwise
                // earcut treats the second outer as a hole of the
                // first, mangling the fill.
                let bounds = clip_bounds(width, height);
                let picture = &mut *ctx.picture;
                for group in classify_polygon_groups(&rings[..kept]) {
                    let first = picture.rings.len();
                    for ring in &rings[group] {
                        let start = picture.points.len();
                        sutherland_hodgman_into(
                            ring,
                            bounds,
                            &mut ctx.scratches.sh_a,
                            &mut ctx.scratches.sh_b,
                            &mut picture.points,
                        );
                        picture.ring(start);
                    }
                    picture.fill(first, rule.color, rule.density);
                }
            }
            StyleType::Symbol => {}
        }
    }

    fn collect_symbol(
        &mut self,
        resolved: &ResolvedSymbol,
        turn: Option<&ScreenTurn>,
    ) -> Option<FrameLabel> {
        let feature = resolved.feature;
        let vis = resolved.vis;
        let scale = resolved.extent / vis.size;

        let label = extract_label(&feature.properties, &self.language)?;
        let pt = feature.points.first()?.first()?;
        let sx = vis.pos_x + pt.x as f64 / scale;
        let sy = vis.pos_y + pt.y as f64 / scale;
        let (sx, sy) = ScreenTurn::apply_or_keep(turn, sx, sy);
        // A turned map also queries the corners off screen.
        if turn.is_some()
            && (sx < 0.0 || sy < 0.0 || sx >= self.width as f64 || sy >= self.height as f64)
        {
            return None;
        }
        if !self.labels.write_if_possible(&label, sx, sy, None) {
            return None;
        }
        self.picture
            .text(&label, sx as usize, sy as usize, resolved.color);
        if sx >= 0.0 && sy >= 0.0 {
            self.cells
                .take((sx / 2.0) as i32, (sy / 4.0) as i32, label.width());
        }
        // Text anchored off the canvas is dropped, or pinned to its
        // edge where the next name may cover it.
        if sx < 0.0 || sy < 0.0 || sx >= self.width as f64 || sy >= self.height as f64 {
            return None;
        }
        let ll = crate::geo::tile2ll(
            f64::from(vis.x) + f64::from(pt.x) / resolved.extent,
            f64::from(vis.y) + f64::from(pt.y) / resolved.extent,
            vis.z,
        );
        let ll = crate::geo::normalize(ll);
        let street = resolved
            .roads
            .filter(|_| &*feature.layer_name == "housenumber" && !super::street::in_japan(ll))
            .and_then(|roads| {
                let at = [f64::from(pt.x), f64::from(pt.y)].map(|v| v / resolved.extent);
                super::street::nearest(roads, at, &self.language)
            });
        Some(FrameLabel {
            text: label,
            col: (sx / 2.0) as u16,
            row: (sy / 4.0) as u16,
            ll,
            kind: extract_kind(&feature.layer_name, &feature.properties),
            color: resolved.color,
            street,
        })
    }

    pub(super) fn draw_order(&self, zoom: f64) -> &'static [&'static str] {
        self.styler.draw_order(zoom)
    }
}

/// Whether `f` is a named road (or railway) drawn as a line.
fn is_road_line(f: &Feature) -> bool {
    &*f.layer_name == "transportation_name" && f.points.iter().any(|l| l.len() > 1)
}

/// A polygon's ring as runs without its edges in the tile's buffer,
/// where its tile cut it: the neighbour draws what is true there.
/// `None` for a line, which is drawn whole.
fn uncut(ring: &[TilePoint], extent: Option<i32>) -> impl Iterator<Item = &[TilePoint]> {
    let side = move |v: i16| match extent {
        Some(_) if v < 0 => -1,
        Some(e) if i32::from(v) > e => 1,
        _ => 0,
    };
    let off = move |a: i16, b: i16| side(a) != 0 && side(a) == side(b);
    let mut rest = ring;
    std::iter::from_fn(move || {
        while rest.len() >= 2 {
            let cut = rest
                .windows(2)
                .position(|w| off(w[0].x, w[1].x) || off(w[0].y, w[1].y));
            let Some(i) = cut else {
                return Some(std::mem::take(&mut rest));
            };
            let run = &rest[..=i];
            rest = &rest[i + 1..];
            if run.len() >= 2 {
                return Some(run);
            }
        }
        None
    })
}

fn class(f: &Feature) -> &str {
    match f.properties.get("class") {
        Some(PropertyValue::String(s)) => s,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Indexed;

    /// Drawn whole: on a loaded machine a hurried pass runs out of time.
    fn whole(styler: Arc<Styler>, width: usize, height: usize) -> Renderer {
        let mut r = Renderer::new(styler, "en".to_string(), width, height);
        r.hurry = false;
        r
    }

    // `signed_area`, `classify_polygon_groups`, and `scale_ring_into`
    // now live in `super::polygon` and `super::project`; their unit
    // tests moved with them. The renderer-side tests below cover the
    // integration of those primitives with the actual draw path.

    /// The 3D view's haze color leaves the flat map as it was.
    #[test]
    fn the_sky_color_does_not_touch_the_flat_map() {
        use crate::map::tile::Props;

        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};
        use crate::theme::{ColorOverrides, ThemeId};

        let draw = |colors: &ColorOverrides| {
            let ring = [(100, 100), (3000, 100), (3000, 3000), (100, 3000)]
                .map(|(x, y)| TilePoint { x, y })
                .to_vec();
            let water = Feature {
                layer_name: Arc::from("water"),
                properties: Arc::new(Props::new()),
                points: Arc::new(vec![ring]),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            let tile = TileData {
                roads: None,
                vis: VisibleTile {
                    x: 0,
                    y: 0,
                    z: 14,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    size: 256.0,
                },
                layers: vec![LayerData {
                    name: "water".to_string(),
                    extent: 4096,
                    features: vec![&water],
                    rules: None,
                }],
            };
            let styler = Arc::new(Styler::with_colors(
                ThemeId::Dark,
                colors,
                crate::map::styler::Schema::OpenMapTiles,
            ));
            let mut renderer = whole(styler, 160, 80);
            let lonlat = crate::geo::LonLat { lon: 0.0, lat: 0.0 };
            renderer
                .draw(&[tile], 14.0, lonlat, &[], None)
                .expect("frame")
                .to_ansi()
        };
        let mut sky = ColorOverrides::default();
        assert!(sky.set("sky", Indexed(196)));
        let plain = draw(&ColorOverrides::default());
        assert!(
            plain
                .chars()
                .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
            "the water is drawn"
        );
        assert_eq!(draw(&sky), plain);
    }

    /// Regression for issue #101. A POLYGON feature that packs two
    /// disjoint outer rings (multi-polygon, common for "all lakes /
    /// all parks in tile" features) must fill **both** screen
    /// regions. The pre-fix renderer fed the flat ring list straight
    /// to earcut, which mistreated the second outer as a hole of the
    /// first → only one polygon (or none) drew.
    #[test]
    fn fill_renders_both_outers_of_a_multi_polygon_feature() {
        use crate::map::tile::Props;

        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};

        // Canvas 320×320 px (160×80 cells). vis.size=256, extent=4096
        // → scale = 4096/256 = 16, so tile-coord 16 = 1 screen pixel.
        let vis = VisibleTile {
            x: 0,
            y: 0,
            z: 14,
            pos_x: 0.0,
            pos_y: 0.0,
            size: 256.0,
        };

        // Two CW (= outer in Y-down) rings packed into one feature.
        // Ring A occupies upper-left; ring B occupies lower-right.
        let cw_square = |x0: i16, y0: i16, x1: i16, y1: i16| {
            vec![
                TilePoint { x: x0, y: y0 },
                TilePoint { x: x1, y: y0 },
                TilePoint { x: x1, y: y1 },
                TilePoint { x: x0, y: y1 },
            ]
        };
        let points = Arc::new(vec![
            cw_square(100, 100, 1000, 1000),
            cw_square(2000, 2000, 3000, 3000),
        ]);
        let feature = Feature {
            layer_name: Arc::from("water"),
            properties: Arc::new(Props::new()),
            points,
            min_x: 0.0,
            max_x: 0.0,
            min_y: 0.0,
            max_y: 0.0,
        };
        let tile = TileData {
            roads: None,
            vis,
            layers: vec![LayerData {
                name: "water".to_string(),
                extent: 4096,
                features: vec![&feature],
                rules: None,
            }],
        };

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 320, 320);
        let frame = renderer
            .draw(
                &[tile],
                14.0,
                crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                &[],
                None,
            )
            .expect("frame");

        // Ring A's screen bbox in pixels: (6,6)..(62,62) → cells
        // (3,1)..(31,15). Ring B's: (125,125)..(187,187) → cells
        // (62,31)..(93,46). Sample a cell deep inside each region.
        let cell_at = |col: usize, row: usize| {
            let idx = row * frame.cols as usize + col;
            frame.cells[idx].ch
        };
        // Empty braille char is U+2800 ('⠀'). Anything else means
        // some pixel was drawn.
        const EMPTY: char = '⠀';
        assert_ne!(
            cell_at(15, 7),
            EMPTY,
            "ring A (upper-left outer) must be filled"
        );
        assert_ne!(
            cell_at(75, 38),
            EMPTY,
            "ring B (lower-right outer) must be filled too — pre-fix \
             treats it as a hole of A and leaves it empty"
        );
    }

    #[test]
    fn test_draw_empty_still_emits_frame() {
        // Empty tile data still produces a (background-only) frame so
        // overlays (coords / scale bar / place) keep refreshing while
        // tiles are in flight. Cf. `draw` doc comment.
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 80, 40);
        assert!(
            renderer
                .draw(
                    &[],
                    1.0,
                    crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                    &[],
                    None
                )
                .is_some()
        );
    }

    /// Regression test for issue #100. A polygon described in tile-local
    /// coords scaled to its layer's `extent` must render to the exact
    /// same screen-space output regardless of which extent the source
    /// reports (4096 / 2048 / 8192 are all valid in MVT). Previously the
    /// renderer hardcoded extent=4096, so non-default sources rendered
    /// at the wrong scale.
    #[test]
    fn extent_invariance_across_layer_extents() {
        use crate::map::tile::Props;

        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};

        // A diamond polygon expressed as fractions of `extent`. At any
        // valid extent, the resulting screen-space polygon is identical.
        fn make(extent: u32) -> TileData<'static> {
            let e = extent as i32;
            let p = |fx: i32, fy: i32| TilePoint {
                x: (e * fx / 10) as i16,
                y: (e * fy / 10) as i16,
            };
            let points = Arc::new(vec![vec![p(2, 5), p(5, 2), p(8, 5), p(5, 8), p(2, 5)]]);
            let feature = Feature {
                layer_name: Arc::from("water"),
                properties: Arc::new(Props::new()),
                points,
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            TileData {
                roads: None,
                vis: VisibleTile {
                    x: 0,
                    y: 0,
                    z: 14,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    size: 256.0,
                },
                layers: vec![LayerData {
                    name: "water".to_string(),
                    extent,
                    features: vec![Box::leak(Box::new(feature))],
                    rules: None,
                }],
            }
        }

        // Canvas dims are in *pixels* (braille sub-pixels), not cells —
        // 320×320 px ≈ 160×80 cells. Comfortably larger than `vis.size`
        // so the test geometry lands inside the frame.
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let cells = |extent: u32| -> Vec<(char, Color, Color)> {
            let mut r = whole(Arc::clone(&styler), 320, 320);
            let f = r
                .draw(
                    &[make(extent)],
                    14.0,
                    crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                    &[],
                    None,
                )
                .expect("frame");
            f.cells.iter().map(|c| (c.ch, c.fg, c.bg)).collect()
        };

        // Sanity: at least one non-empty cell — without this guard the
        // test could pass trivially if everything fell off-canvas.
        let baseline = cells(4096);
        let nonempty = baseline.iter().filter(|(ch, _, _)| *ch != '⠀').count();
        assert!(
            nonempty > 0,
            "test setup: expected polygon to render some cells"
        );

        assert_eq!(
            baseline,
            cells(2048),
            "extent=2048 must render identically to extent=4096"
        );
        assert_eq!(
            baseline,
            cells(8192),
            "extent=8192 must render identically to extent=4096"
        );
    }

    /// Same invariance check for the symbol pass (`draw_symbol`),
    /// which had its own hardcoded `extent = 4096.0`.
    #[test]
    fn extent_invariance_for_symbols() {
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};
        use crate::map::tile::property::{PropertyValue, Props};

        // `place` in the OpenMapTiles schema renders as a Symbol whose
        // text comes from `name`. A single point near tile center.
        fn make(extent: u32) -> TileData<'static> {
            let e = extent as i16;
            let mut props = Props::new();
            props.insert(Arc::from("name"), PropertyValue::String("X".into()));
            props.insert(Arc::from("class"), PropertyValue::String("city".into()));
            let feature = Feature {
                layer_name: Arc::from("place"),
                properties: Arc::new(props),
                points: Arc::new(vec![vec![TilePoint { x: e / 2, y: e / 2 }]]),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            TileData {
                roads: None,
                vis: VisibleTile {
                    x: 0,
                    y: 0,
                    z: 14,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    size: 256.0,
                },
                layers: vec![LayerData {
                    name: "place".to_string(),
                    extent,
                    features: vec![Box::leak(Box::new(feature))],
                    rules: None,
                }],
            }
        }

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let cells = |extent: u32| -> Vec<(char, Color, Color)> {
            let mut r = whole(Arc::clone(&styler), 320, 320);
            let f = r
                .draw(
                    &[make(extent)],
                    14.0,
                    crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                    &[],
                    None,
                )
                .expect("frame");
            f.cells.iter().map(|c| (c.ch, c.fg, c.bg)).collect()
        };

        // Sanity: confirm the symbol pass actually placed the label.
        let baseline = cells(4096);
        let label_cells = baseline.iter().filter(|(ch, _, _)| *ch == 'X').count();
        assert!(
            label_cells > 0,
            "test setup: expected the symbol pass to draw the label"
        );

        assert_eq!(baseline, cells(2048));
        assert_eq!(baseline, cells(8192));
    }

    /// Issue #449. OpenMapTiles `rank` restarts per layer, so a ward
    /// (`place` rank 12) must still beat a bus stop (`poi` rank 1)
    /// placed on the same spot.
    #[test]
    fn openmaptiles_place_label_beats_lower_ranked_poi() {
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};
        use crate::map::tile::property::{PropertyValue, Props};

        let feature = |layer: &str, class: &str, rank: f64, name: &str| {
            let props: Props = [
                ("class", PropertyValue::String(class.into())),
                ("rank", PropertyValue::Number(rank)),
                ("name", PropertyValue::String(name.into())),
                ("$type", PropertyValue::String("Point".into())),
            ]
            .into_iter()
            .map(|(k, v)| (Arc::from(k), v))
            .collect();
            Feature {
                layer_name: Arc::from(layer),
                properties: Arc::new(props),
                points: Arc::new(vec![vec![TilePoint { x: 2048, y: 2048 }]]),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            }
        };
        let (bus, ward) = (
            feature("poi", "bus", 1.0, "BUSSTOP"),
            feature("place", "city", 12.0, "WARD"),
        );
        let layer = |name: &str, f| LayerData {
            name: name.to_string(),
            extent: 4096,
            features: vec![f],
            rules: None,
        };
        let tile = TileData {
            roads: None,
            vis: VisibleTile {
                x: 0,
                y: 0,
                z: 14,
                pos_x: 0.0,
                pos_y: 0.0,
                size: 256.0,
            },
            layers: vec![layer("poi", &bus), layer("place", &ward)],
        };

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 320, 320);
        let frame = renderer
            .draw(
                &[tile],
                14.0,
                crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                &[],
                None,
            )
            .expect("frame");
        let text: String = frame.cells.iter().map(|c| c.ch).collect();
        assert!(text.contains("WARD"), "ward label must be placed");
        assert!(!text.contains("BUSSTOP"), "bus stop collides and loses");
    }

    /// `set_layer_visible(name, false)` must drop every feature whose
    /// MVT `source_layer` matches `name` from the rendered frame.
    /// Re-enabling restores the original painted-cell count exactly —
    /// the toggle owns nothing besides the hidden set, no side effects
    /// on the styler or canvas. Mirrors `set_labels_visible` but at
    /// per-layer granularity.
    #[test]
    fn hidden_layer_disappears_from_rendered_frame() {
        use crate::map::tile::Props;

        use crate::geo::LonLat;
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};

        // A single CW square covering the whole tile, decoded as the
        // `water` source layer. Renders as a saturated fill at
        // zoom=14 with the `Dark` palette's water colour.
        let cw_square = |x0: i16, y0: i16, x1: i16, y1: i16| {
            vec![
                TilePoint { x: x0, y: y0 },
                TilePoint { x: x1, y: y0 },
                TilePoint { x: x1, y: y1 },
                TilePoint { x: x0, y: y1 },
            ]
        };
        let feature = Feature {
            layer_name: Arc::from("water"),
            properties: Arc::new(Props::new()),
            points: Arc::new(vec![cw_square(0, 0, 4096, 4096)]),
            min_x: 0.0,
            max_x: 0.0,
            min_y: 0.0,
            max_y: 0.0,
        };
        let tile = TileData {
            roads: None,
            vis: VisibleTile {
                x: 0,
                y: 0,
                z: 14,
                pos_x: 0.0,
                pos_y: 0.0,
                size: 256.0,
            },
            layers: vec![LayerData {
                name: "water".to_string(),
                extent: 4096,
                features: vec![&feature],
                rules: None,
            }],
        };
        let center = LonLat { lon: 0.0, lat: 0.0 };

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 320, 320);

        const EMPTY: char = '⠀';
        let painted = |r: &mut Renderer| -> usize {
            let frame = r
                .draw(std::slice::from_ref(&tile), 14.0, center, &[], None)
                .expect("frame");
            frame.cells.iter().filter(|c| c.ch != EMPTY).count()
        };

        // Sanity: with no hidden layers the water fill paints cells.
        let baseline = painted(&mut renderer);
        assert!(
            baseline > 0,
            "baseline must paint cells — otherwise the test geometry \
             never reached the canvas and the hidden-case is vacuous"
        );

        // Hide water → zero painted cells.
        renderer.set_layer_visible("water", false);
        assert_eq!(
            painted(&mut renderer),
            0,
            "hidden source layer must drop every feature it owns"
        );

        // Re-show → painted count returns to baseline exactly.
        renderer.set_layer_visible("water", true);
        assert_eq!(
            painted(&mut renderer),
            baseline,
            "re-shown layer must restore the original painted-cell count"
        );
    }

    /// `set_layer_visible(name, false)` on a layer that the rendered
    /// tile doesn't contain must be a silent no-op — the rest of the
    /// frame is unchanged. Forward-compatibility guarantee: future
    /// schema additions won't break plugins that hide layers
    /// optimistically (e.g. "hide every label layer regardless of
    /// whether this schema has it").
    #[test]
    fn hiding_unknown_layer_is_a_silent_no_op() {
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 80, 40);
        let center = crate::geo::LonLat { lon: 0.0, lat: 0.0 };

        let before = renderer
            .draw(&[], 4.0, center, &[], None)
            .expect("frame")
            .cells
            .iter()
            .map(|c| c.ch)
            .collect::<Vec<_>>();

        renderer.set_layer_visible("totally_made_up_layer", false);

        let after = renderer
            .draw(&[], 4.0, center, &[], None)
            .expect("frame")
            .cells
            .iter()
            .map(|c| c.ch)
            .collect::<Vec<_>>();

        assert_eq!(
            before, after,
            "hiding a non-existent layer must not change the rendered frame"
        );
    }

    /// User overlay polylines must paint on the *same* BrailleBuffer as
    /// tile features. Two non-empty cells along the projected polyline is
    /// the minimum signal that the overlay reached the canvas.
    #[test]
    fn user_overlay_polyline_renders_braille_dots() {
        use crate::geo::LonLat;
        use crate::map::render::overlay::UserPolyline;

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 320, 320);
        let center = LonLat { lon: 0.0, lat: 0.0 };
        let overlays = vec![UserPolyline {
            coords: vec![
                LonLat {
                    lon: -1.0,
                    lat: 1.0,
                },
                LonLat {
                    lon: 1.0,
                    lat: -1.0,
                },
            ],
            color: Indexed(7),
            alts: Vec::new(),
            halo: true,
        }];
        let frame = renderer
            .draw(&[], 6.0, center, &overlays, None)
            .expect("frame");

        const EMPTY: char = '\u{2800}';
        let drawn = frame.cells.iter().filter(|c| c.ch != EMPTY).count();
        assert!(
            drawn >= 2,
            "overlay polyline must paint at least two non-empty braille cells, got {drawn}"
        );
    }

    /// A line round the whole world, as the terminator draws it, crosses
    /// every column at any center and zoom, also where the screen is
    /// wider than the world, and turned.
    #[test]
    fn overlay_polyline_round_the_world_crosses_every_column() {
        use crate::geo::LonLat;
        use crate::map::render::overlay::UserPolyline;

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 480, 268);
        let line = UserPolyline {
            coords: (-180..=180)
                .map(|lon| LonLat {
                    lon: f64::from(lon),
                    lat: 0.0,
                })
                .collect(),
            color: Indexed(7),
            alts: Vec::new(),
            halo: true,
        };
        const EMPTY: char = '\u{2800}';
        let turned = crate::geo::ScreenTurn::new(20.0, 2.0, 480.0, 268.0);
        assert!(turned.is_some());
        for turn in [None, turned] {
            for lon in [0.0, 22.0, 139.0, 180.0, -158.0] {
                for zoom in [0.5, 1.5, 3.0, 6.0, 10.0] {
                    let center = LonLat { lon, lat: 0.0 };
                    let frame = renderer
                        .draw(&[], zoom, center, std::slice::from_ref(&line), turn)
                        .expect("frame");
                    let cols = usize::from(frame.cols);
                    let crossed = (0..cols)
                        .filter(|&c| {
                            (0..usize::from(frame.rows))
                                .any(|r| frame.cells[r * cols + c].ch != EMPTY)
                        })
                        .count();
                    assert_eq!(crossed, cols, "center {lon}, zoom {zoom}, {turn:?}");
                }
            }
        }
    }

    /// User overlay polylines crossing a saturated tile fill (e.g. the
    /// interior of a water polygon) replace the cell's `⣿` mask with
    /// just the overlay's bit. The cell shows as a sparse Braille char
    /// (single dot or similar) in the overlay's colour, on the cell's
    /// existing bg (typically the global bg, since punching does not
    /// transfer fg into bg). Net visual: a one-cell gap in the water
    /// fill where the line passes through. Without its halo the cell
    /// keeps the fill's dots, in the line's color.
    #[test]
    fn overlay_polyline_punches_thin_line_through_saturated_cell() {
        use crate::map::tile::Props;

        use crate::geo::LonLat;
        use crate::map::render::overlay::UserPolyline;
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};

        let cw_square = |x0: i16, y0: i16, x1: i16, y1: i16| {
            vec![
                TilePoint { x: x0, y: y0 },
                TilePoint { x: x1, y: y0 },
                TilePoint { x: x1, y: y1 },
                TilePoint { x: x0, y: y1 },
            ]
        };
        let feature = Feature {
            layer_name: Arc::from("water"),
            properties: Arc::new(Props::new()),
            points: Arc::new(vec![cw_square(0, 0, 4096, 4096)]),
            min_x: 0.0,
            max_x: 0.0,
            min_y: 0.0,
            max_y: 0.0,
        };
        let tile = TileData {
            roads: None,
            vis: VisibleTile {
                x: 0,
                y: 0,
                z: 14,
                pos_x: 0.0,
                pos_y: 0.0,
                size: 256.0,
            },
            layers: vec![LayerData {
                name: "water".to_string(),
                extent: 4096,
                features: vec![&feature],
                rules: None,
            }],
        };

        let center = LonLat { lon: 0.0, lat: 0.0 };
        let overlay = UserPolyline {
            coords: vec![
                LonLat {
                    lon: -0.5,
                    lat: 0.0,
                },
                LonLat { lon: 0.5, lat: 0.0 },
            ],
            color: Indexed(222),
            alts: Vec::new(),
            halo: true,
        };

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 320, 320);
        let tile_only = renderer
            .draw(std::slice::from_ref(&tile), 6.0, center, &[], None)
            .expect("frame");
        let combined = renderer
            .draw(
                std::slice::from_ref(&tile),
                6.0,
                center,
                std::slice::from_ref(&overlay),
                None,
            )
            .expect("frame");
        let plain = UserPolyline {
            halo: false,
            ..overlay
        };
        let without_halo = renderer
            .draw(&[tile], 6.0, center, &[plain], None)
            .expect("frame");
        let mut taken = 0;
        for (t, b) in tile_only.cells.iter().zip(without_halo.cells.iter()) {
            if t.ch == '⣿' {
                assert_eq!(b.ch, '⣿', "without a halo the fill keeps its dots");
                taken += usize::from(b.fg == Indexed(222));
            }
        }
        assert!(
            taken > 0,
            "the line takes the color of the cells it crosses"
        );

        let mut found = false;
        for (i, (t, b)) in tile_only
            .cells
            .iter()
            .zip(combined.cells.iter())
            .enumerate()
        {
            if t.ch == '⣿' && b.ch != '⣿' {
                let mask_b = (b.ch as u32) - 0x2800;
                assert!(
                    mask_b.count_ones() < 8,
                    "cell {i} mask must be replaced with overlay bit (count_ones < 8), got {}",
                    mask_b.count_ones()
                );
                assert_eq!(b.fg, Indexed(222), "cell {i} fg = overlay colour");
                found = true;
                break;
            }
        }
        assert!(
            found,
            "no overlay-on-saturated-cell crossing detected — adjust test geometry"
        );
    }

    /// An empty overlays slice produces the same frame as a no-overlay
    /// baseline. Defensive — guards against accidental side-effects in
    /// the third pass (e.g. clearing the canvas, mutating shared state).
    #[test]
    fn empty_overlays_match_baseline() {
        use crate::geo::LonLat;

        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut r = whole(Arc::clone(&styler), 80, 40);
        let center = LonLat { lon: 0.0, lat: 0.0 };
        let baseline = r.draw(&[], 4.0, center, &[], None).expect("frame");
        let with_empty = r.draw(&[], 4.0, center, &[], None).expect("frame");
        assert_eq!(
            baseline.cells.iter().map(|c| c.ch).collect::<Vec<_>>(),
            with_empty.cells.iter().map(|c| c.ch).collect::<Vec<_>>(),
        );
    }

    /// A house number's label names the nearest road in its tile,
    /// though the road is off the screen, but none farther than its reach.
    #[test]
    fn a_house_number_label_names_the_nearest_road_in_its_tile() {
        use crate::map::tile::Props;

        use rstar::RTree;

        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::TilePoint;

        let feature = |layer: &str, props: &[(&str, &str)], points: Vec<(i16, i16)>| {
            let props = props
                .iter()
                .map(|&(k, v)| (Arc::from(k), PropertyValue::String(Arc::from(v))))
                .collect::<Props>();
            let xs = points.iter().map(|p| f64::from(p.0));
            let ys = points.iter().map(|p| f64::from(p.1));
            Feature {
                layer_name: Arc::from(layer),
                properties: Arc::new(props),
                min_x: xs.clone().fold(f64::INFINITY, f64::min),
                max_x: xs.fold(f64::NEG_INFINITY, f64::max),
                min_y: ys.clone().fold(f64::INFINITY, f64::min),
                max_y: ys.fold(f64::NEG_INFINITY, f64::max),
                points: Arc::new(vec![
                    points
                        .into_iter()
                        .map(|(x, y)| TilePoint { x, y })
                        .collect(),
                ]),
            }
        };
        let number = feature(
            "housenumber",
            &[("housenumber", "1600")],
            vec![(2048, 2048)],
        );
        let far = feature("housenumber", &[("housenumber", "77")], vec![(2048, 2600)]);
        let roads = TileLayer {
            extent: 4096,
            tree: RTree::bulk_load(vec![
                feature(
                    "transportation_name",
                    &[("class", "primary"), ("name", "Pennsylvania Avenue")],
                    vec![(0, 2100), (4096, 2100)],
                ),
                feature(
                    "transportation_name",
                    &[("class", "minor"), ("name", "H Street")],
                    vec![(0, 1900), (4096, 1900)],
                ),
            ]),
        };
        // Zoom 17 over the zoom 14 tile: 2048 dots across, the number at its middle.
        let vis = VisibleTile {
            x: 0,
            y: 0,
            z: 14,
            pos_x: -704.0,
            pos_y: -704.0,
            size: 2048.0,
        };
        let layer = |name: &str, f| LayerData {
            name: name.to_string(),
            extent: 4096,
            features: vec![f],
            rules: None,
        };
        let tile = TileData {
            vis,
            layers: vec![layer("housenumber", &far), layer("housenumber", &number)],
            roads: Some(&roads),
        };
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 640, 640);
        let center = LonLat { lon: 0.0, lat: 0.0 };
        let frame = renderer
            .draw(&[tile], 17.0, center, &[], None)
            .expect("frame");
        let street = |text: &str| {
            let l = frame.labels.iter().find(|l| l.text == text).expect(text);
            l.street.clone()
        };
        assert_eq!(street("1600").as_deref(), Some("Pennsylvania Avenue"));
        assert_eq!(street("77"), None);
    }

    /// Road names go along their roads, the long one more than once,
    /// and no name covers another or a place's.
    #[test]
    fn road_names_follow_their_roads_and_cover_no_other_name() {
        use crate::map::tile::Props;

        use crate::map::render::picture::Shape;
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::TilePoint;

        let feature = |layer: &str, props: &[(&str, &str)], points: Vec<(i16, i16)>| {
            let props = props
                .iter()
                .map(|&(k, v)| (Arc::from(k), PropertyValue::String(Arc::from(v))))
                .collect::<Props>();
            Feature {
                layer_name: Arc::from(layer),
                properties: Arc::new(props),
                min_x: 0.0,
                max_x: 4096.0,
                min_y: 0.0,
                max_y: 4096.0,
                points: Arc::new(vec![
                    points
                        .into_iter()
                        .map(|(x, y)| TilePoint { x, y })
                        .collect(),
                ]),
            }
        };
        // A dot is 4 tile units: the long road is on row 25, the upright
        // one in column 100.
        let long = feature(
            "transportation_name",
            &[("class", "primary"), ("name", "Long Avenue")],
            vec![(0, 402), (1920, 402)],
        );
        let side = feature(
            "transportation_name",
            &[("class", "secondary"), ("name", "Side Street")],
            vec![(802, 0), (802, 960)],
        );
        // Places named where each road's name would go first.
        let place = feature(
            "place",
            &[("class", "city"), ("name", "Midtown")],
            vec![(16, 400)],
        );
        let uptown = feature(
            "place",
            &[("class", "city"), ("name", "Uptown")],
            vec![(800, 24)],
        );
        let vis = VisibleTile {
            x: 0,
            y: 0,
            z: 14,
            pos_x: 0.0,
            pos_y: 0.0,
            size: 1024.0,
        };
        let layer = |name: &str, features| LayerData {
            name: name.to_string(),
            extent: 4096,
            features,
            rules: None,
        };
        let tile = TileData {
            vis,
            layers: vec![
                layer("place", vec![&place, &uptown]),
                layer("transportation_name", vec![&long, &side]),
            ],
            roads: None,
        };
        let styler = Arc::new(Styler::new(
            crate::theme::ThemeId::Dark,
            crate::map::styler::Schema::OpenMapTiles,
        ));
        let mut renderer = whole(styler, 480, 240);
        let center = LonLat { lon: 0.0, lat: 0.0 };
        let frame = renderer
            .draw(&[tile], 16.0, center, &[], None)
            .expect("frame");

        let mut taken = HashSet::new();
        for shape in &renderer.picture.shapes {
            if let Shape::Text { text, x, y, .. } = shape {
                for (k, ch) in renderer.picture.text[text.clone()].chars().enumerate() {
                    let col = x / 2 + k;
                    assert!(taken.insert((col, y / 4)), "{ch} at {col}, {}", y / 4);
                }
            }
        }
        let cols = usize::from(frame.cols);
        let at = |c: usize, r: usize| frame.cells[r * cols + c].ch;
        let row: String = (0..cols).map(|c| at(c, 25)).collect();
        assert_eq!(row.find("Midtown"), Some(2 * '⠀'.len_utf8()), "{row}");
        assert!(row.matches("Long Avenue").count() >= 2, "{row}");
        let column: String = (0..usize::from(frame.rows)).map(|r| at(100, r)).collect();
        assert_eq!(column.chars().nth(1), Some('U'), "{column}");
        assert!(column.contains("Side Street"), "{column}");
        let count = |t: &str| frame.labels.iter().filter(|l| l.text == t).count();
        assert_eq!(count("Long Avenue"), row.matches("Long Avenue").count());
        assert!(count("Side Street") >= 1);
        assert!(
            frame
                .labels
                .iter()
                .all(|l| l.text != "Long Avenue" || l.row == 25)
        );
    }

    #[test]
    fn uncut_drops_the_edges_in_the_tiles_buffer() {
        let ring = [
            (-64, 10),
            (-64, 900),
            (500, 900),
            (500, 4160),
            (300, 4154),
            (9, 4160),
            (-64, 10),
        ]
        .map(|(x, y)| TilePoint { x, y });
        let runs: Vec<Vec<(i16, i16)>> = uncut(&ring, Some(4096))
            .map(|r| r.iter().map(|p| (p.x, p.y)).collect())
            .collect();
        assert_eq!(
            runs,
            [
                vec![(-64, 900), (500, 900), (500, 4160)],
                vec![(9, 4160), (-64, 10)]
            ]
        );
        let whole: Vec<usize> = uncut(&ring, None).map(<[_]>::len).collect();
        assert_eq!(whole, [ring.len()]);
        let inside = [(0, 0), (4096, 0), (4096, 4096), (0, 0)].map(|(x, y)| TilePoint { x, y });
        assert_eq!(uncut(&inside, Some(4096)).count(), 1);
    }

    /// A wood cut by its tile shows only its own boundary; the same
    /// path as a line is drawn whole.
    #[test]
    fn an_outlined_polygon_leaves_out_its_tiles_cut() {
        use crate::map::render::view::VisibleTile;
        use crate::map::tile::decode::{Feature, TilePoint};

        let draw = |kind: &str| {
            let ring = [
                (-64, -64),
                (2000, -64),
                (2000, 2000),
                (-64, 2000),
                (-64, -64),
            ]
            .map(|(x, y)| TilePoint { x, y })
            .to_vec();
            let mut props = Props::new();
            props.insert(Arc::from("$type"), PropertyValue::String(Arc::from(kind)));
            props.insert(Arc::from("class"), PropertyValue::String(Arc::from("wood")));
            let wood = Feature {
                layer_name: Arc::from("landcover"),
                properties: Arc::new(props),
                points: Arc::new(vec![ring]),
                min_x: 0.0,
                max_x: 0.0,
                min_y: 0.0,
                max_y: 0.0,
            };
            let tile = TileData {
                roads: None,
                vis: VisibleTile {
                    x: 0,
                    y: 0,
                    z: 14,
                    pos_x: 100.0,
                    pos_y: 100.0,
                    size: 256.0,
                },
                layers: vec![LayerData {
                    name: "landcover".to_string(),
                    extent: 4096,
                    features: vec![&wood],
                    rules: None,
                }],
            };
            let styler = Arc::new(Styler::new(
                crate::theme::ThemeId::Dark,
                crate::map::styler::Schema::OpenMapTiles,
            ));
            let frame = whole(styler, 320, 320)
                .draw(
                    &[tile],
                    14.0,
                    crate::geo::LonLat { lon: 0.0, lat: 0.0 },
                    &[],
                    None,
                )
                .expect("frame");
            // Cut edges at pixel 96 (cell row 24, column 48), the
            // wood's own at pixel 225 (cell row 56, column 112).
            let dots = |cells: &mut dyn Iterator<Item = (usize, usize)>| {
                cells
                    .filter(|&(c, r)| frame.cells[r * frame.cols as usize + c].ch != '⠀')
                    .count()
            };
            (
                dots(&mut (56..108).map(|c| (c, 24))) + dots(&mut (26..54).map(|r| (48, r))),
                dots(&mut (56..108).map(|c| (c, 56))) + dots(&mut (26..54).map(|r| (112, r))),
            )
        };
        let (cut, own) = draw("Polygon");
        assert_eq!(cut, 0);
        assert!(own > 70, "{own}");
        let (cut, own) = draw("LineString");
        assert!(cut > 70 && own > 70, "{cut} {own}");
    }
}
