//! Plugin-facing map API — the surface plugins use to interact with
//! the map during rendering.
//!
//! `MapApi` wraps the grid Lua draws into (the cells over the map), the
//! frame's flat projection or 3D lens, and the theme. Three kinds of call:
//!
//! - **World-space** (`point`, `label`, `push_polyline_overlay`, ...) —
//!   input is a `LonLat`; projection + clipping handled internally.
//! - **Screen-space** (`text_anchored`) — input is anchored to a corner
//!   of the visible map area; useful for chrome overlays (info bar,
//!   scale, attribution) that don't track world coordinates. `project`
//!   and `cursor_ll` map between the two.
//! - **Chrome visibility** (`show_ui`) — lets bundled UI plugins honor `--no-ui`.
//!
//! Internally world primitives route through [`Self::cell_for`]
//! which does projection + bounds-clip in one shot, so adding more
//! primitives (polygon fill, rotated marker, ...) reuses the same
//! gate.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use ttymap_engine::geo::{LonLat, MapProjection};
use ttymap_engine::ipc::encoded_len;
use ttymap_engine::map::View3d;
use ttymap_engine::map::render::frame::{FrameLabel, MapFrame};
use ttymap_engine::map::render::overlay::{Overlays, UserMark, UserPolyline};
use ttymap_engine::map::render::places::{Recent, SharedPlaces, place_at};
use ttymap_engine::map::render::street::Street;
use ttymap_engine::map::render::view3d::{Eye, Lens, Wall};
use ttymap_engine::theme::Color as PaletteColor;
use ttymap_tui::grid::Grid;
use ttymap_tui::theme::ui::palette_color;
use ttymap_tui::theme::{StyleKind, UiTheme};

use crate::plugin_stats::Drawn;

/// Where screen-space primitives like [`MapApi::text_anchored`] sit:
/// a corner, or centred at the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Bottom,
}

/// Anchored text, drawn after the marks of the frame.
pub struct AnchoredText {
    anchor: Anchor,
    rows_in: u16,
    text: String,
    fg: Color,
}

/// Draw what [`MapApi::text_anchored_front`] collected.
pub fn draw_front(texts: &[AnchoredText], grid: &mut Grid, map_area: Rect, theme: &UiTheme) {
    for t in texts {
        let style = Style::default().fg(t.fg).bg(theme.bg);
        draw_anchored(grid, map_area, t.anchor, t.rows_in, &t.text, style);
    }
}

/// A point in a frame's drawing; see [`MapApi::drawing`].
#[derive(Debug, Clone, Copy)]
pub struct Drawing {
    marks: u32,
    sink_lines: usize,
    sink_marks: usize,
}

pub struct MapApi<'a> {
    /// The cells this frame draws over the map.
    grid: &'a mut Grid,
    map_area: Rect,
    /// The flat map's projection; `None` over a 3D frame.
    proj: Option<MapProjection>,
    /// The 3D frame's screen to the ground and back; `None` when flat.
    lens: Option<Lens>,
    theme: &'a UiTheme,
    /// Centre of the rendered frame this API draws over. Distinct
    /// from `App`'s current `MapState::center` because the frame is
    /// a snapshot the render thread already produced — chrome
    /// (info bar) shows the displayed view's centre, not the
    /// in-flight target.
    frame_center: LonLat,
    /// Zoom level baked into the rendered frame, same caveat as
    /// `frame_center`.
    frame_zoom: f64,
    /// Heading of the rendered frame, same caveat.
    frame_heading: f64,
    /// The 3D camera the frame was drawn from, same caveat.
    frame_view3d: Option<View3d>,
    /// Credit for data in the frame besides the map tiles, same caveat.
    frame_credits: Option<String>,
    /// The names the engine wrote into the frame.
    frame_labels: &'a [FrameLabel],
    /// The names of places in the tiles about the frame's center.
    frame_places: &'a [SharedPlaces],
    /// The street at the frame's center.
    frame_street: Option<&'a Street>,
    /// The inset drawn with the frame.
    frame_inset: Option<&'a MapFrame>,
    /// Latest mouse cursor in absolute terminal cells. Surfaced
    /// here (in addition to `Context.cursor`) so per-frame Lua
    /// `on_tick` callbacks can reach it without the plugin stashing
    /// a copy in its own state.
    cursor: Option<(u16, u16)>,
    /// Whether always-on UI chrome should be painted this frame.
    /// User data overlays remain available when this is false.
    show_ui: bool,
    /// Polylines pushed by Lua plugins / components this frame, and
    /// over a 3D frame their points and labels too. Drained by `App`
    /// after `ui::compose` returns and bundled into the next
    /// `EngineCommand::Draw`.
    overlay_sink: &'a mut Overlays,
    /// Points and labels drawn this frame.
    marks: u32,
    /// Per [`Anchor`], the width of the widest text drawn on each row
    /// in from that corner so far this frame.
    anchored: [Vec<u16>; 5],
    /// Anchored text to draw over the marks, under the windows.
    chrome: Vec<AnchoredText>,
    front: Vec<AnchoredText>,
}

impl<'a> MapApi<'a> {
    pub fn new(
        grid: &'a mut Grid,
        map_area: Rect,
        frame: &'a MapFrame,
        theme: &'a UiTheme,
        cursor: Option<(u16, u16)>,
        overlay_sink: &'a mut Overlays,
    ) -> Self {
        Self::new_with_ui(grid, map_area, frame, theme, cursor, overlay_sink, true)
    }

    /// Build a per-frame map API with explicit always-on chrome visibility.
    pub fn new_with_ui(
        grid: &'a mut Grid,
        map_area: Rect,
        frame: &'a MapFrame,
        theme: &'a UiTheme,
        cursor: Option<(u16, u16)>,
        overlay_sink: &'a mut Overlays,
        show_ui: bool,
    ) -> Self {
        let proj = frame.view3d.is_none().then(|| {
            MapProjection::new(frame.center, frame.zoom, frame.cols, frame.rows)
                .with_view(frame.heading, frame.aspect)
        });
        let lens = frame
            .view3d
            .zip(frame.relief.clone())
            .map(|(view, relief)| Lens::new(frame.center, frame.zoom, view, relief));
        Self {
            grid,
            map_area,
            proj,
            lens,
            theme,
            frame_center: frame.center,
            frame_zoom: frame.zoom,
            frame_heading: frame.heading,
            frame_view3d: frame.view3d,
            frame_credits: frame.credits.clone(),
            frame_labels: &frame.labels,
            frame_places: &frame.places,
            frame_street: frame.street.as_ref(),
            frame_inset: frame.inset.as_deref(),
            cursor,
            show_ui,
            overlay_sink,
            marks: 0,
            anchored: Default::default(),
            chrome: Vec::new(),
            front: Vec::new(),
        }
    }

    /// An API over a screen with no map frame yet. World positions map
    /// to no cell; screen-space text still draws.
    pub fn without_frame(
        grid: &'a mut Grid,
        map_area: Rect,
        theme: &'a UiTheme,
        overlay_sink: &'a mut Overlays,
        show_ui: bool,
    ) -> Self {
        Self {
            grid,
            map_area,
            proj: None,
            lens: None,
            theme,
            frame_center: LonLat { lon: 0.0, lat: 0.0 },
            frame_zoom: 0.0,
            frame_heading: 0.0,
            frame_view3d: None,
            frame_credits: None,
            frame_labels: &[],
            frame_places: &[],
            frame_street: None,
            frame_inset: None,
            cursor: None,
            show_ui,
            overlay_sink,
            marks: 0,
            anchored: Default::default(),
            chrome: Vec::new(),
            front: Vec::new(),
        }
    }

    /// Ask the engine for `inset` with the next frame.
    pub fn set_inset(&mut self, inset: ttymap_engine::map::render::overlay::Inset) {
        self.overlay_sink.inset = Some(inset);
    }

    /// Paint the frame's inset with its top left at map cell
    /// `col, row`; false when the frame has none.
    pub fn draw_inset(&mut self, col: u16, row: u16) -> bool {
        let Some(inset) = self.frame_inset else {
            return false;
        };
        let a = self.map_area;
        let area = Rect::new(a.x + col, a.y + row, inset.cols, inset.rows).intersection(a);
        let mut cells = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(
            ttymap_tui::frame_widget::MapFrameWidget(inset),
            area,
            &mut cells,
        );
        self.grid.put_buffer(&cells);
        true
    }

    /// Centre coordinate of the rendered map snapshot — what the
    /// user is actually looking at this frame.
    pub fn center(&self) -> LonLat {
        self.frame_center
    }

    /// Zoom level baked into the rendered map snapshot.
    pub fn zoom(&self) -> f64 {
        self.frame_zoom
    }

    /// Heading of the rendered map snapshot, flat or 3D.
    pub fn heading(&self) -> f64 {
        self.frame_heading
    }

    /// The 3D camera of the rendered map snapshot; `None` when flat.
    pub fn view3d(&self) -> Option<View3d> {
        self.frame_view3d
    }

    /// Mouse cursor projected to world coordinates, or `None` when
    /// the cursor is outside the map area, over the 3D view's sky, or
    /// no mouse event has arrived yet. Convenience over
    /// [`cursor_ll`](Self::cursor_ll) — the cursor is already known to
    /// the API.
    pub fn cursor(&self) -> Option<LonLat> {
        self.ground_at(self.cursor_cell()?)
    }

    /// The map cell of the mouse cursor, counted from the map area's top
    /// left, or `None` when it is outside the map area or no mouse event
    /// has arrived yet.
    pub fn cursor_cell(&self) -> Option<(u16, u16)> {
        self.local(self.cursor?)
    }

    /// Width of the visible map area in terminal cells. Useful for
    /// chrome that scales with the canvas (e.g. the scale bar).
    pub fn area_width(&self) -> u16 {
        self.map_area.width
    }

    /// Height of the visible map area in terminal cells.
    pub fn area_height(&self) -> u16 {
        self.map_area.height
    }

    /// Metres of ground one terminal cell spans across the screen at
    /// the map center of the rendered snapshot, flat or 3D; for a 3D
    /// camera put at its eye, at the screen's center, `None` where that
    /// shows sky.
    pub fn meters_per_cell(&self) -> Option<f64> {
        match &self.lens {
            Some(lens) if lens.placed() => lens.eye_meters_per_cell(),
            lens => Some(
                ttymap_engine::map::camera::meters_per_cell(
                    self.frame_center.lat,
                    self.frame_zoom,
                    self.frame_view3d,
                ) * lens.as_ref().map_or(1.0, Lens::farther),
            ),
        }
    }

    /// Columns the widest text drawn so far this frame `rows_in` rows
    /// in from `anchor` takes; 0 if none.
    pub fn anchored_width(&self, anchor: Anchor, rows_in: u16) -> u16 {
        self.anchored[anchor as usize]
            .get(usize::from(rows_in))
            .copied()
            .unwrap_or(0)
    }

    /// Rows in from `anchor` down to the farthest text drawn there so
    /// far this frame; 0 if none.
    pub fn anchored_rows(&self, anchor: Anchor) -> u16 {
        u16::try_from(self.anchored[anchor as usize].len()).unwrap_or(u16::MAX)
    }

    /// Credit for data drawn in the frame besides the map tiles (the 3D
    /// terrain's elevation); `None` when there is none.
    pub fn credits(&self) -> Option<&str> {
        self.frame_credits.as_deref()
    }

    /// The place and station names the frame shows, in the order the
    /// engine placed them; each one's `col` / `row` is its map cell.
    pub fn labels(&self) -> &'a [FrameLabel] {
        self.frame_labels
    }

    /// Whether bundled always-on UI chrome should paint this frame.
    pub fn show_ui(&self) -> bool {
        self.show_ui
    }

    /// Active palette's `accent` colour.
    pub fn accent_color(&self) -> PaletteColor {
        palette_color(self.theme.accent)
    }

    /// The foreground of a style keyword as drawn on the map.
    pub fn style_color(&self, kind: StyleKind) -> PaletteColor {
        self.theme.style_color(kind)
    }

    /// The color a style keyword or `ttymap.opt.colors` name stands for
    /// in the active theme.
    pub fn named_color(&self, name: &str) -> Option<PaletteColor> {
        self.theme.named_color(name)
    }

    // ── Drawing primitives ──────────────────────────────────────────

    /// Plot a single-cell glyph at the given world coordinate. No-op
    /// when the point projects outside the visible map area. Over a 3D
    /// frame the engine draws it `alt` meters above the ground in the
    /// next frame.
    pub fn point(&mut self, ll: LonLat, alt: f32, glyph: char, fg: Color) {
        self.marks += 1;
        if self.mark_3d(ll, alt, glyph.to_string(), fg, 0) {
            return;
        }
        if let Some((x, y)) = self.cell_for(ll) {
            self.glyph_at(x, y, glyph, fg);
        }
    }

    fn glyph_at(&mut self, x: u16, y: u16, glyph: char, fg: Color) {
        let style = Style::default().fg(fg).bg(self.theme.bg);
        self.grid.set_char(x, y, glyph, style);
    }

    /// Draw a kept mark over the flat map.
    pub(crate) fn flat_mark(&mut self, mark: &UserMark) {
        let Some((x, y)) = self.cell_for(mark.at) else {
            return;
        };
        let fg = ttymap_tui::theme::ui::color(mark.color);
        match mark.skip {
            0 => self.glyph_at(x, y, mark.text.chars().next().unwrap_or(' '), fg),
            skip => self.text_at(x.saturating_add(skip.into()), y, &mark.text, fg),
        }
    }

    /// The theme the frame is drawn in.
    pub(crate) fn theme(&self) -> &UiTheme {
        self.theme
    }

    /// Queue a subpixel polyline for the next render frame. The line is
    /// drawn by the render thread on the same `BrailleBuffer` that holds
    /// tile features, so dots OR-merge with existing tile pixels and the
    /// overlay's `fg` wins where they overlap (`BrailleBuffer::set_pixel`
    /// does `pixel_buf |= bit; fg_buf = color`).
    ///
    /// Coords with fewer than 2 points are silently dropped — see the
    /// Lua-bridge filter in `ttymap-lua/src/api/draw.rs::polyline`.
    /// Off-canvas portions of the projected line are no-ops (Bresenham
    /// and `set_pixel`'s bounds check). `alts` (meters above the
    /// ground, one per coordinate, or empty) only matter in 3D; `halo`
    /// only on the flat map ([`UserPolyline::halo`]).
    pub fn push_polyline_overlay(
        &mut self,
        coords: Vec<LonLat>,
        alts: Vec<f32>,
        color: PaletteColor,
        halo: bool,
    ) {
        self.overlay_sink.lines.push(UserPolyline {
            coords,
            color,
            alts,
            halo,
        });
    }

    /// Over a 3D frame, hand a point or label to the engine and return
    /// true; `skip` is the cells between the point and the text.
    fn mark_3d(&mut self, at: LonLat, alt: f32, text: String, fg: Color, skip: u8) -> bool {
        if self.frame_view3d.is_none() {
            return false;
        }
        self.overlay_sink.marks.push(UserMark {
            at,
            alt,
            sea: false,
            text,
            color: palette_color(fg),
            skip,
        });
        true
    }

    /// Write `text` starting in the cell to the right of the
    /// projected point. Clips at the map area's right edge. No
    /// collision detection — overlapping labels overwrite each other
    /// in render order.
    ///
    /// Convention: leave a space between marker and label by placing
    /// the marker via `point` first; this method already skips the
    /// marker's own cell.
    ///
    /// CJK wide chars are placed correctly (each occupies two cells)
    /// because the underlying `set_stringn` consults
    /// `UnicodeWidthStr` rather than counting code points.
    ///
    /// Over a 3D frame the engine draws it, like [`Self::point`].
    pub fn label(&mut self, ll: LonLat, alt: f32, text: &str, fg: Color) {
        self.marks += 1;
        if self.mark_3d(ll, alt, text.to_string(), fg, 1) {
            return;
        }
        if let Some((x, y)) = self.cell_for(ll) {
            // Skip the marker cell itself.
            self.text_at(x.saturating_add(1), y, text, fg);
        }
    }

    /// Write `text` from the map cell (`col`, `row`), cut at the map's
    /// right edge; nothing outside it. `reversed` swaps the colours, as
    /// Vim shows a search match.
    pub fn text_at_cell(&mut self, col: u16, row: u16, text: &str, fg: Color, reversed: bool) {
        let a = self.map_area;
        if row >= a.height || col >= a.width {
            return;
        }
        let (col, row) = (a.x + col, a.y + row);
        self.marks += 1;
        self.text_at(col, row, text, fg);
        if reversed {
            let w = u16::try_from(text.width()).unwrap_or(u16::MAX);
            let cells = Rect::new(col, row, w, 1).intersection(a);
            self.grid
                .set_style(cells, Style::default().add_modifier(Modifier::REVERSED));
        }
    }

    /// Text in `fg` on the background, or over a 3D frame on the
    /// ground the frame drew under it.
    fn text_style(&self, fg: Color) -> Style {
        let style = Style::default().fg(fg);
        if self.frame_view3d.is_some() {
            style
        } else {
            style.bg(self.theme.bg)
        }
    }

    /// Write `text` from cell `label_start`, cut at the map's right edge.
    fn text_at(&mut self, label_start: u16, y: u16, text: &str, fg: Color) {
        let style = self.text_style(fg);
        let right_edge = self.map_area.x + self.map_area.width;
        if label_start >= right_edge {
            return;
        }
        let max_cells = (right_edge - label_start) as usize;
        // Truncate text to what fits in the remaining cells; the
        // truncation respects character boundaries (no partial CJK
        // half-cells written).
        let mut budget = max_cells;
        let mut end = 0;
        for (i, ch) in text.char_indices() {
            let w = ch.width().unwrap_or(0);
            if w > budget {
                break;
            }
            budget -= w;
            end = i + ch.len_utf8();
        }
        self.grid
            .set_stringn(label_start, y, &text[..end], max_cells, style);
    }

    /// Where the drawing stands, for [`Self::drawn_since`].
    pub fn drawing(&self) -> Drawing {
        Drawing {
            marks: self.marks,
            sink_lines: self.overlay_sink.lines.len(),
            sink_marks: self.overlay_sink.marks.len(),
        }
    }

    /// What was drawn since `at`, with the bytes it adds to the engine's
    /// next draw.
    pub fn drawn_since(&self, at: Drawing) -> Drawn {
        let lines = self
            .overlay_sink
            .lines
            .get(at.sink_lines..)
            .unwrap_or_default();
        let marks = self
            .overlay_sink
            .marks
            .get(at.sink_marks..)
            .unwrap_or_default();
        let bytes = if lines.is_empty() && marks.is_empty() {
            0
        } else {
            encoded_len(lines) + encoded_len(marks)
        };
        Drawn {
            marks: self.marks - at.marks,
            lines: u32::try_from(lines.len()).unwrap_or(u32::MAX),
            models: 0,
            bytes: u32::try_from(bytes).unwrap_or(u32::MAX),
        }
    }

    // ── Screen-space primitives ─────────────────────────────────────

    /// Write a single line of `text` anchored to a corner of the map
    /// area, offset `rows_in` rows from that corner toward the
    /// interior. Right-side anchors right-align; left-side anchors
    /// left-align. Truncated when the map area is too narrow.
    /// Its ground is the one of [`Self::text_at`].
    ///
    /// Used by chrome overlays (info bar in the top-right, scale bar
    /// in the bottom-left, attribution in the bottom-right) that
    /// don't track world coordinates. Drawn by [`Self::draw_chrome`],
    /// so over the marks of every plugin, whichever ticks first.
    pub fn text_anchored(&mut self, anchor: Anchor, rows_in: u16, text: &str, fg: Color) {
        self.note_anchored(anchor, rows_in, text);
        self.chrome.push(AnchoredText {
            anchor,
            rows_in,
            text: text.to_string(),
            fg,
        });
    }

    /// Draw the [`Self::text_anchored`] text so far, in the order it came.
    pub fn draw_chrome(&mut self) {
        for t in std::mem::take(&mut self.chrome) {
            let style = self.text_style(t.fg);
            draw_anchored(
                self.grid,
                self.map_area,
                t.anchor,
                t.rows_in,
                &t.text,
                style,
            );
        }
    }

    /// Like [`Self::text_anchored`], but drawn after all windows.
    pub fn text_anchored_front(&mut self, anchor: Anchor, rows_in: u16, text: &str, fg: Color) {
        self.note_anchored(anchor, rows_in, text);
        self.front.push(AnchoredText {
            anchor,
            rows_in,
            text: text.to_string(),
            fg,
        });
    }

    /// The text to draw after all windows.
    pub fn into_front(self) -> Vec<AnchoredText> {
        self.front
    }

    fn note_anchored(&mut self, anchor: Anchor, rows_in: u16, text: &str) {
        if text.is_empty() || rows_in >= self.map_area.height {
            return;
        }
        let row = usize::from(rows_in);
        let widths = &mut self.anchored[anchor as usize];
        if widths.len() <= row {
            widths.resize(row + 1, 0);
        }
        let cols = u16::try_from(text.width()).unwrap_or(u16::MAX);
        widths[row] = widths[row].max(cols);
    }

    /// The ground at the center of a map cell. `None` when the cell is
    /// outside the visible map area; in 3D also over the sky and, with
    /// terrain off, past where the near ground ends. Over the far terrain
    /// it answers though [`project`](Self::project) does not.
    pub fn ground_at(&self, (col, row): (u16, u16)) -> Option<LonLat> {
        if col >= self.map_area.width || row >= self.map_area.height {
            return None;
        }
        if let Some(lens) = &self.lens {
            return lens.ground(f32::from(col) * 2.0 + 1.0, f32::from(row) * 4.0 + 2.0);
        }
        self.proj.as_ref()?.cell_to_ll(col, row)
    }

    /// The map cell a point `alt` metres above the ground draws at, as `point` draws it there, or `None` when it falls
    /// outside the visible map area; in 3D also behind the camera and
    /// past where the near ground ends, unless `sea` puts `alt` above
    /// the sea as a mark with `sea` is drawn. The flat map ignores `alt`.
    /// Plugin-facing: lets a plugin hit-test the mouse cursor against
    /// its own markers in screen space (e.g. hover-to-select).
    /// With `occlude`, also `None` in 3D where terrain hides the point.
    pub fn project(&self, ll: LonLat, alt: f32, sea: bool, occlude: bool) -> Option<(u16, u16)> {
        let Some(lens) = &self.lens else {
            return self.local(self.cell_for(ll)?);
        };
        if occlude && lens.hidden(ll, alt, sea) {
            return None;
        }
        let (x, y) = lens.screen(ll, alt, sea)?;
        let (col, row) = ((x / 2.0) as u16, (y / 4.0) as u16);
        (col < self.map_area.width && row < self.map_area.height).then_some((col, row))
    }

    /// Metres above sea level of the terrain the 3D frame was drawn on
    /// at `ll`; `None` on the flat map and where the frame has none.
    pub fn elevation(&self, ll: LonLat) -> Option<f32> {
        self.lens.as_ref()?.elevation(ll)
    }

    /// The name of the place at `ll` from the frame's tiles; see
    /// [`place_at`].
    pub fn place(&self, ll: LonLat, recent: &mut Recent, now: f64) -> Option<String> {
        place_at(self.frame_places, ll, recent, now)
    }

    /// The street at the frame's center and its house number.
    pub fn street(&self) -> Option<&Street> {
        self.frame_street
    }

    /// The roof of the building the 3D frame drew over `ll`, in metres
    /// above sea: `Some(None)` over open ground, `None` where it has no
    /// buildings.
    pub fn roof(&self, ll: LonLat) -> Option<Option<f32>> {
        self.lens.as_ref()?.roof(ll)
    }

    /// The first building the 3D frame drew in the way of a path; see
    /// [`Lens::wall`].
    pub fn wall(
        &self,
        ll: LonLat,
        alt: f32,
        heading: f64,
        distance: f64,
        width: f64,
    ) -> Option<Option<Wall>> {
        self.lens.as_ref()?.wall(ll, alt, heading, distance, width)
    }

    /// Where the 3D frame's camera stands; `None` on the flat map.
    pub fn eye(&self) -> Option<Eye> {
        self.lens.as_ref().map(Lens::eye)
    }

    /// An absolute terminal cell relative to the map area, if inside it.
    fn local(&self, (x, y): (u16, u16)) -> Option<(u16, u16)> {
        let col = x.checked_sub(self.map_area.x)?;
        let row = y.checked_sub(self.map_area.y)?;
        (col < self.map_area.width && row < self.map_area.height).then_some((col, row))
    }

    // ── Internal: project + clip in one place ───────────────────────

    /// Project a world coordinate into terminal-cell space and clip
    /// against [`Self::map_area`]. Returns `None` when the point
    /// falls outside the visible map area; otherwise returns the
    /// absolute (`x`, `y`) cell to write to in the grid.
    fn cell_for(&self, ll: LonLat) -> Option<(u16, u16)> {
        let (col, row) = self.proj.as_ref()?.ll_to_cell(ll)?;
        if col >= self.map_area.width || row >= self.map_area.height {
            return None;
        }
        Some((self.map_area.x + col, self.map_area.y + row))
    }
}

fn draw_anchored(
    grid: &mut Grid,
    map_area: Rect,
    anchor: Anchor,
    rows_in: u16,
    text: &str,
    style: Style,
) {
    if map_area.is_empty() || rows_in >= map_area.height {
        return;
    }
    let row = match anchor {
        Anchor::TopLeft | Anchor::TopRight => map_area.y + rows_in,
        Anchor::BottomLeft | Anchor::BottomRight | Anchor::Bottom => {
            map_area.bottom() - 1 - rows_in
        }
    };
    // Display columns (a CJK character is 2), so that right-aligned
    // Japanese doesn't slide off the edge.
    let width = u16::try_from(text.width())
        .unwrap_or(u16::MAX)
        .min(map_area.width);
    let x = match anchor {
        Anchor::TopLeft | Anchor::BottomLeft => map_area.x,
        Anchor::TopRight | Anchor::BottomRight => map_area.right() - width,
        Anchor::Bottom => map_area.x + (map_area.width - width) / 2,
    };
    let rect = Rect::new(x, row, width, 1).intersection(grid.area());
    let grounds: Vec<_> = rect.columns().map(|c| grid.bg(c.x, row)).collect();
    grid.cover(rect);
    grid.set_stringn(x, row, text, width.into(), style);
    if style.bg.is_none() {
        for (c, bg) in rect.columns().zip(grounds) {
            grid.set_bg(c.x, row, bg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;
    use ratatui::buffer::Buffer;
    use ttymap_engine::map::View3d;
    use ttymap_engine::map::render::frame::MapFrame;
    use ttymap_engine::theme::Indexed;
    use ttymap_tui::theme::DARK;
    use ttymap_tui::theme::UiTheme;

    #[test]
    fn labels_are_at_map_cells() {
        let area = Rect::new(3, 2, 20, 6);
        let mut buf = crate::test_support::Canvas::new(Rect::new(0, 0, 23, 8));
        let mut frame = MapFrame::new(Vec::new(), 20, 6);
        frame.labels = vec![FrameLabel {
            street: None,
            text: "新宿".into(),
            col: 4,
            row: 1,
            ll: LonLat {
                lon: 139.7,
                lat: 35.69,
            },
            kind: "station".into(),
            color: PaletteColor::Indexed(214),
        }];
        let theme = UiTheme::from_palette(&DARK);
        let mut sink = Overlays::default();
        let api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let got: Vec<_> = api
            .labels()
            .iter()
            .map(|l| (l.text.as_str(), l.col, l.row))
            .collect();
        assert_eq!(got, vec![("新宿", 4, 1)]);
    }

    #[test]
    fn text_at_counts_from_the_map_area() {
        let area = Rect::new(3, 2, 10, 4);
        let mut buf = crate::test_support::Canvas::new(Rect::new(0, 0, 13, 6));
        let frame = MapFrame::new(Vec::new(), 10, 4);
        let theme = UiTheme::from_palette(&DARK);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_at_cell(0, 0, "AB", Color::Indexed(9), false);
        api.text_at_cell(10, 0, "C", Color::Indexed(9), false);
        drop(api);
        buf.show();
        assert_eq!(buf[(3, 2)].symbol(), "A");
        assert_eq!(buf[(4, 2)].symbol(), "B");
        assert!(
            (0..13).all(|x| buf[(x, 0)].symbol() == " "),
            "nothing above the map"
        );
    }

    #[test]
    fn window_style_keywords_color_the_map() {
        let (mut buf, area, frame, _) = fixture(4, 2);
        let theme = UiTheme::from_palette(&ttymap_tui::theme::BRIGHT);
        let mut sink = Overlays::default();
        let api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let p = &ttymap_tui::theme::BRIGHT;
        for (kind, expected) in [
            (StyleKind::Accent, p.accent),
            (StyleKind::AccentAlt, p.accent_alt),
            (StyleKind::Highlight, p.accent_alt),
            (StyleKind::Link, p.accent_alt),
            (StyleKind::Selected, p.focus),
            (StyleKind::Road, p.road_motorway),
            (StyleKind::Body, p.fg),
        ] {
            assert_eq!(api.style_color(kind), expected, "{kind:?}");
        }
    }

    #[test]
    fn label_writes_chars_starting_after_marker() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.label(LonLat { lon: 0.0, lat: 0.0 }, 0.0, "AB", Color::Reset);
        // Marker cell stays untouched; label writes the next two cells.
        // We don't know the exact projected column without re-running
        // the projection, so just confirm SOMETHING was written —
        // count non-default symbols on the row.
        let row = area.height / 2;
        let written: usize = (0..area.width)
            .filter(|&x| {
                buf.show();
                let cell = &buf[(x, row)];
                let s = cell.symbol();
                s == "A" || s == "B"
            })
            .count();
        assert_eq!(written, 2, "label should write both characters");
    }

    #[test]
    fn label_off_map_is_noop() {
        let (mut buf, area, frame, theme) = fixture(10, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        // Far-off coordinate that won't project into the canvas.
        api.label(
            LonLat {
                lon: 179.0,
                lat: 89.0,
            },
            0.0,
            "X",
            Color::Reset,
        );
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                assert_eq!(buf[(x, y)].symbol(), " ");
            }
        }
    }

    fn text_at_row(buf: &Buffer, area: Rect, row: u16) -> String {
        (0..area.width)
            .map(|x| buf[(area.x + x, area.y + row)].symbol())
            .collect()
    }

    #[test]
    fn text_anchored_top_right_writes_at_right_edge() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored(Anchor::TopRight, 0, "ABC", Color::Reset);
        api.draw_chrome();
        buf.show();
        let line = text_at_row(&buf, area, 0);
        assert!(
            line.ends_with("ABC"),
            "TopRight should land at right edge, got {line:?}"
        );
        assert!(
            !line.starts_with("ABC"),
            "TopRight should not be left-aligned, got {line:?}"
        );
    }

    #[test]
    fn text_anchored_bottom_left_writes_at_left_edge_last_row() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored(Anchor::BottomLeft, 0, "XY", Color::Reset);
        api.draw_chrome();
        buf.show();
        let last_row = text_at_row(&buf, area, area.height - 1);
        assert!(
            last_row.starts_with("XY"),
            "BottomLeft, rows_in=0 should hit the very bottom row, got {last_row:?}"
        );
    }

    #[test]
    fn text_over_a_3d_frame_keeps_the_ground_drawn_under_it() {
        let (mut buf, area, mut frame, theme) = fixture(20, 5);
        let ground = Color::Indexed(60);
        for view3d in [
            Some(View3d {
                heading: 0.0,
                pitch: 20.0,
                alt: None,
                ..View3d::default()
            }),
            None,
        ] {
            buf.set_style(area, Style::default().bg(ground));
            frame.view3d = view3d;
            let mut sink = Overlays::default();
            let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
            api.text_anchored(Anchor::BottomRight, 0, "XY", Color::Reset);
            api.text_at_cell(0, 0, "AB", Color::Reset, false);
            api.draw_chrome();
            let want = if view3d.is_some() { ground } else { theme.bg };
            buf.show();
            assert_eq!([buf[(19, 4)].bg, buf[(0, 0)].bg], [want; 2], "{view3d:?}");
        }
    }

    #[test]
    fn text_anchored_rows_in_offsets_from_corner() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        // Row 2 from the top-left corner should be the third row.
        api.text_anchored(Anchor::TopLeft, 2, "Q", Color::Reset);
        api.draw_chrome();
        buf.show();
        assert_eq!(buf[(area.x, area.y + 2)].symbol(), "Q");
    }

    #[test]
    fn text_anchored_cjk_right_aligns_by_display_width() {
        // Each CJK char is 2 cells wide, so "千代田" occupies 6 cells.
        // Right-aligned in a 20-column area, the first char should
        // start at column 14, not column 17 (which is what naive
        // chars().count() arithmetic would produce).
        let (mut buf, area, frame, theme) = fixture(20, 1);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored(Anchor::TopRight, 0, "千代田", Color::Reset);
        api.draw_chrome();
        buf.show();
        assert_eq!(buf[(14, 0)].symbol(), "千");
        assert_eq!(buf[(16, 0)].symbol(), "代");
        assert_eq!(buf[(18, 0)].symbol(), "田");
    }

    #[test]
    fn text_anchored_too_deep_is_noop() {
        let (mut buf, area, frame, theme) = fixture(20, 3);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        // rows_in == height should be rejected (no row to land on).
        api.text_anchored(Anchor::TopLeft, 3, "Q", Color::Reset);
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                assert_eq!(buf[(x, y)].symbol(), " ");
            }
        }
    }

    #[test]
    fn anchored_rows_counts_drawn_text() {
        let (mut buf, area, frame, theme) = fixture(20, 15);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored(Anchor::TopLeft, 3, "x", Color::Reset);
        api.text_anchored(Anchor::TopRight, 5, "", Color::Reset);
        api.text_anchored(Anchor::TopRight, 15, "below the map", Color::Reset);
        assert_eq!(api.anchored_rows(Anchor::TopRight), 0);
        api.text_anchored(Anchor::TopRight, 11, "x", Color::Reset);
        api.text_anchored(Anchor::TopRight, 0, "x", Color::Reset);
        assert_eq!(api.anchored_rows(Anchor::TopRight), 12);
        assert_eq!(api.anchored_rows(Anchor::TopLeft), 4);
        assert_eq!(api.anchored_rows(Anchor::BottomRight), 0);
    }

    #[test]
    fn anchored_width_counts_one_row() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored(Anchor::BottomLeft, 1, "above the last row", Color::Reset);
        api.text_anchored(Anchor::BottomRight, 0, "right", Color::Reset);
        assert_eq!(api.anchored_width(Anchor::BottomLeft, 0), 0);
        api.text_anchored(Anchor::BottomLeft, 0, "© OSM", Color::Reset);
        api.text_anchored(Anchor::BottomLeft, 0, "東京", Color::Reset);
        assert_eq!(api.anchored_width(Anchor::BottomLeft, 0), 5);
        assert_eq!(api.anchored_width(Anchor::BottomLeft, 1), 18);
        assert_eq!(api.anchored_width(Anchor::BottomRight, 0), 5);
        assert_eq!(api.anchored_width(Anchor::BottomLeft, 9), 0);
    }

    #[test]
    fn meters_per_cell_follows_the_frames_camera() {
        let (mut buf, area, mut frame, theme) = fixture(20, 5);
        frame.center = LonLat {
            lon: 13.4,
            lat: 52.5,
        };
        frame.zoom = 12.5;
        let flat = ttymap_engine::map::camera::meters_per_cell(52.5, 12.5, None);
        let mut sink = Overlays::default();
        let api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        assert_eq!(api.meters_per_cell(), Some(flat));
        let view = View3d {
            heading: 40.0,
            pitch: 20.0,
            alt: None,
            ..View3d::default()
        };
        frame.view3d = Some(view);
        let api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let tilted = ttymap_engine::map::camera::meters_per_cell(52.5, 12.5, Some(view));
        assert_eq!(api.meters_per_cell(), Some(tilted));
        assert!(tilted > flat);
    }

    #[test]
    fn front_text_stays_in_the_map() {
        let (mut buf, _, frame, theme) = fixture(20, 6);
        let area = Rect::new(2, 1, 10, 3);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored_front(Anchor::BottomRight, 0, "wider than the map", Color::Reset);
        api.text_anchored_front(Anchor::BottomRight, 3, "past the top", Color::Reset);
        api.text_anchored_front(Anchor::TopRight, 1, "東京東京東京", Color::Reset);
        let front = api.into_front();
        buf.show();
        assert!(
            (0..6).all(|y| text_at_row(&buf, buf.area, y).trim().is_empty()),
            "nothing is drawn yet"
        );
        draw_front(&front, &mut buf.grid, area, &theme);
        buf.show();
        assert_eq!(text_at_row(&buf, buf.area, 3).trim_end(), "  wider than");
        assert_eq!(buf[(12, 3)].symbol(), " ");
        assert_eq!(text_at_row(&buf, buf.area, 1).trim(), "");
        assert_eq!(buf[(10, 2)].symbol(), "東");
        assert_eq!(buf[(12, 2)].symbol(), " ");
    }

    #[test]
    fn front_text_replaces_a_wide_character_it_half_covers() {
        let (mut buf, area, frame, theme) = fixture(10, 1);
        buf.set_string(0, 0, "あいうえお", Style::default());
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        api.text_anchored_front(Anchor::TopRight, 0, "abc", Color::Reset);
        let front = api.into_front();
        draw_front(&front, &mut buf.grid, area, &theme);
        buf.show();
        assert_eq!(buf[(4, 0)].symbol(), "う");
        assert_eq!(buf[(6, 0)].symbol(), " ", "half of え is gone");
        assert_eq!(buf[(7, 0)].symbol(), "a");
    }

    #[test]
    fn push_polyline_overlay_appends_to_sink() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        {
            let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
            api.push_polyline_overlay(
                vec![LonLat { lon: 0.0, lat: 0.0 }, LonLat { lon: 1.0, lat: 1.0 }],
                Vec::new(),
                Indexed(42),
                true,
            );
        }
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(sink.lines[0].coords.len(), 2);
        assert_eq!(sink.lines[0].color, Indexed(42));
    }

    #[test]
    fn flat_points_and_labels_draw_here() {
        let (mut buf, area, frame, theme) = fixture(20, 5);
        let mut sink = Overlays::default();
        {
            let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
            let center = LonLat { lon: 0.0, lat: 0.0 };
            api.point(center, 1000.0, 'X', Color::Reset);
            api.label(center, 1000.0, "AB", Color::Reset);
        }
        assert!(sink.marks.is_empty());
        buf.show();
        let drawn: String = (0..area.height)
            .map(|y| text_at_row(&buf, area, y))
            .collect();
        assert_eq!(drawn.trim(), "XAB");
    }

    /// On a turned flat map, `project` and `cursor` agree, and a point
    /// in the direction the map faces draws above the center.
    #[test]
    fn project_and_cursor_follow_a_turned_map() {
        let (_, area, mut frame, theme) = fixture(60, 20);
        let mut buf = crate::test_support::Canvas::new(Rect::new(0, 0, 70, 25));
        let area = Rect::new(5, 3, area.width, area.height);
        frame.center = LonLat {
            lon: 139.76,
            lat: 35.68,
        };
        frame.zoom = 12.0;
        for heading in [0.0, 30.0, 90.0, 200.0] {
            frame.heading = heading;
            let mut sink = Overlays::default();
            let api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
            for col in 0..area.width {
                for row in 0..area.height {
                    let ll = api.ground_at((col, row)).expect("on the map");
                    assert_eq!(
                        api.project(ll, 0.0, false, false),
                        Some((col, row)),
                        "{heading} {col},{row}"
                    );
                }
            }
            let (s, c) = heading.to_radians().sin_cos();
            let ahead = LonLat {
                lon: frame.center.lon + 0.01 * s / frame.center.lat.to_radians().cos(),
                lat: frame.center.lat + 0.01 * c,
            };
            let (col, row) = api.project(ahead, 500.0, false, false).expect("on screen");
            assert!(
                (i32::from(col) - 30).abs() <= 1 && row < 10,
                "{heading}: {col},{row}"
            );
        }
    }

    /// Over a 3D frame, every cell with ground under it maps back to
    /// itself, the sky has none, and altitude raises a point.
    #[test]
    fn project_and_cursor_follow_the_3d_camera() {
        let (_, area, mut frame, theme) = fixture(100, 30);
        let mut buf = crate::test_support::Canvas::new(Rect::new(0, 0, 110, 35));
        let area = Rect::new(4, 2, area.width, area.height);
        frame.center = LonLat {
            lon: 139.76,
            lat: 35.68,
        };
        frame.zoom = 15.0;
        frame.relief = Some(std::sync::Arc::new(
            ttymap_engine::map::render::view3d::Relief::new(200, 120, 3.0, 0.0),
        ));
        for (heading, pitch) in [(0.0, 35.0), (75.0, 14.0), (210.0, 60.0)] {
            frame.view3d = Some(View3d {
                heading,
                pitch,
                alt: None,
                ..View3d::default()
            });
            let mut sink = Overlays::default();
            let api = MapApi::new(&mut buf.grid, area, &frame, &theme, Some((3, 2)), &mut sink);
            assert_eq!(api.cursor_cell(), None, "left of the map");
            let mut ground = 0;
            for col in 0..area.width {
                for row in 0..area.height {
                    let Some(ll) = api.ground_at((col, row)) else {
                        continue;
                    };
                    ground += 1;
                    assert_eq!(
                        api.project(ll, 0.0, false, false),
                        Some((col, row)),
                        "{heading} {col},{row}"
                    );
                }
            }
            assert!(ground > 1000, "{heading}: {ground}");
            if pitch < 20.0 {
                assert_eq!(api.ground_at((50, 0)), None, "sky");
            }
            let (col, row) = api
                .project(frame.center, 0.0, false, false)
                .expect("center");
            assert_eq!(col, 50);
            let (high_col, high_row) = api
                .project(frame.center, 300.0, false, false)
                .expect("raised");
            assert_eq!(high_col, col);
            assert!(high_row < row, "{heading}: {high_row} vs {row}");
            assert_eq!(
                api.project(frame.center, 300.0, true, false),
                Some((high_col, high_row)),
                "the sea under flat ground"
            );
        }
    }

    #[test]
    fn a_3d_frame_hands_world_drawing_to_the_engine() {
        let (mut buf, area, mut frame, theme) = fixture(20, 5);
        frame.view3d = Some(View3d {
            heading: 0.0,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        });
        let mut sink = Overlays::default();
        let center = LonLat { lon: 0.0, lat: 0.0 };
        {
            let mut api = MapApi::new(
                &mut buf.grid,
                area,
                &frame,
                &theme,
                Some((10, 2)),
                &mut sink,
            );
            assert_eq!(
                api.project(center, 0.0, false, false),
                None,
                "no relief, no lens"
            );
            assert_eq!(api.cursor(), None);
            assert_eq!(api.cursor_cell(), Some((10, 2)), "area at 0, 0");
            api.point(center, 0.0, 'X', Color::Indexed(9));
            api.label(center, 250.0, "AB", Color::Indexed(10));
            let line = vec![center, LonLat { lon: 1.0, lat: 1.0 }];
            api.push_polyline_overlay(line, vec![0.0, 100.0], Indexed(42), true);
            api.text_anchored(Anchor::TopLeft, 0, "Q", Color::Reset);
            api.draw_chrome();
        }
        let marks: Vec<_> = sink
            .marks
            .iter()
            .map(|m| (m.text.as_str(), m.alt, m.color, m.skip))
            .collect();
        assert_eq!(
            marks,
            [("X", 0.0, Indexed(9), 0), ("AB", 250.0, Indexed(10), 1)]
        );
        assert_eq!(sink.lines[0].alts, [0.0, 100.0]);
        buf.show();
        let drawn: String = (0..area.height)
            .map(|y| text_at_row(&buf, area, y))
            .collect();
        assert_eq!(drawn.trim(), "Q", "only the screen-anchored text is drawn");
    }
}
