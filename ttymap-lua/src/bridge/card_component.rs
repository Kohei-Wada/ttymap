//! [`LuaCardComponent`] — a focused [`Component`] pushed onto the
//! compositor stack by `ttymap.window.open(spec)` (A3).
//!
//! Spec table fields (all optional):
//! - `name = "..."` — title of the window, and its heading in the help
//! - `render = function(width, height) return lines end` — panel body;
//!   `width` is the columns a line may take before it wraps, `height`
//!   the rows the window may take inside
//! - `items = function(width, first, n, height) return items end` — the
//!   body as a list; `first` and `n` are nil without `count`
//! - `count = function() return n end` — the list has `n` items, and
//!   `items` returns only items `first .. first + n - 1`
//! - `selected = function() return i, last end` — the selected item, and
//!   optionally the last one to show along with it
//! - `handle_key = function(key) return action end` — focused keys
//! - `keys = { {key, label}, ... }` — its keys, for the help
//! - `place = "left" | "right" | "center"` — where the window sits
//! - `width`, `height` — the size asked for, in cells inside the border
//!
//! `ttymap.opt.windows[name]` in init.lua overrides the place, or with a
//! table the place, width and height.
//!
//! **No map-paint or `poll` / `loop` keys** — per-frame work belongs
//! on a `ttymap.on_tick(fn)` (or `ttymap.on_event`)
//! subscription. A card opened via `window.open` does focused-UI work
//! only; map paint and async drain run in the per-frame tick on the
//! main thread.
//!
//! Lifetime: the matching [`OpsCloseHandle`](super::ops_close_handle::OpsCloseHandle)
//! (returned to Lua by `window.open`) holds the same
//! [`CardId`](ttymap_tui::compositor::CardId) reserved at the
//! call site. Lua-side `handle:close()` enqueues an
//! [`Op::Close`](ttymap_tui::compositor::op::Op::Close) onto the shared
//! [`OpsBuffer`](ttymap_tui::compositor::op::OpsBuffer); the App applies it per
//! iteration via
//! [`ttymap_tui::compositor::Compositor::close_by_id`].
//! Idempotent — repeated `close()` calls just enqueue duplicate
//! `Op::Close` entries that are no-ops once the component is gone.
//!
//! Drain plumbing (`ttymap.map.set_camera`, `ttymap.frame.export`)
//! lives in the **shared Lua state** — *not* on this per-window
//! component. The shared cells are returned by
//! [`crate::api::install`] inside [`LuaHostHandles`] (one set
//! for the whole subsystem) and drained centrally by `App` per
//! frame. `window.open` runs in the shared Lua VM, so its callbacks'
//! `ttymap.map.set_camera(...)` calls hit the same shared senders every
//! other plugin uses.
//!
//! Per audit §13: errors are logged and recovered, never propagated.
//! A buggy plugin must not take the host down.

use mlua::{Lua, Table};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ttymap_shared::key::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::card_parse::{
    KeyAction, key_code_to_lua, parse_item_value, parse_keys, parse_line_value,
};
use super::handle::{CallOutcome, LuaBridgeHandle};
use crate::api::args::{check_keys, unknown_value};
use crate::plugin_stats::Charge;
use ttymap_tui::compositor::window::{RenderWindow, Window};
use ttymap_tui::compositor::{Component, Place, Size};
use ttymap_tui::theme::StyleKind;

type Spans = Vec<(String, StyleKind)>;

/// What a card shows, as its Lua callbacks returned it.
enum Content {
    List(Page),
    Text(Vec<Spans>),
}

/// Items `first ..` of a list of `count`, each one or more lines, and
/// the 0-based `selected` item and `last` one to show along with it.
struct Page {
    first: usize,
    count: usize,
    items: Vec<Vec<Spans>>,
    selected: Option<usize>,
    last: Option<usize>,
}

// ── Component ──────────────────────────────────────────────────────

/// A [`Component`] backed by a Lua spec table. Pushed onto the
/// compositor stack by `ttymap.window.open(spec)`; popped when
/// the matching [`OpsCloseHandle`](super::ops_close_handle::OpsCloseHandle)
/// enqueues an [`Op::Close`](ttymap_tui::compositor::op::Op::Close) keyed by the
/// reserved [`CardId`](ttymap_tui::compositor::CardId), or when
/// the spec's `handle_key` returns `{ close = true }`.
pub struct LuaCardComponent {
    /// Bridge plumbing — fresh `Lua` VM, registered spec table,
    /// log tag (= identification used in warnings).
    handle: LuaBridgeHandle,
    /// User-facing display label, read from `spec.name` if present
    /// at construction. Falls back to the handle's log tag (the
    /// `chunk_name` passed in by `window.open`). Leaked once so
    /// [`Component::name`] can satisfy the `&'static str` signature;
    /// bounded cost since `LuaCardComponent` is rebuilt at most a
    /// few times per program lifetime.
    display: &'static str,
    /// Whether the spec exposes a `render` function. Marker-only
    /// windows (no panel UI) omit it; without this flag the adapter
    /// would still paint an empty framed Paragraph over the map.
    has_render: bool,
    /// Whether the spec exposes an `items` function (list mode).
    /// When true *and* `items()` returns a non-empty list, the
    /// component renders as a ratatui `List` with native
    /// selection / scroll state instead of the free-form
    /// Paragraph path. Empty `items()` falls through to `render`
    /// so plugins can use that for "Loading..." placeholders.
    has_items: bool,
    /// Whether the spec exposes `count`: `items` is then asked only for
    /// the items that can be seen.
    has_count: bool,
    /// `spec.keys`, read once at construction.
    keys: Vec<(String, String)>,
    place: Place,
    /// Outer size the window asks for.
    size: Size,
    /// First visible line index when the rendered content overflows
    /// the slot. Bridge-managed via the section scroll keys
    /// (PageUp / PageDown / C-n / C-p / Up / Down / Home / End).
    /// `Cell` because `render` takes `&self`. Used by the Paragraph
    /// path only — list-mode scrolling lives in `list_offset`.
    scroll_offset: std::cell::Cell<u16>,
    /// Last rendered inner height of this section's panel (i.e.
    /// `area - frame border`). Cached so PageUp / PageDown / C-d /
    /// C-u in `handle_key` can use the *current* slot height as
    /// the page step size — `handle_key` itself has no Rect.
    /// Defaults to a sane fallback (10) when no frame has rendered
    /// yet.
    last_inner_height: std::cell::Cell<u16>,
    /// Index of the first item shown, in list mode. ratatui moves it
    /// in `render` to keep the selection in view; it is kept across
    /// frames so the list does not jump back.
    list_offset: std::cell::Cell<usize>,
    /// Content of the frame being drawn: asked for by `measure`, taken
    /// by `render`.
    content: std::cell::RefCell<Option<Content>>,
}

impl LuaCardComponent {
    /// Charge every call to the spec's functions to a plugin.
    pub fn charged(mut self, charge: Option<Charge>) -> Self {
        self.handle.charge_to(charge);
        self
    }

    /// Build a `LuaCardComponent` from a spec table evaluated in
    /// `lua`. The spec is everything `window.open` was passed; the
    /// caller has already extracted the close flag and the lua state
    /// it lives in.
    ///
    /// `log_tag` is the identifier used in `log::warn!` messages
    /// (`lua[<log_tag>]: render() failed: …`) and as the fallback
    /// for [`Component::name`] when `spec.name` is missing.
    ///
    /// The shared Lua state owns the senders for jump / zoom /
    /// fly_to / frame.export (lowered to `Op::Command` on the shared
    /// `OpsBuffer`) and the host-shared `center` / `zoom` mutexes;
    /// this component does not drain them (App drains them
    /// centrally per loop iteration).
    pub fn from_spec(lua: Lua, spec: Table, log_tag: &'static str) -> mlua::Result<Self> {
        check_keys(&spec, "window.open", SPEC_FIELDS)?;
        // Display name: spec's `name` if set, else the log tag.
        // Leak once; bounded by the number of windows opened.
        let display: &'static str = spec
            .get::<String>("name")
            .ok()
            .filter(|s| !s.is_empty())
            .map(|s| Box::leak(s.into_boxed_str()) as &'static str)
            .unwrap_or(log_tag);
        let has_render = matches!(
            spec.get::<mlua::Value>("render"),
            Ok(mlua::Value::Function(_))
        );
        let has_items = matches!(
            spec.get::<mlua::Value>("items"),
            Ok(mlua::Value::Function(_))
        );
        let has_count = matches!(
            spec.get::<mlua::Value>("count"),
            Ok(mlua::Value::Function(_))
        );
        let keys = parse_keys(&spec);
        let (place, size) = resolve(&lua, &spec, display)?;
        let handle = LuaBridgeHandle::new(lua, spec, log_tag)?;
        Ok(Self {
            handle,
            display,
            has_render,
            has_items,
            has_count,
            keys,
            place,
            size,
            scroll_offset: std::cell::Cell::new(0),
            last_inner_height: std::cell::Cell::new(10),
            list_offset: std::cell::Cell::new(0),
            content: std::cell::RefCell::new(None),
        })
    }

    /// Pull the `render()` lines from the Lua spec as raw line
    /// descriptors. Each line is a vec of `(text, style_kind)` spans.
    /// Returns an empty vec on any error (with a warning logged).
    ///
    /// Supported per-line shapes:
    /// - **string** → single Body span: `"hello"`
    /// - **array of `{text, style}` records** — multi-span line.
    fn render_lines(&self, width: u16, height: u16) -> Vec<Spans> {
        let read = |raw: Vec<mlua::Value>| raw.into_iter().map(parse_line_value).collect();
        match self.handle.try_call_then("render", (width, height), read) {
            CallOutcome::Ok(lines) => lines,
            CallOutcome::Missing | CallOutcome::Errored => Vec::new(),
        }
    }

    /// Pull items from the Lua spec's `items(args)`. Each item is a
    /// vec of lines (each line a vec of spans), so a 2-line list
    /// item like quake's "M5.7 Tokyo / 2h ago" comes back as a
    /// `Vec<Vec<Span>>` of length 2. Empty list on missing /
    /// errored / non-function spec field.
    fn render_items(&self, args: impl mlua::IntoLuaMulti) -> Vec<Vec<Spans>> {
        let read = |raw: Vec<mlua::Value>| raw.into_iter().map(parse_item_value).collect();
        match self.handle.try_call_then("items", args, read) {
            CallOutcome::Ok(items) => items,
            CallOutcome::Missing | CallOutcome::Errored => Vec::new(),
        }
    }

    /// The items a window `rows` tall inside can show: all of them, or
    /// with `count` only those around the selection and the rows shown
    /// last frame. `None` for an empty list.
    fn ask_page(&self, width: u16, rows: u16) -> Option<Page> {
        if !self.has_count {
            let items = self.render_items((width, mlua::Value::Nil, mlua::Value::Nil, rows));
            let count = items.len();
            let (selected, last) = self.selected_index(count);
            return (count > 0).then_some(Page {
                first: 0,
                count,
                items,
                selected,
                last,
            });
        }
        let count = match self.handle.try_call::<_, mlua::Value>("count", ()) {
            CallOutcome::Ok(n) => n.as_integer().and_then(|n| usize::try_from(n).ok()),
            _ => None,
        }
        .filter(|&n| n > 0)?;
        let (selected, last) = self.selected_index(count);
        let height = rows;
        let rows = usize::from(rows).max(1);
        let mut first = self.list_offset.get().min(count - 1);
        if let Some(s) = selected {
            first = first.min(s);
        }
        let bottom = match (selected, last) {
            (Some(s), Some(l)) => Some(l.clamp(s, s + rows - 1)),
            (s, l) => s.or(l),
        };
        if let Some(b) = bottom.filter(|&b| b >= first + rows) {
            first = b + 1 - rows;
        }
        let n = rows.min(count - first);
        let mut items = self.render_items((width, first + 1, n, height));
        items.truncate(n);
        (!items.is_empty()).then_some(Page {
            first,
            count,
            items,
            selected,
            last,
        })
    }

    /// Ask Lua what to show in a window `rows` tall inside: `items()`,
    /// or `render()` when there are no items.
    fn ask_content(&self, width: u16, rows: u16) -> Content {
        if self.has_items
            && let Some(page) = self.ask_page(width, rows)
        {
            return Content::List(page);
        }
        Content::Text(if self.has_render {
            self.render_lines(width, rows)
        } else {
            Vec::new()
        })
    }

    /// Read `selected()` from the spec: the selected item and the last
    /// one to show along with it. Lua side is 1-based; we convert to
    /// ratatui's 0-based here. Out-of-range or non-numeric values
    /// become `None`.
    fn selected_index(&self, item_count: usize) -> (Option<usize>, Option<usize>) {
        let index = |value: mlua::Value| {
            let zero = usize::try_from(value.as_integer()?.checked_sub(1)?).ok()?;
            (zero < item_count).then_some(zero)
        };
        match self
            .handle
            .try_call::<_, (mlua::Value, mlua::Value)>("selected", ())
        {
            CallOutcome::Ok((selected, last)) => (index(selected), index(last)),
            _ => (None, None),
        }
    }

    /// Run the Lua side of `handle_key` and return the host action
    /// the script asked for.
    ///
    /// Three outcomes:
    /// - **No `handle_key` field** → `KeyAction::Ignore`. Mirrors
    ///   the Component trait's default impl: the spec opts out of
    ///   keymap consumption and the event flows to the base layer.
    /// - **Lua returned `nil`** → `KeyAction::Consume`. The handler
    ///   ran, decided "this isn't mine", but doesn't want the base
    ///   layer to see it either.
    /// - **Lua returned a table** → its `close` / `ignore` flags map
    ///   directly to `Window::close` / `Window::ignore`. Anything
    ///   else (including a malformed table or a runtime error) logs
    ///   a warning and falls back to `Consume` so a buggy plugin
    ///   can't accidentally leak its keys to the rest of the app.
    fn dispatch_key(&self, event: KeyEvent) -> KeyAction {
        let key = match self.build_key_table(event) {
            Ok(k) => k,
            Err(e) => {
                log::warn!(
                    "lua[{}]: build_key_table failed: {}",
                    self.handle.log_tag(),
                    e
                );
                return KeyAction::Consume;
            }
        };
        match self.handle.try_call::<_, mlua::Value>("handle_key", key) {
            CallOutcome::Ok(ret) => KeyAction::from_lua_return(ret),
            CallOutcome::Missing => KeyAction::Ignore,
            CallOutcome::Errored => KeyAction::Consume,
        }
    }

    /// Render the spec's `render()` output as a free-form
    /// Paragraph. Used for help-style content and as the
    /// empty-state fallback when a list-driven plugin returns no
    /// items yet.
    fn render_paragraph(
        &self,
        win: &mut RenderWindow,
        outer: ratatui::layout::Rect,
        inner: ratatui::layout::Rect,
        raw_lines: &[Spans],
    ) {
        let body = win.style(StyleKind::Body);

        let lines: Vec<Line<'static>> = raw_lines
            .iter()
            .flat_map(|spans| wrap_styled_line(spans, inner.width))
            .map(|spans| {
                let rendered: Vec<Span<'static>> = spans
                    .into_iter()
                    .map(|(text, kind)| Span::styled(text, win.style(kind)))
                    .collect();
                Line::from(rendered)
            })
            .collect();
        let total_lines = u16::try_from(lines.len()).unwrap_or(u16::MAX);

        let mut offset = self.scroll_offset.get();
        // Clamp against the freshly-rendered line count so PageDown
        // overshoot self-corrects here (and the offset never traps
        // the section in blank space).
        let max_offset = total_lines.saturating_sub(inner.height);
        if offset > max_offset {
            offset = max_offset;
        }
        self.scroll_offset.set(offset);

        let paragraph = Paragraph::new(lines).style(body).scroll((offset, 0));
        win.render_widget(paragraph, inner);
        win.scrollbar(outer, total_lines, offset, inner.height);
    }

    /// Render a page of the spec's items as a stateful
    /// `ratatui::List`. ratatui handles per-frame
    /// scroll-to-selected via `ListState.offset`; we just feed it
    /// the selection within the page and keep the offset it lands on
    /// across frames.
    fn render_list(
        &self,
        win: &mut RenderWindow,
        outer: ratatui::layout::Rect,
        inner: ratatui::layout::Rect,
        page: &Page,
    ) {
        let body = win.style(StyleKind::Body);
        let highlight_style = win.style(StyleKind::Highlight);

        // Materialise items as ratatui ListItems. Each item is a
        // `Vec<Line>` (1+ lines) so a quake-style "M5.7 Tokyo /
        // 2h ago" lands as a 2-line ListItem.
        //
        // Each input line is run through `wrap_styled_line` first
        // so long content (wiki article titles, …) wraps at the inner width instead of
        // truncating at the right edge. ratatui's `List` natively
        // supports multi-line items, so a single Lua-side line that
        // wraps to two display rows just makes the ListItem two
        // rows tall. Selection still picks the whole logical item.
        let list_items: Vec<ListItem<'static>> = page
            .items
            .iter()
            .map(|item_lines| {
                let lines: Vec<Line<'static>> = item_lines
                    .iter()
                    .flat_map(|spans| {
                        wrap_styled_line(spans, inner.width)
                            .into_iter()
                            .map(|wrapped_spans| {
                                let rendered: Vec<Span<'static>> = wrapped_spans
                                    .into_iter()
                                    .map(|(text, kind)| Span::styled(text, win.style(kind)))
                                    .collect();
                                Line::from(rendered)
                            })
                    })
                    .collect();
                ListItem::new(lines)
            })
            .collect();

        let in_page = |i: Option<usize>| {
            i.and_then(|i| i.checked_sub(page.first))
                .filter(|&i| i < list_items.len())
        };
        let mut state = ListState::default()
            .with_offset(self.list_offset.get().saturating_sub(page.first))
            .with_selected(in_page(page.selected));
        if let Some(last) = page.last {
            let last = last.saturating_sub(page.first).min(list_items.len() - 1);
            let heights = list_items[..=last].iter().rev().map(ListItem::height);
            *state.offset_mut() = state.offset().max(first_shown(heights, inner.height));
        }

        let list = List::new(list_items)
            .style(body)
            .highlight_style(highlight_style);
        win.render_stateful_widget(list, inner, &mut state);
        let offset = page.first + state.offset();
        self.list_offset.set(offset);

        // Approximate: rail length = inner.height (one row per
        // item is the simple case; multi-line items shrink the
        // ratio but the indicator still tells the right story).
        let total = u16::try_from(page.count).unwrap_or(u16::MAX);
        let viewport_items = total.min(inner.height);
        let offset = u16::try_from(offset).unwrap_or(u16::MAX);
        win.scrollbar(outer, total, offset, viewport_items);
    }

    fn build_key_table(&self, event: KeyEvent) -> mlua::Result<Table> {
        let table = self.handle.lua().create_table()?;
        let (code, ch) = key_code_to_lua(event.code);
        table.set("code", code)?;
        if let Some(c) = ch {
            // `char` is set only for printable Char(c) events; the
            // Lua side reads it as `key.char` when `key.code ==
            // "Char"`. Other key codes leave it unset / nil.
            table.set("char", c.to_string())?;
        }
        table.set(
            "name",
            ttymap_shared::key::KeyBinding::name_of(event.code, event.modifiers),
        )?;
        table.set("ctrl", event.modifiers.contains(KeyModifiers::CONTROL))?;
        table.set("shift", event.modifiers.contains(KeyModifiers::SHIFT))?;
        table.set("alt", event.modifiers.contains(KeyModifiers::ALT))?;
        Ok(table)
    }
}

impl Component for LuaCardComponent {
    fn handle_key(&mut self, event: KeyEvent, win: &mut Window) {
        let action = self.dispatch_key(event);

        // When the Lua spec didn't consume the event, the bridge
        // applies built-in scroll keys so overflow content is
        // reachable without every plugin re-implementing it.
        // Plugins that *want* one of these (e.g. aircraft uses
        // Up / Down to pick a row) consume by returning nil —
        // those never reach this branch.
        //
        // j / k and C-u / C-d stay untouched here and pass through
        // to the base layer (map pan / half-page pan). Letting them
        // scroll the focused section instead would steal navigation
        // keys the user is in the middle of using; the dedicated
        // PageUp / PageDown / C-n / C-p / Home / End cover the
        // intra-section case without that ambiguity.
        if action == KeyAction::Ignore {
            let cur = self.scroll_offset.get();
            let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
            let page = self.last_inner_height.get().max(1);
            let next = match (event.code, ctrl) {
                (KeyCode::Down, false) => Some(cur.saturating_add(1)),
                (KeyCode::Up, false) => Some(cur.saturating_sub(1)),
                (KeyCode::Char('n'), true) => Some(cur.saturating_add(1)),
                (KeyCode::Char('p'), true) => Some(cur.saturating_sub(1)),
                (KeyCode::PageDown, _) => Some(cur.saturating_add(page)),
                (KeyCode::PageUp, _) => Some(cur.saturating_sub(page)),
                (KeyCode::Home, _) => Some(0),
                (KeyCode::End, _) => Some(u16::MAX),
                _ => None,
            };
            if let Some(v) = next {
                self.scroll_offset.set(v);
                return; // consumed
            }
        }

        // Host-side jump / frame.export the callback queued hits the
        // shared `OpsBuffer`, not per-window receivers. App drains
        // it centrally each frame.
        match action {
            KeyAction::Close => win.close(),
            KeyAction::Ignore => win.ignore(),
            KeyAction::Consume => {}
        }
    }

    fn render(&self, win: &mut RenderWindow) {
        if !self.has_render && !self.has_items {
            // Marker-only / map-only cards opt out of side-area
            // chrome; without this guard we'd paint an empty framed
            // Paragraph over the map.
            return;
        }
        let area = win.area();
        let inner = win.panel(area, self.display);
        // Snapshot the slot's content height so handle_key can use
        // it as the page step for PageUp / PageDown / C-d / C-u
        // without computing layout itself.
        self.last_inner_height.set(inner.height);

        let content = self
            .content
            .take()
            .unwrap_or_else(|| self.ask_content(inner.width, inner.height));
        match content {
            Content::List(page) => self.render_list(win, area, inner, &page),
            Content::Text(lines) => self.render_paragraph(win, area, inner, &lines),
        }
    }

    fn measure(&self, width: u16, height: u16) -> Option<u16> {
        if !self.has_render && !self.has_items {
            return None;
        }
        let inner = width.saturating_sub(2);
        let content = self.ask_content(inner, height.saturating_sub(2));
        let lines: usize = match &content {
            Content::List(page) if page.first > 0 => usize::MAX,
            Content::List(page) => page.items.iter().flatten().map(|l| wrapped(l, inner)).sum(),
            Content::Text(lines) => lines.iter().map(|l| wrapped(l, inner)).sum(),
        };
        self.content.replace(Some(content));
        Some(u16::try_from(lines).unwrap_or(u16::MAX).saturating_add(2))
    }

    fn name(&self) -> &'static str {
        self.display
    }

    fn keys(&self) -> Vec<(String, String)> {
        self.keys.clone()
    }

    fn placement(&self) -> ttymap_tui::compositor::Placement {
        ttymap_tui::compositor::Placement::Window
    }

    fn place(&self) -> Place {
        self.place
    }

    fn size(&self) -> Size {
        self.size
    }
}

// ── Helpers ────────────────────────────────────────────────────────

/// The fields `window.open` reads.
const SPEC_FIELDS: &[&str] = &[
    "name",
    "place",
    "width",
    "height",
    "render",
    "items",
    "count",
    "selected",
    "handle_key",
    "keys",
];

/// The place and the outer size of the window named `name`: each part
/// from `ttymap.opt.windows[name]`, else the spec, else the default. An
/// unusable part in the config logs a warning and falls through; one in
/// the spec is an error.
fn resolve(lua: &Lua, spec: &Table, name: &str) -> mlua::Result<(Place, Size)> {
    let windows = lua
        .globals()
        .get::<Table>("ttymap")
        .and_then(|t| t.get::<Table>("opt"))
        .and_then(|t| t.get::<mlua::Value>("windows"))
        .unwrap_or(mlua::Value::Nil);
    let configured = match windows {
        mlua::Value::Table(t) => t.get(name).unwrap_or(mlua::Value::Nil),
        mlua::Value::Nil => mlua::Value::Nil,
        other => {
            log::warn!(
                "ttymap.opt.windows: expected a table, got {}",
                other.type_name()
            );
            mlua::Value::Nil
        }
    };
    let (setting, problems) = read_setting(&configured, &format!("ttymap.opt.windows.{name}"));
    for problem in problems {
        log::warn!("{problem}");
    }
    let requested = match spec.get::<mlua::Value>("place")? {
        mlua::Value::Nil => None,
        mlua::Value::String(s) => match Place::parse(&s.to_string_lossy()) {
            Some(place) => Some(place),
            None => {
                return Err(unknown_value(
                    "window.open: place",
                    &s.to_string_lossy(),
                    Place::NAMES,
                ));
            }
        },
        other => {
            return Err(mlua::Error::runtime(format!(
                "window.open: place must be a string, got {}",
                other.type_name()
            )));
        }
    };
    let wish = |field: &str| -> mlua::Result<Option<u16>> {
        cells(&spec.get(field)?)
            .map_err(|e| mlua::Error::runtime(format!("window.open: {field} {e}")))
    };
    let (width, height) = (wish("width")?, wish("height")?);
    let outer = |inner: Option<u16>| inner.map(|n| n.saturating_add(2));
    Ok((
        setting.place.or(requested).unwrap_or_default(),
        Size {
            width: outer(setting.width.or(width)),
            height: outer(setting.height.or(height)),
        },
    ))
}

/// What a `ttymap.opt.windows` entry sets: the window's place, and the
/// cells it asks for inside its border.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Setting {
    pub place: Option<Place>,
    pub width: Option<u16>,
    pub height: Option<u16>,
}

/// Read a `ttymap.opt.windows` entry named `what`: a place, or a table of
/// `place`, `width` and `height`. A part that is wrong is left out and
/// said in the returned problems.
pub(crate) fn read_setting(value: &mlua::Value, what: &str) -> (Setting, Vec<String>) {
    let mut problems = Vec::new();
    let mut place = |value: &mlua::Value, what: &str| {
        let got = match value {
            mlua::Value::Nil => return None,
            mlua::Value::String(s) => {
                let text = s.to_string_lossy();
                if let Some(place) = Place::parse(&text) {
                    return Some(place);
                }
                format!("{text:?}")
            }
            other => other.type_name().to_string(),
        };
        problems.push(format!(
            "{what}: unknown place {got} (expected {})",
            Place::NAMES.join(", ")
        ));
        None
    };
    let mlua::Value::Table(t) = value else {
        let place = place(value, what);
        return (
            Setting {
                place,
                ..Setting::default()
            },
            problems,
        );
    };
    let place = place(
        &t.get("place").unwrap_or(mlua::Value::Nil),
        &format!("{what}.place"),
    );
    match check_keys(t, what, &["place", "width", "height"]) {
        Ok(()) => {}
        Err(mlua::Error::RuntimeError(e)) => problems.push(e),
        Err(e) => problems.push(e.to_string()),
    }
    let mut wish = |field: &str| {
        cells(&t.get(field).unwrap_or(mlua::Value::Nil))
            .map_err(|e| problems.push(format!("{what}.{field} {e}")))
            .ok()
            .flatten()
    };
    let (width, height) = (wish("width"), wish("height"));
    (
        Setting {
            place,
            width,
            height,
        },
        problems,
    )
}

/// A size in cells: a number of 1 or more, its fraction dropped. `Err`
/// says what is wrong with it.
fn cells(value: &mlua::Value) -> Result<Option<u16>, String> {
    let n = match value {
        mlua::Value::Nil => return Ok(None),
        mlua::Value::Integer(n) => *n as f64,
        mlua::Value::Number(n) => *n,
        other => return Err(format!("must be a number, got {}", other.type_name())),
    };
    if n >= 1.0 {
        Ok(Some(n.min(f64::from(u16::MAX)) as u16))
    } else {
        Err(format!("must be 1 or more, got {n}"))
    }
}

/// Word-wrap a single styled line so it fits inside `max_width`
/// terminal cells, returning one or more output rows. Each row is
/// itself a list of styled spans — the wrap walks word by word and
/// merges adjacent same-style runs back together so multi-style
/// lines (e.g. "Japan · Golden Route   10-14 days") preserve their
/// per-segment colours across the break.
///
/// Whitespace boundaries drive the break (`split_inclusive` keeps
/// the trailing space on each word so the right edge doesn't end on
/// a leftover blank). A word wider than a whole row (a URL, Japanese
/// text) starts where the line is and breaks between characters.
///
/// Fast path: when the line already fits, returns `[input.to_vec()]`
/// without copying spans.
fn wrap_styled_line(spans: &[(String, StyleKind)], max_width: u16) -> Vec<Spans> {
    if max_width == 0 {
        return vec![spans.to_vec()];
    }
    let max_w = max_width as usize;
    let total: usize = spans.iter().map(|(s, _)| s.as_str().width()).sum();
    if total <= max_w {
        return vec![spans.to_vec()];
    }

    let mut out = Rows {
        rows: vec![Vec::new()],
        width: 0,
        max: max_w,
    };
    for (text, style) in spans {
        for word in text.split_inclusive(char::is_whitespace) {
            if word.width() <= max_w {
                out.push(word, word.width(), *style);
                continue;
            }
            let mut utf8 = [0; 4];
            for ch in word.chars() {
                out.push(ch.encode_utf8(&mut utf8), ch.width().unwrap_or(0), *style);
            }
        }
    }
    out.rows
}

/// Index of the first of the items that fit in `rows`, given the heights
/// of all of them from the last one up.
fn first_shown(heights: impl ExactSizeIterator<Item = usize>, rows: u16) -> usize {
    let mut room = usize::from(rows);
    let count = heights.len();
    let fit = heights
        .take_while(|&h| {
            let fits = h <= room;
            room = room.saturating_sub(h);
            fits
        })
        .count();
    count - fit.max(1)
}

/// Rows `spans` takes at `max_width`.
fn wrapped(spans: &[(String, StyleKind)], max_width: u16) -> usize {
    wrap_styled_line(spans, max_width).len()
}

/// The rows a line is being wrapped into.
struct Rows {
    rows: Vec<Spans>,
    /// Columns taken in the last row.
    width: usize,
    max: usize,
}

impl Rows {
    /// Append `text`, `width` columns wide, on a new row if the last
    /// one has no room. An empty row takes anything.
    fn push(&mut self, text: &str, width: usize, style: StyleKind) {
        if self.width + width > self.max && self.width > 0 {
            self.rows.push(Vec::new());
            self.width = 0;
        }
        let row = self.rows.last_mut().expect("at least one row");
        match row.last_mut() {
            Some(last) if last.1 == style => last.0.push_str(text),
            _ => row.push((text.to_string(), style)),
        }
        self.width += width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal helper: build a `LuaCardComponent` from a Lua source
    /// snippet that returns the spec table directly. `window.open`
    /// gets its spec the same way — caller-side `eval`, resulting
    /// Table handed in. Bypasses the whole `register_*` dance because
    /// these tests exercise component behaviour, not registration.
    fn make(source: &str, log_tag: &'static str) -> LuaCardComponent {
        let lua = mlua::Lua::new();
        let spec: Table = lua.load(source).eval().expect("eval spec");
        LuaCardComponent::from_spec(lua, spec, log_tag).expect("from_spec")
    }

    #[test]
    fn display_picks_up_spec_name() {
        let c = make(
            r#"return { name = "International Space Station", render = function() return {} end }"#,
            "iss",
        );
        assert_eq!(c.name(), "International Space Station");
    }

    #[test]
    fn display_falls_back_to_log_tag_when_spec_omits_name() {
        let c = make(r#"return {}"#, "anon");
        assert_eq!(c.name(), "anon");
    }

    #[test]
    fn render_lines_round_trip_through_lua() {
        let c = make(
            r#"return {
                name = "demo",
                render = function() return { "alpha", "beta", "gamma" } end,
            }"#,
            "demo",
        );
        let lines = c.render_lines(80, 24);
        let texts: Vec<&str> = lines.iter().map(|spans| spans[0].0.as_str()).collect();
        assert_eq!(texts, vec!["alpha", "beta", "gamma"]);
        assert!(lines.iter().all(|spans| spans[0].1 == StyleKind::Body));
    }

    #[test]
    fn render_lines_recovers_when_lua_throws() {
        let c = make(
            r#"return {
                name = "broken",
                render = function() error("kaboom") end,
            }"#,
            "broken",
        );
        // Should not panic — error is logged, we get an empty result.
        assert!(c.render_lines(80, 24).is_empty());
    }

    #[test]
    fn render_lines_recovers_when_field_is_missing() {
        let c = make(r#"return { name = "noop" }"#, "noop");
        assert!(c.render_lines(80, 24).is_empty());
    }

    /// The place of a card opened with `spec` while
    /// `ttymap.opt.windows` is `windows` (both Lua expressions).
    fn place_of(windows: &str, spec: &str) -> Place {
        let lua = mlua::Lua::new();
        lua.load(format!("ttymap = {{ opt = {{ windows = {windows} }} }}"))
            .exec()
            .expect("set opt");
        let spec: Table = lua.load(format!("return {spec}")).eval().expect("spec");
        LuaCardComponent::from_spec(lua, spec, "tag")
            .expect("from_spec")
            .place()
    }

    #[test]
    fn place_without_a_request_is_left() {
        assert_eq!(place_of("{}", r#"{ name = "demo" }"#), Place::Left);
    }

    #[test]
    fn place_comes_from_the_spec() {
        assert_eq!(
            place_of("{}", r#"{ name = "demo", place = "center" }"#),
            Place::Center
        );
    }

    #[test]
    fn place_in_init_lua_beats_the_spec() {
        assert_eq!(
            place_of(
                r#"{ demo = "right" }"#,
                r#"{ name = "demo", place = "center" }"#
            ),
            Place::Right
        );
    }

    #[test]
    fn unknown_place_in_init_lua_falls_to_the_spec() {
        assert_eq!(
            place_of(
                r#"{ demo = "top" }"#,
                r#"{ name = "demo", place = "center" }"#
            ),
            Place::Center
        );
    }

    #[test]
    fn an_unknown_place_in_the_spec_is_an_error() {
        for (bad, expected) in [
            (
                r#""top""#,
                r#"window.open: place: unknown "top" (expected "left", "right", "center")"#,
            ),
            ("1", "window.open: place must be a string, got integer"),
            ("{}", "window.open: place must be a string, got table"),
        ] {
            let lua = mlua::Lua::new();
            let spec: Table = lua
                .load(format!(r#"return {{ name = "demo", place = {bad} }}"#))
                .eval()
                .expect("spec");
            let err = LuaCardComponent::from_spec(lua, spec, "tag")
                .err()
                .expect(bad)
                .to_string();
            assert!(err.contains(expected), "{bad}: {err}");
        }
    }

    #[test]
    fn an_unknown_spec_field_is_an_error() {
        let lua = mlua::Lua::new();
        let spec: Table = lua
            .load(r#"return { name = "demo", title = "Demo" }"#)
            .eval()
            .expect("spec");
        let err = LuaCardComponent::from_spec(lua, spec, "tag")
            .err()
            .expect("title")
            .to_string();
        assert!(
            err.contains(r#"window.open: unknown field "title" (name, place"#),
            "{err}"
        );
    }

    #[test]
    fn broken_place_settings_fall_to_the_spec() {
        let spec = r#"{ name = "demo", place = "right" }"#;
        for windows in ["nil", r#""x""#, "{ demo = 1 }"] {
            assert_eq!(place_of(windows, spec), Place::Right, "{windows}");
        }
    }

    #[test]
    fn place_needs_no_ttymap_global() {
        let c = make(r#"return { place = "right" }"#, "demo");
        assert_eq!(c.place(), Place::Right);
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn missing_handler_dispatches_to_ignore() {
        let c = make(r#"return { name = "noop" }"#, "noop");
        assert_eq!(c.dispatch_key(key(KeyCode::Esc)), KeyAction::Ignore);
    }

    #[test]
    fn handler_returning_nil_consumes() {
        let c = make(
            r#"return {
                name = "modal",
                handle_key = function(_) return nil end,
            }"#,
            "modal",
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Char('a'))), KeyAction::Consume);
    }

    #[test]
    fn handler_returning_close_table_closes() {
        let c = make(
            r#"return {
                name = "esc",
                handle_key = function(k)
                    if k.code == "Esc" then return { close = true } end
                    return nil
                end,
            }"#,
            "esc",
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Esc)), KeyAction::Close);
        assert_eq!(c.dispatch_key(key(KeyCode::Char('x'))), KeyAction::Consume);
    }

    #[test]
    fn a_key_carries_its_name_in_the_binding_notation() {
        let c = make(
            r#"return {
                name = "names",
                handle_key = function(k)
                    if k.name == "C-n" or k.name == "F12" or k.name == "Down" or k.name == "X" then
                        return { close = true }
                    end
                    return { ignore = true }
                end,
            }"#,
            "names",
        );
        let with = |code, m| KeyEvent::new(code, m);
        assert_eq!(
            c.dispatch_key(with(KeyCode::Char('n'), KeyModifiers::CONTROL)),
            KeyAction::Close
        );
        assert_eq!(c.dispatch_key(key(KeyCode::F(12))), KeyAction::Close);
        assert_eq!(c.dispatch_key(key(KeyCode::Down)), KeyAction::Close);
        assert_eq!(
            c.dispatch_key(with(KeyCode::Char('X'), KeyModifiers::SHIFT)),
            KeyAction::Close
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Char('n'))), KeyAction::Ignore);
        assert_eq!(
            c.dispatch_key(with(KeyCode::Char('n'), KeyModifiers::ALT)),
            KeyAction::Ignore
        );
    }

    #[test]
    fn handler_returning_ignore_table_ignores() {
        let c = make(
            r#"return {
                name = "passthrough",
                handle_key = function(_) return { ignore = true } end,
            }"#,
            "passthrough",
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Char('q'))), KeyAction::Ignore);
    }

    #[test]
    fn handler_runtime_error_falls_back_to_consume() {
        let c = make(
            r#"return {
                name = "broken",
                handle_key = function(_) error("kaboom") end,
            }"#,
            "broken",
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Char('a'))), KeyAction::Consume);
    }

    #[test]
    fn handler_returning_unknown_value_consumes() {
        let c = make(
            r#"return {
                name = "weird",
                handle_key = function(_) return "yolo" end,
            }"#,
            "weird",
        );
        assert_eq!(c.dispatch_key(key(KeyCode::Char('z'))), KeyAction::Consume);
    }

    // Close coverage moved to `ops_close_handle::tests::close_enqueues_op_close_idempotent`:
    // the close path no longer goes through Component::poll, so the
    // CloseFlag polling tests retire with the flag itself.

    // ── measuring ────────────────────────────────────────────────

    /// Rows of a screen with only `card` open, its window at the left
    /// or (60 wide) the center of a large map.
    fn painted(compositor: &ttymap_tui::compositor::Compositor) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};
        use ttymap_tui::theme::{DARK, UiTheme};
        let theme = UiTheme::from_palette(&DARK);
        let mut terminal = Terminal::new(TestBackend::new(200, 100)).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                ttymap_tui::compositor::render::paint(
                    compositor,
                    f.buffer_mut(),
                    area,
                    0,
                    40,
                    &theme,
                )
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..100)
            .map(|y| (0..200).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn measure_matches_what_is_drawn() {
        let japanese = format!("{}終", "東".repeat(99));
        let contents = [
            ("short", r#""one", "two", "終""#.to_string()),
            (
                "english",
                format!(r#""{}終""#, "lorem ipsum dolor ".repeat(12)),
            ),
            ("japanese", format!(r#""{japanese}""#)),
            ("indented", format!(r#""  {japanese}""#)),
        ];
        for (place, width) in [("left", 40), ("center", 60)] {
            for field in ["items", "render", "paged"] {
                for (case, lines) in &contents {
                    let card = make(
                        &format!(
                            r#"local function lines()
                                 local out = {{}}
                                 for _, t in ipairs({{ {lines} }}) do
                                     out[#out + 1] = {{ {{ text = t }} }}
                                 end
                                 return out
                               end
                               local paged = {{
                                   count = function() return #lines() end,
                                   items = function(_, first, n)
                                       return {{ table.unpack(lines(), first, first + n - 1) }}
                                   end,
                               }}
                               local spec = paged
                               if "{field}" ~= "paged" then spec = {{ {field} = lines }} end
                               spec.name, spec.place = "demo", "{place}"
                               return spec"#
                        ),
                        "demo",
                    );
                    let measured = card.measure(width, 100).expect("a window");
                    let mut compositor = ttymap_tui::compositor::Compositor::new();
                    compositor.push(Box::new(card));
                    let rows = painted(&compositor);
                    let drawn = rows
                        .iter()
                        .filter_map(|r| r.split('│').nth(1))
                        .filter(|r| !r.trim().is_empty())
                        .count();
                    let what = format!("{field} {case} at {width}");
                    assert_eq!(usize::from(measured) - 2, drawn, "{what}");
                    assert!(rows.iter().any(|r| r.contains('終')), "{what}: cut short");
                }
            }
        }
    }

    #[test]
    fn measure_of_a_card_without_content_is_none() {
        let c = make(r#"return { name = "marker" }"#, "marker");
        assert_eq!(c.measure(40, 100), None);
    }

    #[test]
    fn measure_falls_back_to_render_for_an_empty_list() {
        let c = make(
            r#"return {
                items = function() return {} end,
                render = function() return { "nothing", "yet" } end,
            }"#,
            "demo",
        );
        assert_eq!(c.measure(40, 100), Some(4));
    }

    #[test]
    fn content_is_asked_for_once_per_frame() {
        for field in ["items", "render"] {
            let lua = mlua::Lua::new();
            let spec: Table = lua
                .load(format!(
                    r#"calls = 0
                       return {{ {field} = function()
                           calls = calls + 1
                           return {{ {{ {{ text = "call " .. calls }} }} }}
                       end }}"#
                ))
                .eval()
                .expect("spec");
            let card = LuaCardComponent::from_spec(lua.clone(), spec, "demo").expect("from_spec");
            let mut compositor = ttymap_tui::compositor::Compositor::new();
            compositor.push(Box::new(card));
            for frame in 1..=2 {
                let rows = painted(&compositor);
                assert_eq!(lua.globals().get::<i64>("calls").unwrap(), frame, "{field}");
                let want = format!("call {frame}");
                assert!(rows.iter().any(|r| r.contains(&want)), "{field}: {want}");
            }
        }
    }

    #[test]
    fn content_is_told_how_wide_it_may_be() {
        for (place, width) in [("left", 38), ("center", 58)] {
            for field in ["items", "render"] {
                let card = make(
                    &format!(
                        r#"return {{ place = "{place}", {field} = function(width)
                            return {{ {{ {{ text = "width " .. width }} }} }}
                        end }}"#
                    ),
                    "demo",
                );
                let mut compositor = ttymap_tui::compositor::Compositor::new();
                compositor.push(Box::new(card));
                let want = format!("width {width}");
                let rows = painted(&compositor);
                assert!(rows.iter().any(|r| r.contains(&want)), "{field}: {want}");
            }
        }
    }

    /// A list of `count` items `<1>`, `<2>`, … that tells the host its
    /// `count` when `paged`, and logs each `items` call in `asked`.
    #[test]
    fn content_is_told_the_size_inside() {
        let spec = |place: &str, size: &str, field: &str| {
            let args = match field {
                "render" => "width, height",
                _ => "width, first, n, height",
            };
            format!(
                r#"return {{ place = "{place}", {size}
                    count = {paged},
                    {field} = function({args})
                        return {{ {{ {{ text = "size " .. width .. "x" .. height }} }} }}
                    end }}"#,
                paged = if field == "paged" {
                    "function() return 1 end"
                } else {
                    "nil"
                },
                field = if field == "paged" { "items" } else { field },
            )
        };
        for (place, size, want) in [
            ("left", "", "size 38x56"),
            ("right", "", "size 38x56"),
            ("center", "", "size 58x95"),
            ("left", "width = 50, height = 30,", "size 50x30"),
            ("right", "width = 300, height = 300,", "size 174x95"),
            ("center", "width = 70, height = 20,", "size 70x20"),
        ] {
            for field in ["items", "paged", "render"] {
                let card = make(&spec(place, size, field), "demo");
                let mut compositor = ttymap_tui::compositor::Compositor::new();
                compositor.push(Box::new(card));
                let rows = painted(&compositor);
                assert!(
                    rows.iter().any(|r| r.contains(want)),
                    "{place} {size} {field}: {want}"
                );
            }
        }
    }

    /// The outer size of a card opened with `spec` while
    /// `ttymap.opt.windows` is `windows` (both Lua expressions).
    fn size_of(windows: &str, spec: &str) -> (Place, Size) {
        let lua = mlua::Lua::new();
        lua.load(format!("ttymap = {{ opt = {{ windows = {windows} }} }}"))
            .exec()
            .expect("set opt");
        let spec: Table = lua.load(format!("return {spec}")).eval().expect("spec");
        let c = LuaCardComponent::from_spec(lua, spec, "tag").expect("from_spec");
        (c.place(), c.size())
    }

    fn outer(width: Option<u16>, height: Option<u16>) -> Size {
        Size { width, height }
    }

    #[test]
    fn size_counts_the_cells_inside_the_border() {
        let spec = r#"{ name = "demo", width = 50, height = 30 }"#;
        assert_eq!(size_of("{}", spec).1, outer(Some(52), Some(32)));
        let spec = r#"{ name = "demo", width = 2.9 }"#;
        assert_eq!(size_of("{}", spec).1, outer(Some(4), None));
        let spec = r#"{ name = "demo", width = 1e9 }"#;
        assert_eq!(size_of("{}", spec).1, outer(Some(u16::MAX), None));
        assert_eq!(size_of("{}", r#"{ name = "demo" }"#).1, Size::default());
    }

    #[test]
    fn size_in_init_lua_beats_the_spec_part_by_part() {
        let spec = r#"{ name = "demo", place = "center", width = 50, height = 30 }"#;
        assert_eq!(
            size_of(r#"{ demo = { width = 60 } }"#, spec),
            (Place::Center, outer(Some(62), Some(32)))
        );
        assert_eq!(
            size_of(r#"{ demo = { place = "right", height = 10 } }"#, spec),
            (Place::Right, outer(Some(52), Some(12)))
        );
        assert_eq!(
            size_of(r#"{ demo = "left" }"#, spec),
            (Place::Left, outer(Some(52), Some(32)))
        );
        assert_eq!(
            size_of(
                r#"{ demo = { width = "wide", height = 0, size = 3 } }"#,
                spec
            ),
            (Place::Center, outer(Some(52), Some(32))),
            "what is wrong falls to the spec"
        );
    }

    #[test]
    fn a_size_that_is_not_one_or_more_cells_is_an_error() {
        for (bad, expected) in [
            (
                r#"width = "wide""#,
                "window.open: width must be a number, got string",
            ),
            ("width = 0", "window.open: width must be 1 or more, got 0"),
            (
                "height = -3",
                "window.open: height must be 1 or more, got -3",
            ),
            (
                "height = 0/0",
                "window.open: height must be 1 or more, got NaN",
            ),
            (
                "height = {}",
                "window.open: height must be a number, got table",
            ),
        ] {
            let lua = mlua::Lua::new();
            let spec: Table = lua
                .load(format!(r#"return {{ name = "demo", {bad} }}"#))
                .eval()
                .expect("spec");
            let err = LuaCardComponent::from_spec(lua, spec, "tag")
                .err()
                .expect(bad)
                .to_string();
            assert!(err.contains(expected), "{bad}: {err}");
        }
    }

    fn numbered(count: usize, paged: bool) -> String {
        format!(
            r#"asked = {{}}
               return {{
                   place = "center",
                   count = {paged} and function() return {count} end or nil,
                   items = function(_, first, n)
                       first, n = first or 1, n or {count}
                       asked[#asked + 1] = {{ first, n }}
                       local out = {{}}
                       for i = first, first + n - 1 do
                           out[#out + 1] = {{ {{ text = "<" .. i .. ">" }} }}
                       end
                       return out
                   end,
                   selected = function() return selected, last end,
               }}"#
        )
    }

    /// Items shown by a list of thirty in a window of nine rows, as the
    /// selection goes through `selections`: `(selected, last)`.
    fn visible(selections: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let unpaged = shown(&numbered(30, false), 30, selections).0;
        let paged = shown(&numbered(30, true), 30, selections).0;
        assert_eq!(unpaged, paged, "paged");
        unpaged
    }

    /// Two item indices: first and last, or first and how many.
    type Range = (usize, usize);

    /// First and last of the `count` items of `spec` shown in a window
    /// of nine rows as the selection goes through `selections`, and the
    /// `(first, n)` of each `items` call.
    fn shown(spec: &str, count: usize, selections: &[Range]) -> (Vec<Range>, Vec<Range>) {
        use ratatui::{Terminal, backend::TestBackend};
        use ttymap_tui::theme::{DARK, UiTheme};
        let lua = mlua::Lua::new();
        let spec: Table = lua.load(spec).eval().expect("spec");
        let card = LuaCardComponent::from_spec(lua.clone(), spec, "demo").expect("from_spec");
        let mut compositor = ttymap_tui::compositor::Compositor::new();
        compositor.push(Box::new(card));
        let theme = UiTheme::from_palette(&DARK);
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        let shown = selections
            .iter()
            .map(|&(selected, last)| {
                lua.globals().set("selected", selected).unwrap();
                lua.globals().set("last", last).unwrap();
                terminal
                    .draw(|f| {
                        let area = f.area();
                        ttymap_tui::compositor::render::paint(
                            &compositor,
                            f.buffer_mut(),
                            area,
                            0,
                            40,
                            &theme,
                        )
                    })
                    .unwrap();
                let buf = terminal.backend().buffer();
                let text: String = buf.content().iter().map(|c| c.symbol()).collect();
                let shown: Vec<usize> = (1..=count)
                    .filter(|i| text.contains(&format!("<{i}>")))
                    .collect();
                (shown[0], *shown.last().unwrap())
            })
            .collect();
        let asked = lua.globals().get::<Vec<Vec<usize>>>("asked").unwrap();
        let asked = asked.iter().map(|call| (call[0], call[1])).collect();
        (shown, asked)
    }

    #[test]
    fn a_list_shows_up_to_the_last_item_asked_for() {
        assert_eq!(visible(&[(8, 8), (8, 12)]), [(1, 9), (4, 12)]);
        assert_eq!(visible(&[(8, 30)]), [(8, 16)], "the selected one stays");
        assert_eq!(visible(&[(20, 20), (14, 16)]), [(12, 20), (12, 20)]);
        assert_eq!(visible(&[(1, 99)]), [(1, 9)], "there is no such item");
    }

    #[test]
    fn a_paged_list_is_asked_only_for_rows_that_fit() {
        let (shown, asked) = shown(
            &numbered(10_000, true),
            10_000,
            &[
                (1, 1),
                (2, 2),
                (10_000, 10_000),
                (5_000, 5_000),
                (4_990, 4_990),
            ],
        );
        assert_eq!(
            shown,
            [
                (1, 9),
                (1, 9),
                (9_992, 10_000),
                (5_000, 5_008),
                (4_990, 4_998)
            ]
        );
        let rows = 12 - 2;
        assert!(asked.iter().all(|&(_, n)| n <= rows), "{asked:?}");
        assert_eq!(asked[2].0 + asked[2].1 - 1, 10_000, "{asked:?}");
    }

    #[test]
    fn a_paged_list_keeps_its_scroll_while_the_selection_is_in_view() {
        let (shown, _) = shown(
            &numbered(100, true),
            100,
            &[(20, 20), (15, 15), (12, 12), (11, 11), (19, 19), (21, 21)],
        );
        assert_eq!(
            shown,
            [(12, 20), (12, 20), (12, 20), (11, 19), (11, 19), (13, 21)]
        );
    }

    #[test]
    fn a_paged_list_that_shrinks_under_its_scroll_shows_the_selection() {
        let spec = numbered(100, true).replace("return 100", "return count");
        let (shown, asked) = shown(&format!("count = 100 {spec}"), 100, &[(100, 100)]);
        assert_eq!((shown, asked), (vec![(92, 100)], vec![(92, 9)]));
        let lua = mlua::Lua::new();
        let table: Table = lua.load(format!("count = 100 {spec}")).eval().unwrap();
        let card = LuaCardComponent::from_spec(lua.clone(), table, "demo").unwrap();
        card.list_offset.set(91);
        lua.load("count, selected = 5, 5").exec().unwrap();
        match card.ask_content(38, 9) {
            Content::List(page) => assert_eq!((page.first, page.items.len()), (4, 1)),
            Content::Text(_) => panic!("a list"),
        }
    }

    #[test]
    fn an_empty_paged_list_shows_render_and_asks_for_no_items() {
        let lua = mlua::Lua::new();
        let spec: Table = lua
            .load(
                r#"asked = 0
                   return {
                       count = function() return 0 end,
                       items = function() asked = asked + 1 return {} end,
                       render = function() return { "Loading..." } end,
                   }"#,
            )
            .eval()
            .expect("spec");
        let card = LuaCardComponent::from_spec(lua.clone(), spec, "demo").expect("from_spec");
        assert_eq!(card.measure(40, 20), Some(3));
        assert_eq!(lua.globals().get::<i64>("asked").unwrap(), 0);
    }

    // ── wrap_styled_line ─────────────────────────────────────────

    fn span(text: &str, kind: StyleKind) -> (String, StyleKind) {
        (text.to_string(), kind)
    }

    #[test]
    fn wrap_styled_line_passes_through_when_input_fits() {
        let line = vec![span("short", StyleKind::Body)];
        let out = wrap_styled_line(&line, 80);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0], line);
    }

    #[test]
    fn wrap_styled_line_breaks_at_word_boundary() {
        // "alpha beta gamma" = "alpha "(6) + "beta "(5) + "gamma"(5)
        // = 16 cells. With max=10:
        //   row 1: "alpha "  (6, next "beta " would push to 11 > 10)
        //   row 2: "beta gamma"  (10, ≤ 10)
        let line = vec![span("alpha beta gamma", StyleKind::Body)];
        let out = wrap_styled_line(&line, 10);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][0].0, "alpha ");
        assert_eq!(out[1][0].0, "beta gamma");
    }

    #[test]
    fn wrap_styled_line_preserves_per_segment_styles_across_break() {
        // "Japan · " (muted) "Golden Route" (accent) "  " (body)
        // "10-14 days" (muted). Total ≈ 32 cells; with max=20 we
        // expect a break between "Route" and "10-14".
        let line = vec![
            span("Japan ", StyleKind::Muted),
            span("Route ", StyleKind::Accent),
            span("days", StyleKind::Muted),
        ];
        let out = wrap_styled_line(&line, 11);
        assert!(out.len() >= 2, "should wrap into at least 2 rows");
        // Each output span must carry its original style — no style
        // collapse to a single colour.
        let kinds_present: Vec<StyleKind> = out
            .iter()
            .flat_map(|row| row.iter().map(|(_, k)| *k))
            .collect();
        assert!(kinds_present.contains(&StyleKind::Muted));
        assert!(kinds_present.contains(&StyleKind::Accent));
    }

    #[test]
    fn wrap_styled_line_splits_a_word_wider_than_the_row() {
        let line = vec![
            span("  ", StyleKind::Body),
            span("東京都千代田区", StyleKind::Accent),
        ];
        let out = wrap_styled_line(&line, 7);
        let rows: Vec<String> = out
            .iter()
            .map(|row| row.iter().map(|(t, _)| t.as_str()).collect())
            .collect();
        assert_eq!(rows, vec!["  東京", "都千代", "田区"]);
    }

    #[test]
    fn wrap_styled_line_merges_adjacent_same_style_spans_within_wrapped_row() {
        // After wrapping, adjacent same-style words should land
        // back as one span in each output row (compactness — and
        // it lets ratatui draw them with one styled write).
        let line = vec![
            span("alpha ", StyleKind::Body),
            span("beta ", StyleKind::Body),
            span("gamma ", StyleKind::Body),
            span("delta", StyleKind::Body),
        ];
        let out = wrap_styled_line(&line, 12);
        // Whatever the row layout, each row should be exactly one
        // span (since every input span is the same style).
        for (i, row) in out.iter().enumerate() {
            assert_eq!(row.len(), 1, "row {i} should be one merged span");
        }
        assert!(out.len() >= 2, "should wrap into multiple rows");
    }
}
