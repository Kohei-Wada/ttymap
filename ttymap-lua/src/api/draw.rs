//! The per-frame `map` table handed to `on_tick` callbacks.
//!
//! [`make_map_table`] builds it inside `Lua::scope`. Drawing primitives
//! (`point`, `label`, `text_anchored`, `polyline`) plus read-only frame
//! state (`camera`, `area_width`, `show_ui`, `cursor`) plus theme
//! accessors. `MapApi` carries a non-`'static` lifetime so we can't use
//! `Scope::create_userdata_ref_mut`; instead the per-frame table wraps
//! `scope.create_function` closures over a `RefCell` of the `MapApi`
//! ref.
//!
//! Color args: `point` / `label` / `polyline` / `text_anchored`
//! accept a theme-aware keyword (`"body"` | `"accent"` |
//! `"accent_alt"` | `"muted"` | `"road"`, or any `ttymap.opt.colors` name),
//! a direct xterm-256 integer index (0..=255) or `"#rrggbb"`.

use std::cell::RefCell;
use std::collections::HashMap;

use mlua::{Lua, Scope, Table};

use super::args::{self, check_keys, check_opts};
use super::map::camera_table;
use crate::MapApi;
use crate::map_api::Anchor;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::places::Recent;
use ttymap_engine::theme::{Color, Indexed};
use unicode_width::UnicodeWidthStr;

/// Build the Lua-facing `map` table for a single per-frame `on_tick`
/// call. The closures borrow `cell` for `'scope`; once the host's
/// `Lua::scope` returns the closures are dropped and the borrow is
/// released, so it's safe to take the ratatui buffer back out.
/// The names `map:place` gave lately, by the line that asked and the
/// point it asked about last, so they stay put.
struct PlaceMemory {
    start: std::time::Instant,
    sites: HashMap<String, Vec<(LonLat, Recent)>>,
}

/// Lines asking `map:place` remembered at once, and points for each.
const PLACE_SITES: usize = 32;
/// Metres from the point a line asked about last within which a point
/// is taken to be the same one moved.
const PLACE_NEAR_M: f64 = 2_000.0;

pub(crate) fn make_map_table<'scope, 'lua_scope>(
    lua: &Lua,
    scope: &'scope Scope<'scope, 'lua_scope>,
    cell: &'scope RefCell<&mut MapApi<'_>>,
) -> mlua::Result<Table>
where
    'lua_scope: 'scope,
{
    let table = lua.create_table()?;
    table.set(
        "point",
        scope.create_function(|lua, args| point(lua, cell, args))?,
    )?;
    table.set(
        "label",
        scope.create_function(|lua, args| label(lua, cell, args))?,
    )?;
    table.set(
        "text_at",
        scope.create_function(|lua, args| text_at(lua, cell, args))?,
    )?;
    table.set(
        "text_anchored",
        scope.create_function(|lua, args| text_anchored(lua, cell, args))?,
    )?;
    table.set(
        "polyline",
        scope.create_function(|lua, args| polyline(lua, cell, args))?,
    )?;
    table.set(
        "arc",
        scope.create_function(|lua, args| arc(lua, cell, args))?,
    )?;
    table.set(
        "camera",
        scope.create_function(|lua, _: mlua::Table| {
            let p = cell.borrow();
            camera_table(
                lua,
                p.center(),
                p.zoom(),
                p.heading(),
                p.view3d(),
                p.view3d().is_some(),
            )
        })?,
    )?;
    table.set(
        "area_width",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().area_width()))?,
    )?;
    // `map:inset{ lon, lat, zoom, heading, cols, rows }` — a small flat
    // map of the coast, rivers and large roads, drawn with the next frame.
    table.set(
        "inset",
        scope.create_function(|_, (_, spec): (mlua::Table, mlua::Table)| {
            let inset = ttymap_engine::map::render::overlay::Inset {
                center: LonLat {
                    lon: spec.get("lon")?,
                    lat: spec.get("lat")?,
                },
                zoom: spec.get("zoom")?,
                heading: spec.get::<Option<f64>>("heading")?.unwrap_or(0.0),
                cols: spec.get("cols")?,
                rows: spec.get("rows")?,
            };
            cell.borrow_mut().set_inset(inset);
            Ok(())
        })?,
    )?;
    // `map:draw_inset(col, row) -> bool` — paint this frame's inset
    // with its top left at that cell.
    table.set(
        "draw_inset",
        scope.create_function(|_, (_, col, row): (mlua::Table, u16, u16)| {
            Ok(cell.borrow_mut().draw_inset(col, row))
        })?,
    )?;
    table.set(
        "area_height",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().area_height()))?,
    )?;
    // `map:meters_per_cell() -> number?` — ground metres one terminal
    // cell spans across the screen at the frame's center (the 3D pivot,
    // or for an eye the ground it looks at), nil where that is sky.
    table.set(
        "meters_per_cell",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().meters_per_cell()))?,
    )?;
    // `map:anchored_width(anchor, rows_in) -> integer` — width of the
    // widest text drawn so far this frame `rows_in` rows in from the
    // corner `anchor`.
    table.set(
        "anchored_width",
        scope.create_function(
            |_, (_, anchor, rows_in): (mlua::Table, mlua::String, u16)| {
                let anchor = anchor_from_str("anchored_width", &anchor)?;
                Ok(cell.borrow().anchored_width(anchor, rows_in))
            },
        )?,
    )?;
    // `map:anchored_rows(anchor) -> integer` — rows in from the corner
    // `anchor` down to the farthest text drawn there so far this frame.
    table.set(
        "anchored_rows",
        scope.create_function(|_, (_, anchor): (mlua::Table, mlua::String)| {
            let anchor = anchor_from_str("anchored_rows", &anchor)?;
            Ok(cell.borrow().anchored_rows(anchor))
        })?,
    )?;
    table.set(
        "show_ui",
        scope.create_function(|_, _: mlua::Table| Ok(cell.borrow().show_ui()))?,
    )?;
    // `map:credits() -> string | nil` — credit for data in this frame
    // besides the map tiles (the 3D terrain), for the attribution line.
    table.set(
        "credits",
        scope
            .create_function(|_, _: mlua::Table| Ok(cell.borrow().credits().map(str::to_string)))?,
    )?;
    // `map:labels() -> { {text, lon, lat, col, row, kind, color, street?}, ... }` —
    // the names the frame shows, in 2D and 3D, at their map cells.
    table.set(
        "labels",
        scope.create_function(|lua, _: mlua::Table| {
            let p = cell.borrow();
            let labels = p.labels();
            let out = lua.create_table_with_capacity(labels.len(), 0)?;
            for (i, l) in labels.iter().enumerate() {
                let t = lua.create_table_with_capacity(0, 8)?;
                t.raw_set("text", l.text.as_str())?;
                t.raw_set("lon", l.ll.lon)?;
                t.raw_set("lat", l.ll.lat)?;
                t.raw_set("col", l.col)?;
                t.raw_set("row", l.row)?;
                t.raw_set("kind", l.kind.as_str())?;
                t.raw_set("street", l.street.as_deref())?;
                match l.color {
                    Indexed(i) => t.raw_set("color", i)?,
                    Color::Rgb([r, g, b]) => {
                        t.raw_set("color", format!("#{r:02x}{g:02x}{b:02x}"))?
                    }
                }
                out.raw_set(i + 1, t)?;
            }
            Ok(out)
        })?,
    )?;
    // `map:cursor() -> lon, lat | nil, nil` — returns two values so
    // a plugin can `local lon, lat = map:cursor() if lon then ... end`
    // without unwrapping a tuple. `Option<(f64,f64)>` doesn't satisfy
    // mlua's `IntoLuaMulti`, hence the pair of `Option<f64>`.
    table.set(
        "cursor",
        scope.create_function(|_, _: mlua::Table| match cell.borrow().cursor() {
            Some(ll) => Ok((Some(ll.lon), Some(ll.lat))),
            None => Ok((None, None)),
        })?,
    )?;
    // `map:cursor_cell() -> col, row | nil, nil` — the map cell of the
    // mouse cursor while it is over the map, also over the
    // 3D view's sky, where `cursor` has no ground.
    table.set(
        "cursor_cell",
        scope.create_function(|_, _: mlua::Table| match cell.borrow().cursor_cell() {
            Some((c, r)) => Ok((Some(c), Some(r))),
            None => Ok((None, None)),
        })?,
    )?;
    // `map:project(lon, lat, opts?) -> col, row | nil, nil` — the map
    // cell a world coordinate draws at, `opts.alt`
    // metres above the ground as `point` draws it, above the sea with
    // `opts.sea` as a mark with `sea` draws it (nil when off the
    // visible map area, or in 3D behind the camera; with `opts.occlude`
    // also where terrain hides it). For screen-space
    // hit-testing, e.g. matching `map:cursor_cell()` against plugin
    // markers.
    table.set(
        "project",
        scope.create_function(
            |_, (_self, lon, lat, opts): (mlua::Table, f64, f64, Option<mlua::Table>)| {
                let at = args::point("project", lon, lat)?;
                check_opts(opts.as_ref(), "project", &["alt", "sea", "occlude"])?;
                let (alt, sea, occlude) = match &opts {
                    Some(o) => (
                        o.get::<Option<f64>>("alt")?.unwrap_or(0.0) as f32,
                        o.get::<Option<bool>>("sea")?.unwrap_or(false),
                        o.get::<Option<bool>>("occlude")?.unwrap_or(false),
                    ),
                    None => (0.0, false, false),
                };
                match cell.borrow().project(at, alt, sea, occlude) {
                    Some((c, r)) => Ok((Some(c), Some(r))),
                    None => Ok((None, None)),
                }
            },
        )?,
    )?;
    // `map:unproject(col, row) -> lon, lat | nil, nil` — the ground
    // under a map cell, as `cursor` reads it.
    table.set(
        "unproject",
        scope.create_function(|_, (_self, col, row): (mlua::Table, u16, u16)| {
            match cell.borrow().ground_at((col, row)) {
                Some(ll) => Ok((Some(ll.lon), Some(ll.lat))),
                None => Ok((None, None)),
            }
        })?,
    )?;
    // `map:elevation(lon, lat) -> metres | nil` — the terrain the 3D
    // frame was drawn on; nil on the flat map and where it has none.
    table.set(
        "elevation",
        scope.create_function(|_, (_self, lon, lat): (mlua::Table, f64, f64)| {
            let at = args::point("elevation", lon, lat)?;
            Ok(cell.borrow().elevation(at))
        })?,
    )?;
    // `map:place(lon?, lat?) -> name | nil` — the place at the point,
    // the frame's center by default, from the tiles about the center.
    table.set(
        "place",
        scope.create_function(
            |lua, (_self, lon, lat): (mlua::Table, Option<f64>, Option<f64>)| {
                let api = cell.borrow();
                let at = match (lon, lat) {
                    (Some(lon), Some(lat)) => args::point("place", lon, lat)?,
                    (None, None) => api.center(),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "place: give both lon and lat, or neither",
                        ));
                    }
                };
                // Each line that asks keeps its own names, so two points
                // asked each frame do not take turns.
                let mut site = String::new();
                for level in 0..4 {
                    let found = lua.inspect_stack(level, |d| {
                        d.current_line()
                            .map(|line| format!("{}:{line}", d.source().source.unwrap_or_default()))
                    });
                    match found {
                        Some(Some(s)) => {
                            site = s;
                            break;
                        }
                        Some(None) => {}
                        None => break,
                    }
                }
                if lua.app_data_ref::<PlaceMemory>().is_none() {
                    lua.set_app_data(PlaceMemory {
                        start: std::time::Instant::now(),
                        sites: HashMap::new(),
                    });
                }
                let mut memory = lua
                    .app_data_mut::<PlaceMemory>()
                    .ok_or_else(|| mlua::Error::runtime("place: no memory"))?;
                let now = memory.start.elapsed().as_secs_f64();
                if memory.sites.len() >= PLACE_SITES && !memory.sites.contains_key(&site) {
                    memory.sites.clear();
                }
                // A line asking about many points keeps one memory for each.
                let asked = memory.sites.entry(site).or_default();
                let i = match asked.iter().position(|(last, _)| {
                    let dx = (last.lon - at.lon) * at.lat.to_radians().cos();
                    dx.hypot(last.lat - at.lat) * 111_320.0 < PLACE_NEAR_M
                }) {
                    Some(i) => i,
                    None => {
                        if asked.len() >= PLACE_SITES {
                            asked.remove(0);
                        }
                        asked.push((at, Recent::default()));
                        asked.len() - 1
                    }
                };
                asked[i].0 = at;
                Ok(api.place(at, &mut asked[i].1, now))
            },
        )?,
    )?;
    // `map:street() -> name, number | nil` — the street at the frame's
    // center and its house number.
    table.set(
        "street",
        scope.create_function(|_, _self: mlua::Table| {
            Ok(match cell.borrow().street() {
                Some(s) => (Some(s.name.clone()), s.number.clone()),
                None => (None, None),
            })
        })?,
    )?;
    // `map:roof(lon, lat) -> metres | false | nil` — the roof of the
    // building the 3D frame drew over the point; false over open ground,
    // nil where it has no buildings.
    table.set(
        "roof",
        scope.create_function(|_, (_self, lon, lat): (mlua::Table, f64, f64)| {
            let at = args::point("roof", lon, lat)?;
            Ok(match cell.borrow().roof(at) {
                Some(Some(top)) => mlua::Value::Number(f64::from(top)),
                Some(None) => mlua::Value::Boolean(false),
                None => mlua::Value::Nil,
            })
        })?,
    )?;
    // `map:wall(lon, lat, alt, heading, distance, {width}?) -> metres,
    // top, facing | false | nil` — the first building whose roof stands
    // above `alt` that a path `width` wide meets.
    table.set(
        "wall",
        scope.create_function(
            |_,
             (_self, lon, lat, alt, heading, distance, opts): (
                mlua::Table,
                f64,
                f64,
                f64,
                f64,
                f64,
                Option<mlua::Table>,
            )| {
                let at = args::point("wall", lon, lat)?;
                check_opts(opts.as_ref(), "wall", &["width"])?;
                let width = match &opts {
                    Some(o) => o.get::<Option<f64>>("width")?.unwrap_or(0.0),
                    None => 0.0,
                };
                if ![alt, heading, distance, width]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err(mlua::Error::runtime(
                        "wall: alt, heading, distance and width must be finite",
                    ));
                }
                let none = (mlua::Value::Nil, None, None);
                Ok(
                    match cell.borrow().wall(at, alt as f32, heading, distance, width) {
                        Some(Some(w)) => (
                            mlua::Value::Number(w.distance),
                            Some(f64::from(w.top)),
                            Some(w.facing),
                        ),
                        Some(None) => (mlua::Value::Boolean(false), None, None),
                        None => none,
                    },
                )
            },
        )?,
    )?;
    // `map:eye() -> {lon, lat, alt, fov, row, min_look_down} | nil` — where
    // the 3D frame's camera stands, how wide it sees, how far down the map
    // (0 top, 1 bottom) the point it circles lies, and the least angle it
    // looks down; nil on the flat map.
    table.set(
        "eye",
        scope.create_function(|lua, _: mlua::Table| {
            let Some(eye) = cell.borrow().eye() else {
                return Ok(None);
            };
            let t = lua.create_table()?;
            t.set("lon", eye.at.lon)?;
            t.set("lat", eye.at.lat)?;
            t.set("alt", eye.alt)?;
            t.set("fov", eye.fov)?;
            t.set("row", eye.row)?;
            t.set("min_look_down", eye.min_look_down)?;
            Ok(Some(t))
        })?,
    )?;
    Ok(table)
}

const ANCHORS: &[&str] = &[
    "top-left",
    "top-right",
    "bottom-left",
    "bottom-right",
    "bottom",
];

/// Parse a Lua-side anchor keyword. Hyphenated form matches the
/// `layout.anchor` convention used elsewhere in the bridge. Anything
/// else is an error.
fn anchor_from_str(what: &str, s: &mlua::String) -> mlua::Result<Anchor> {
    match &*s.as_bytes() {
        b"top-left" | b"topleft" => Ok(Anchor::TopLeft),
        b"top-right" | b"topright" => Ok(Anchor::TopRight),
        b"bottom-left" | b"bottomleft" => Ok(Anchor::BottomLeft),
        b"bottom-right" | b"bottomright" => Ok(Anchor::BottomRight),
        b"bottom" => Ok(Anchor::Bottom),
        _ => Err(args::unknown_value(
            &format!("{what}: anchor"),
            &s.to_string_lossy(),
            ANCHORS,
        )),
    }
}

/// Resolve a Lua-side colour argument used by all three drawing
/// primitives (`point`, `label`, `polyline`).
///
/// Accepts:
/// - **`nil`** → default to the theme's accent colour.
/// - **String keyword** → any style keyword window lines accept
///   (`"body"`, `"accent"`, `"accent_alt"`, `"highlight"`, `"link"`, …),
///   or any `ttymap.opt.colors` name (`"water"`, `"label_city"`, …),
///   resolved through the active palette. An unknown one is an error.
/// - **Integer** → used as a raw xterm-256 palette index (0..=255).
///   Out-of-range values are clamped (negative → 0, >255 → 255).
///
/// Anything else (table, function, …) falls back to accent.
fn resolve_color_arg(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    arg: Option<&mlua::Value>,
) -> mlua::Result<Color> {
    match arg {
        Some(mlua::Value::Integer(n)) => Ok(Indexed((*n).clamp(0, 255) as u8)),
        Some(mlua::Value::String(s)) => resolve_keyword(lua, what, p, s),
        _ => Ok(p.accent_color()),
    }
}

/// `"#rrggbb"`, a style keyword, else a `ttymap.opt.colors` name.
fn resolve_keyword(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    keyword: &mlua::String,
) -> mlua::Result<Color> {
    let name = keyword.to_str()?;
    if let Some(color) = hex_color(lua, what, &name)? {
        return Ok(color);
    }
    p.named_color(&name)
        .ok_or_else(|| crate::bridge::card_parse::unknown_color(what, &name))
}

/// `"#rrggbb"` or `"#rgb"` as a color, the nearest xterm one when the
/// terminal does not draw 24-bit colors; `None` for what is not one.
pub(super) fn hex_color(lua: &Lua, what: &str, name: &str) -> mlua::Result<Option<Color>> {
    if !name.starts_with('#') {
        return Ok(None);
    }
    let color = Color::from_hex(name)
        .ok_or_else(|| crate::bridge::card_parse::unknown_color(what, name))?;
    Ok(Some(if crate::init_lua::truecolor(lua) {
        color
    } else {
        Indexed(color.indexed())
    }))
}

/// Thin wrapper around [`resolve_color_arg`] that returns a ratatui
/// color for use by buffer-side primitives (`point`, `label`) that take
/// one.
fn resolve_color_value(
    lua: &Lua,
    what: &str,
    p: &MapApi<'_>,
    arg: Option<&mlua::Value>,
) -> mlua::Result<ratatui::style::Color> {
    Ok(ttymap_tui::theme::ui::color(resolve_color_arg(
        lua, what, p, arg,
    )?))
}

// First param is the receiver from Lua's `map:point(...)` colon
// syntax — `map:point(a, b, c)` desugars to `map.point(map, a, b, c)`,
// so the closure sees the map table itself as its first argument.
// We discard it; the actual `MapApi` handle is the captured `cell`.
fn point(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, lon, lat, glyph, color_arg, opts): (
        mlua::Table,
        f64,
        f64,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let at = args::point("point", lon, lat)?;
    let glyph_str = glyph.to_str()?;
    let glyph_char = glyph_str.chars().next().unwrap_or(' ');
    let alt = opts_alt("point", opts.as_ref())?.unwrap_or(0.0);
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "point", &p, color_arg.as_ref())?;
    p.point(at, alt, glyph_char, color);
    Ok(())
}

/// `opts.alt`: meters above the ground, used by the 3D view. `alt` is
/// the only option `what` takes.
fn opts_alt(what: &str, opts: Option<&mlua::Table>) -> mlua::Result<Option<f32>> {
    match opts {
        Some(o) => {
            check_keys(o, what, &["alt"])?;
            Ok(o.get::<Option<f64>>("alt")?.map(|a| a as f32))
        }
        None => Ok(None),
    }
}

/// A line's `opts`: `alt` as [`opts_alt`], and `halo` (default true).
fn line_opts(what: &str, opts: Option<&mlua::Table>) -> mlua::Result<(Option<f32>, bool)> {
    match opts {
        Some(o) => {
            check_keys(o, what, &["alt", "halo"])?;
            Ok((
                o.get::<Option<f64>>("alt")?.map(|a| a as f32),
                o.get::<Option<bool>>("halo")?.unwrap_or(true),
            ))
        }
        None => Ok((None, true)),
    }
}

// `map:text_anchored(anchor, rows_in, text, color?, opts?)` — paints `text`
// at one of the four screen-space corners, or centred at the bottom.
// Anchor is a hyphenated keyword ("top-left" / "top-right" /
// "bottom-left" / "bottom-right") or "bottom";
// `rows_in` offsets toward the interior. `opts.front = true` paints it
// after all windows; `opts.width` fills the line with the background to
// that many columns, on the side away from the corner, so the rows of a
// panel end in one straight edge.
fn text_anchored(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, anchor, rows_in, text, color_arg, opts): (
        mlua::Table,
        mlua::String,
        u16,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let anchor = anchor_from_str("text_anchored", &anchor)?;
    check_opts(opts.as_ref(), "text_anchored", &["front", "width"])?;
    let front = match &opts {
        Some(o) => o.get::<Option<bool>>("front")?.unwrap_or(false),
        None => false,
    };
    let width = match &opts {
        Some(o) => o.get::<Option<u16>>("width")?,
        None => None,
    };
    let text_str = padded(anchor, &text.to_str()?, width.unwrap_or(0));
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "text_anchored", &p, color_arg.as_ref())?;
    if front {
        p.text_anchored_front(anchor, rows_in, &text_str, color);
    } else {
        p.text_anchored(anchor, rows_in, &text_str, color);
    }
    Ok(())
}

/// `text` with spaces on the side away from `anchor` up to `width`
/// display columns; centred text gets them on both sides.
fn padded(anchor: Anchor, text: &str, width: u16) -> String {
    let short = usize::from(width).saturating_sub(text.width());
    let (left, right) = match anchor {
        Anchor::TopLeft | Anchor::BottomLeft => (0, short),
        Anchor::TopRight | Anchor::BottomRight => (short, 0),
        Anchor::Bottom => (short / 2, short - short / 2),
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

// `map:label(lon, lat, text, color?, opts?)` — paints `text` starting one
// cell to the right of the projected point. Multi-cell text picks up
// the same colour fallback as `point`; `opts.alt` as `point`.
fn label(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, lon, lat, text, color_arg, opts): (
        mlua::Table,
        f64,
        f64,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let at = args::point("label", lon, lat)?;
    let text_str = text.to_str()?;
    let alt = opts_alt("label", opts.as_ref())?.unwrap_or(0.0);
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "label", &p, color_arg.as_ref())?;
    p.label(at, alt, &text_str, color);
    Ok(())
}

// `map:text_at(col, row, text, color?, opts?)` — paints `text` from an
// map cell, cut at the map's edge, e.g. over a name
// from `map:labels()`. `opts.reverse = true` swaps its colours.
fn text_at(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, col, row, text, color_arg, opts): (
        mlua::Table,
        u16,
        u16,
        mlua::String,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let text_str = text.to_str()?;
    check_opts(opts.as_ref(), "text_at", &["reverse"])?;
    let reverse = match &opts {
        Some(o) => o.get::<Option<bool>>("reverse")?.unwrap_or(false),
        None => false,
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_value(lua, "text_at", &p, color_arg.as_ref())?;
    p.text_at_cell(col, row, &text_str, color, reverse);
    Ok(())
}

// `map:polyline(coords, color?, opts?)` — coords is a Lua sequence of
// `{lon, lat}` or `{lon, lat, alt}`; color is either a theme keyword
// string (`"accent"` / `"accent_alt"` / `"muted"` / `"road"`) or a
// direct xterm-256 integer index (0..=255). A vertex without its own
// alt takes `opts.alt`, else the ground. Length-1 coords are silently
// dropped (matches `point`/`label`'s off-canvas behaviour). The
// polyline is queued for the next frame's render task — there is a
// 1-frame latency.
fn polyline(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, coords_table, color_arg, opts): (
        mlua::Table,
        mlua::Table,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let (base, halo) = line_opts("polyline", opts.as_ref())?;
    let mut coords: Vec<LonLat> = Vec::new();
    let mut alts: Vec<Option<f32>> = Vec::new();
    for pair_res in coords_table.sequence_values::<mlua::Table>() {
        let pair = pair_res?;
        coords.push(lonlat_from_pair("polyline", &pair)?);
        alts.push(pair.get::<Option<f64>>(3)?.map(|a| a as f32));
    }
    if coords.len() < 2 {
        return Ok(());
    }
    let alts = if base.is_some() || alts.iter().any(Option::is_some) {
        alts.iter().map(|a| a.or(base).unwrap_or(0.0)).collect()
    } else {
        Vec::new()
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_arg(lua, "polyline", &p, color_arg.as_ref())?;
    p.push_polyline_overlay(coords, alts, color, halo);
    Ok(())
}

// `map:arc({lon1, lat1}, {lon2, lat2}, color?)` — draw the
// great-circle (shortest-path) arc between two coordinates. Unlike a
// 2-point `polyline`, long-haul links bow toward the pole instead of
// flattening into a wrong-looking straight Mercator line. Colour
// resolution is identical to `polyline`; the densely-sampled arc
// lowers onto a single `UserPolyline` overlay — the renderer wraps it
// across the antimeridian per-point, the same way `terminator`'s
// full-width polyline is drawn, so no caller-side seam split is
// needed (splitting would break one arc into two on-screen lines).
//
// Altitude as `polyline`: `{lon, lat, alt}` ends or `opts.alt`; the
// arc climbs evenly from one end's altitude to the other's.
fn arc(
    lua: &Lua,
    cell: &RefCell<&mut MapApi<'_>>,
    (_self, a_table, b_table, color_arg, opts): (
        mlua::Table,
        mlua::Table,
        mlua::Table,
        Option<mlua::Value>,
        Option<mlua::Table>,
    ),
) -> mlua::Result<()> {
    let a = lonlat_from_pair("arc", &a_table)?;
    let b = lonlat_from_pair("arc", &b_table)?;
    let coords = ttymap_engine::geo::great_circle_samples(a, b);
    if coords.len() < 2 {
        return Ok(());
    }
    let (base, halo) = line_opts("arc", opts.as_ref())?;
    let alt_a = a_table.get::<Option<f64>>(3)?.map(|a| a as f32);
    let alt_b = b_table.get::<Option<f64>>(3)?.map(|a| a as f32);
    let alts = if base.is_some() || alt_a.is_some() || alt_b.is_some() {
        let (from, to) = (alt_a.or(base).unwrap_or(0.0), alt_b.or(base).unwrap_or(0.0));
        let last = (coords.len() - 1) as f32;
        (0..coords.len())
            .map(|i| from + (to - from) * i as f32 / last)
            .collect()
    } else {
        Vec::new()
    };
    let mut p = cell.borrow_mut();
    let color = resolve_color_arg(lua, "arc", &p, color_arg.as_ref())?;
    p.push_polyline_overlay(coords, alts, color, halo);
    Ok(())
}

fn lonlat_from_pair(what: &str, pair: &mlua::Table) -> mlua::Result<LonLat> {
    args::point(what, pair.get(1)?, pair.get(2)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapApi;
    use crate::test_support::fixture;
    use mlua::Lua;
    use ratatui::style::Modifier;
    use ttymap_engine::map::View3d;
    use ttymap_engine::map::render::frame::MapFrame;
    use ttymap_engine::map::render::overlay::Overlays;
    use ttymap_engine::map::render::street::Street;
    use ttymap_tui::theme::DARK;

    /// Run `f` with the global `map` drawing on `api`.
    fn with_map<R>(api: &mut MapApi, f: impl FnOnce(&Lua) -> mlua::Result<R>) -> mlua::Result<R> {
        let lua = Lua::new();
        let cell = std::cell::RefCell::new(api);
        let out = lua.scope(|scope| {
            lua.globals()
                .set("map", make_map_table(&lua, scope, &cell)?)?;
            f(&lua)
        });
        cell.into_inner().draw_chrome();
        out
    }

    /// `map:polyline({{0,0},{1,1}}, "accent")` pushes one entry into the
    /// overlay sink with both points and the resolved accent colour.
    #[test]
    fn polyline_pushes_to_sink() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "accent")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(sink.lines[0].coords.len(), 2);
        assert_eq!(sink.lines[0].coords[0], LonLat { lon: 0.0, lat: 0.0 });
        assert_eq!(sink.lines[0].coords[1], LonLat { lon: 1.0, lat: 1.0 });
    }

    /// Single-point polyline is a silent drop — sink stays empty.
    #[test]
    fn polyline_with_single_point_is_dropped() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| lua.load(r#"map:polyline({{0,0}})"#).exec()).expect("scope");
        assert!(sink.lines.is_empty());
    }

    /// `"road"` keyword resolves to `palette.road_motorway` — the same
    /// colour the map renderer uses for motorway-class roads.
    #[test]
    fn polyline_road_keyword_resolves_to_road_motorway() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let road_idx = DARK.road_motorway;
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "road")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(
            sink.lines[0].color, road_idx,
            "the \"road\" keyword must resolve to palette.road_motorway"
        );
    }

    /// A short arc that stays clear of the antimeridian lowers to a
    /// single polyline batch.
    #[test]
    fn arc_short_lowers_to_single_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({0, 0}, {10, 5}, "accent")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert!(sink.lines[0].coords.len() >= 2);
    }

    /// An arc crossing the antimeridian (Tokyo → Honolulu) still lowers
    /// to one polyline — the renderer wraps it per-point. Splitting it
    /// caller-side would break a single arc into two on-screen lines.
    #[test]
    fn arc_across_antimeridian_stays_one_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({139.69, 35.69}, {-157.86, 21.31}, "accent")"#)
                .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert!(sink.lines[0].coords.len() > 2);
    }

    /// `map:project(lon, lat)` returns the on-screen cell for a visible
    /// point (here, the frame centre) and `nil` for an off-canvas one.
    #[test]
    fn project_maps_center_onscreen_and_far_point_off() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let (c1, r1, c2, _r2): (Option<u16>, Option<u16>, Option<u16>, Option<u16>) =
            with_map(&mut api, |lua| {
                lua.load(
                    r#"local c1, r1 = map:project(0, 0)
                       local c2, r2 = map:project(179, 85)
                       return c1, r1, c2, r2"#,
                )
                .eval()
            })
            .expect("scope");
        assert!(c1.is_some() && r1.is_some(), "centre on-screen");
        assert!(c2.is_none(), "far point off the small canvas");
    }

    /// Over a 3D frame `cursor`, `unproject` and `project` meet at the
    /// cursor's cell, and `opts.alt` raises the projected point.
    #[test]
    fn cursor_unproject_and_project_agree_over_a_3d_frame() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 139.76,
            lat: 35.68,
        };
        frame.zoom = 15.0;
        frame.view3d = Some(View3d {
            heading: 40.0,
            pitch: 16.0,
            alt: None,
            ..View3d::default()
        });
        frame.relief = Some(std::sync::Arc::new(
            ttymap_engine::map::render::view3d::Relief::new(80, 40, 3.0, 0.0),
        ));
        let mut sink = Overlays::default();
        let mut api = MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            Some((22, 6)),
            &mut sink,
        );
        let got: Vec<Option<f64>> = with_map(&mut api, |lua| {
            lua.load(
                r#"local lon, lat = map:cursor()
                       local ulon, ulat = map:unproject(22, 6)
                       local cc, cr = map:cursor_cell()
                       local c, r = map:project(lon, lat)
                       local hc, hr = map:project(lon, lat, { alt = 40 })
                       local _, sky = map:unproject(20, 0)
                       return { lon - ulon, lat - ulat, cc, cr, c, r, hc, hr, sky }"#,
            )
            .eval::<mlua::Table>()
            .map(|t| (1..=9).map(|i| t.get(i).ok()).collect())
        })
        .expect("scope");
        let n = |i: usize| got[i].unwrap_or(f64::NAN);
        assert_eq!((n(0), n(1)), (0.0, 0.0), "cursor is unproject at its cell");
        assert_eq!((n(2), n(3)), (22.0, 6.0));
        assert_eq!((n(4), n(5)), (22.0, 6.0), "project finds the cursor's cell");
        assert!(n(7) < 6.0, "raised: {got:?}");
        assert_eq!(got[8], None, "no ground in the sky");
    }

    /// `eye` and `elevation` answer only over a 3D frame, `elevation`
    /// only where its terrain is in; `occlude` changes nothing on open
    /// ground.
    #[test]
    fn eye_elevation_and_occlude_follow_the_frame() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 138.7274,
            lat: 35.3606,
        };
        frame.zoom = 14.0;
        let run = |frame: &MapFrame, buf: &mut ttymap_tui::grid::Grid| -> Vec<Option<f64>> {
            let mut sink = Overlays::default();
            let mut api = MapApi::new(buf, area, frame, &theme, None, &mut sink);
            with_map(&mut api, |lua| {
                lua.load(
                    r#"local cam = map:camera()
                       local eye = map:eye() or {}
                       local c, r = map:project(cam.lon, cam.lat)
                       local oc, orow = map:project(cam.lon, cam.lat, { occlude = true })
                       local roof = map:roof(cam.lon, cam.lat)
                       local wall = map:wall(cam.lon, cam.lat, 0, 90, 500, { width = 10 })
                       return { map:elevation(cam.lon, cam.lat), eye.lon, eye.lat,
                                eye.alt, eye.fov, c, r, oc, orow, eye.row, eye.min_look_down,
                                roof == nil and 1 or 0, wall == nil and 1 or 0 }"#,
                )
                .eval::<mlua::Table>()
                .map(|t| (1..=13).map(|i| t.get(i).ok().flatten()).collect())
            })
            .expect("scope")
        };
        let flat = run(&frame, &mut buf.grid);
        assert_eq!(flat[..5], [None; 5], "2D: {flat:?}");
        assert_eq!(flat[9..11], [None; 2], "2D: {flat:?}");
        assert_eq!(flat[11..], [Some(1.0); 2], "2D has no buildings: {flat:?}");
        assert!(flat[5].is_some() && flat[5..7] == flat[7..9]);

        frame.view3d = Some(View3d {
            heading: 0.0,
            pitch: 40.0,
            alt: None,
            ..View3d::default()
        });
        frame.relief = Some(std::sync::Arc::new(
            ttymap_engine::map::render::view3d::Relief::new(80, 40, 3.0, 0.0),
        ));
        let got = run(&frame, &mut buf.grid);
        assert_eq!(got[0], None, "no terrain in yet");
        assert_eq!(got[11..], [Some(1.0); 2], "no buildings in yet: {got:?}");
        let (lon, lat, alt, fov) = (got[1].unwrap(), got[2].unwrap(), got[3].unwrap(), got[4]);
        assert!(
            (lon - frame.center.lon).abs() < 1e-9 && lat < frame.center.lat,
            "{got:?}"
        );
        assert!(alt > 0.0);
        assert_eq!(fov.map(f64::round), Some(45.0));
        assert!(got[5].is_some() && got[5..7] == got[7..9], "{got:?}");
        let row = got[9].unwrap();
        assert!(
            row > 0.5 && row < 0.75,
            "the center drops as the camera tilts: {row}"
        );
        assert_eq!(got[10], Some(12.0));
    }

    /// A plugin's ordinary calls over a 3D frame reach the engine, with
    /// `alt` from opts or from a third element per vertex.
    #[test]
    fn drawing_over_a_3d_frame_goes_to_the_engine_with_altitude() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.view3d = Some(View3d {
            heading: 0.0,
            pitch: 35.0,
            alt: None,
            ..View3d::default()
        });
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:point(1, 2, "●", 196)
                map:point(1, 2, "✈", 196, { alt = 1000 })
                map:label(1, 2, "JAL1", "accent", { alt = 1000 })
                map:polyline({{0,0},{1,1}}, "muted")
                map:polyline({{0,0,10},{1,1}}, "muted", { alt = 50 })
                map:arc({0,0}, {10,0,900}, "muted")
                map:polyline({{0,0},{1,1}}, "muted", { halo = false })
                map:arc({0,0}, {1,1}, "muted", { halo = false })
                map:text_anchored("top-left", 0, "hud")
                "#,
            )
            .exec()
        })
        .expect("scope");
        let marks: Vec<_> = sink
            .marks
            .iter()
            .map(|m| (m.text.as_str(), m.alt, m.skip))
            .collect();
        assert_eq!(
            marks,
            [("●", 0.0, 0), ("✈", 1000.0, 0), ("JAL1", 1000.0, 1)]
        );
        assert_eq!(sink.marks[0].at, LonLat { lon: 1.0, lat: 2.0 });
        assert!(sink.lines[0].alts.is_empty(), "on the ground");
        assert_eq!(sink.lines[1].alts, [10.0, 50.0]);
        let arc = &sink.lines[2].alts;
        assert_eq!((arc[0], *arc.last().unwrap()), (0.0, 900.0));
        assert!(arc.windows(2).all(|w| w[0] <= w[1]));
        let halos: Vec<bool> = sink.lines.iter().map(|l| l.halo).collect();
        assert_eq!(halos, [true, true, true, false, false]);
        buf.show();
        assert_eq!(buf[(0, 0)].symbol(), "h", "screen text still draws");
    }

    #[test]
    fn body_is_the_text_color_and_accent_keeps_the_map_yellow() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"map:polyline({{0,0},{1,1}}, "body"); map:polyline({{0,0},{1,1}}, "accent")"#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(
            (sink.lines[0].color, sink.lines[1].color),
            (Indexed(231), Indexed(226))
        );
    }

    /// Only `{ front = true }` holds the text back.
    #[test]
    fn text_anchored_front_option() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("top-left", 0, "a")
                map:text_anchored("top-left", 1, "b", "accent", {})
                map:text_anchored("top-left", 2, "c", nil, { front = false })
                map:text_anchored("top-left", 3, "d", nil, { front = true })
                "#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(api.into_front().len(), 1);
        buf.show();
        let drawn: Vec<&str> = (0..4).map(|y| buf[(0, y)].symbol()).collect();
        assert_eq!(drawn, ["a", "b", "c", " "]);
    }

    #[test]
    fn unknown_anchors_and_draw_options_are_errors() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            for (code, expected) in [
                (
                    r#"map:text_anchored("top-centre", 0, "a")"#,
                    r#"text_anchored: anchor: unknown "top-centre" (expected "top-left", "top-right", "bottom-left", "bottom-right", "bottom")"#,
                ),
                (
                    r#"map:anchored_rows("middle")"#,
                    r#"anchored_rows: anchor: unknown "middle""#,
                ),
                (
                    r#"map:text_anchored("top-left", 0, "a", nil, { bg = true })"#,
                    r#"text_anchored: unknown field "bg" (front, width)"#,
                ),
                (
                    r#"map:point(0, 0, "x", nil, { altitude = 3 })"#,
                    r#"point: unknown field "altitude" (alt)"#,
                ),
                (
                    r#"map:text_at(0, 0, "x", nil, { invert = true })"#,
                    r#"text_at: unknown field "invert" (reverse)"#,
                ),
                (
                    r#"map:project(0, 0, { hide = true })"#,
                    r#"project: unknown field "hide" (alt, sea, occlude)"#,
                ),
                (
                    r#"map:polyline({ { 0, 0 }, { 1, 95 } })"#,
                    "polyline: lat must be within -90..90, got 95",
                ),
                (
                    r#"map:roof(35.6, 139.7)"#,
                    "roof: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
                (
                    r#"map:wall(139.7, 35.6, 0, 90, 100, { span = 3 })"#,
                    r#"wall: unknown field "span" (width)"#,
                ),
                (
                    r#"map:wall(139.7, 35.6, 0, 0 / 0, 100)"#,
                    "wall: alt, heading, distance and width must be finite",
                ),
                (
                    r#"map:place(35.6, 139.7)"#,
                    "place: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
                (
                    r#"map:place(139.7)"#,
                    "place: give both lon and lat, or neither",
                ),
                (
                    r#"map:elevation(35.6, 139.7)"#,
                    "elevation: lat must be within -90..90, got 139.7 (lon comes first)",
                ),
            ] {
                let err = lua.load(code).exec().expect_err(code).to_string();
                assert!(err.contains(expected), "{code}: {err}");
            }
            Ok(())
        })
        .expect("scope");
    }

    /// `map:place` names a point, the frame's center by default, from
    /// the tiles the frame carries, and nil where none reach.
    #[test]
    fn place_names_a_point_from_the_frames_tiles() {
        use std::sync::Arc;
        use ttymap_engine::map::render::places::{Places, SharedPlaces};
        use ttymap_engine::map::tile::TileKey;
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ttymap-engine/tests/fixtures/shinjuku-14-14549-6451.pbf"
        ))
        .expect("fixture");
        let tile = ttymap_engine::map::tile::decode::decode(&bytes);
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        frame.center = LonLat {
            lon: 139.6917,
            lat: 35.6896,
        };
        let mut sink = Overlays::default();
        let run = |frame: &MapFrame, buf: &mut ttymap_tui::grid::Grid, sink: &mut Overlays| {
            let mut api = MapApi::new(buf, area, frame, &theme, None, sink);
            with_map(&mut api, |lua| {
                lua.load(r#"return { map:place(), map:place(139.6917, 35.6896), map:place(0, 0) }"#)
                    .eval::<mlua::Table>()
                    .map(|t| (1..=3).map(|i| t.get(i).ok().flatten()).collect())
            })
            .expect("scope")
        };
        let none: Vec<Option<String>> = run(&frame, &mut buf.grid, &mut sink);
        assert_eq!(none, [None, None, None]);
        frame.places = vec![SharedPlaces::new(Arc::new(Places::new(
            &TileKey::new(14, 14549, 6451),
            &tile,
            "en",
        )))];
        let named: Vec<Option<String>> = run(&frame, &mut buf.grid, &mut sink);
        let shinjuku = Some("Nishi-Shinjuku, Shinjuku".to_string());
        assert_eq!(named, [shinjuku.clone(), shinjuku, None]);
    }

    #[test]
    fn street_gives_the_frames_street_and_number() {
        let (mut buf, area, mut frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let run = |frame: &MapFrame, buf: &mut ttymap_tui::grid::Grid, sink: &mut Overlays| {
            let mut api = MapApi::new(buf, area, frame, &theme, None, sink);
            with_map(&mut api, |lua| {
                lua.load("return map:street()")
                    .eval::<(Option<String>, Option<String>)>()
            })
            .expect("scope")
        };
        assert_eq!(run(&frame, &mut buf.grid, &mut sink), (None, None));
        frame.street = Some(Street {
            name: "Unter den Linden".into(),
            number: Some("77".into()),
        });
        assert_eq!(
            run(&frame, &mut buf.grid, &mut sink),
            (Some("Unter den Linden".into()), Some("77".into()))
        );
    }

    #[test]
    fn text_anchored_bottom_centres_by_display_width() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("bottom", 0, "abcd")
                map:text_anchored("bottom", 1, "伊勢神宮")
                assert(map:anchored_width("bottom", 1) == 8)
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        assert_eq!(buf[(18, 9)].symbol(), "a");
        assert_eq!(buf[(16, 8)].symbol(), "伊");
        assert_eq!(buf[(15, 8)].symbol(), " ");
    }

    #[test]
    fn text_anchored_fills_to_a_width_away_from_its_corner() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        for x in 0..40 {
            buf[(x, 0)].set_symbol("⣿");
        }
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_anchored("top-left", 0, "ab", nil, { width = 5 })
                map:text_anchored("top-right", 0, "xy", nil, { width = 4 })
                map:text_anchored("top-left", 1, "longer than five", nil, { width = 5 })
                assert(map:anchored_width("top-left", 0) == 5)
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        let row: String = (0..40).map(|x| buf[(x, 0)].symbol().to_string()).collect();
        assert_eq!(row, format!("ab   {}  xy", "⣿".repeat(31)));
        assert_eq!(buf[(15, 1)].symbol(), "e", "a longer line is not cut");
    }

    #[test]
    fn text_at_reverses_a_wide_name_at_its_cell_within_the_map() {
        let (mut buf, area, frame, theme) = fixture(10, 3);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"
                map:text_at(2, 1, "新宿駅", "highlight", { reverse = true })
                map:text_at(7, 2, "abcdef")
                map:text_at(0, 3, "below")
                "#,
            )
            .exec()
        })
        .expect("scope");
        buf.show();
        let reversed = |x: u16, y: u16| buf[(x, y)].modifier.contains(Modifier::REVERSED);
        assert_eq!(buf[(2, 1)].symbol(), "新");
        assert_eq!(buf[(6, 1)].symbol(), "駅");
        assert!((2..8).all(|x| reversed(x, 1)));
        assert!(!reversed(1, 1) && !reversed(8, 1));
        assert_eq!(buf[(9, 2)].symbol(), "c");
        assert!(!reversed(7, 2));
    }

    /// `map:show_ui()` reflects the host's active chrome visibility,
    /// including CLI overrides such as `--no-ui`.
    #[test]
    fn show_ui_accessor_reflects_host_setting() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api =
            MapApi::new_with_ui(&mut buf.grid, area, &frame, &theme, None, &mut sink, false);
        let result: bool = with_map(&mut api, |lua| {
            lua.load(r#"return map:show_ui()"#).eval::<bool>()
        })
        .expect("scope");
        assert!(!result);
    }

    /// `arc` resolves colour through the same path as `polyline`.
    #[test]
    fn arc_color_resolves_like_polyline() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let road_idx = DARK.road_motorway;
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:arc({0, 0}, {10, 5}, "road")"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(sink.lines[0].color, road_idx);
    }

    /// Unknown colour keyword falls back to "accent" — same behaviour
    /// as `resolve_color` for `point`/`label`.
    #[test]
    fn polyline_unknown_color_is_an_error() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let err = with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, "zzzz")"#).exec()
        })
        .unwrap_err()
        .to_string();
        assert!(err.contains(r#"polyline: unknown color "zzzz""#), "{err}");
        assert!(sink.lines.is_empty());
    }

    #[test]
    fn drawing_takes_a_hex_color() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r##"ttymap = { opt = { render = { truecolor = true } } }
                map:polyline({{0,0},{1,1}}, "#ff8800")
                ttymap.opt.render.truecolor = false
                map:arc({0,0}, {1,1}, "#f80")"##,
            )
            .exec()
        })
        .expect("scope");
        let orange = Color::Rgb([0xff, 0x88, 0]);
        assert_eq!(sink.lines[0].color, orange);
        assert_eq!(
            sink.lines[1].color,
            Indexed(orange.indexed()),
            "in 256 colors"
        );
    }

    #[test]
    fn a_bad_hex_color_is_an_error() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        let err = with_map(&mut api, |lua| {
            lua.load(r##"map:polyline({{0,0},{1,1}}, "#ff88")"##).exec()
        })
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(r##"polyline: unknown color "#ff88""##),
            "{err}"
        );
    }

    #[test]
    fn polyline_takes_a_color_name_from_the_palette() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(
                r#"map:polyline({{0,0},{1,1}}, "water"); map:polyline({{0,0},{1,1}}, "muted")"#,
            )
            .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines[0].color, DARK.water);
        assert_eq!(sink.lines[1].color, DARK.muted);
    }

    /// `map:polyline({coords}, 222)` accepts an integer as a direct
    /// xterm-256 index.
    #[test]
    fn polyline_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, 222)"#).exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 1);
        assert_eq!(
            sink.lines[0].color,
            Indexed(222),
            "integer arg used as direct xterm-256 index"
        );
    }

    /// Out-of-range integer arguments clamp into 0..=255.
    #[test]
    fn polyline_clamps_out_of_range_integer_color() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:polyline({{0,0},{1,1}}, -50); map:polyline({{0,0},{1,1}}, 500)"#)
                .exec()
        })
        .expect("scope");
        assert_eq!(sink.lines.len(), 2);
        assert_eq!(
            sink.lines[0].color,
            Indexed(0),
            "negative integer clamps to 0"
        );
        assert_eq!(
            sink.lines[1].color,
            Indexed(255),
            ">255 integer clamps to 255"
        );
    }

    /// `map:point(0, 0, "x", 196)` accepts an integer as a direct
    /// xterm-256 index — the painted cell's fg must be `Indexed(196)`.
    #[test]
    fn point_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:point(0, 0, "x", 196)"#).exec()
        })
        .expect("scope");
        let mut found = false;
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                let cell = &buf[(x, y)];
                if cell.symbol() == "x" {
                    assert_eq!(
                        cell.style().fg,
                        Some(ratatui::style::Color::Indexed(196)),
                        "fg must be Indexed(196)"
                    );
                    found = true;
                }
            }
        }
        assert!(found, "expected 'x' cell painted somewhere");
    }

    /// `map:label(0, 0, "hi", 214)` accepts an integer colour — the
    /// painted cells' fg must all be `Indexed(214)`.
    #[test]
    fn label_accepts_integer_xterm_index() {
        let (mut buf, area, frame, theme) = fixture(40, 10);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        with_map(&mut api, |lua| {
            lua.load(r#"map:label(0, 0, "hi", 214)"#).exec()
        })
        .expect("scope");
        let mut found = false;
        for x in 0..area.width {
            for y in 0..area.height {
                buf.show();
                let cell = &buf[(x, y)];
                if cell.symbol() == "h" || cell.symbol() == "i" {
                    assert_eq!(
                        cell.style().fg,
                        Some(ratatui::style::Color::Indexed(214)),
                        "fg must be Indexed(214)"
                    );
                    found = true;
                }
            }
        }
        assert!(found, "expected 'h' or 'i' cell painted somewhere");
    }
}
