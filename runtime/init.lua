-- Bundled defaults for ttymap. The order is the standard layered
-- one (system → bundled → user):
--
--   1. seed `ttymap.opt.*` defaults (bundled — shipping values)
--   2. wire bundled libs (`ttymap.notify` etc.) via `setup()`
--   3. activate the plugins shipped here via `require`
--   4. pull in the user's `~/.config/ttymap/init.lua`, so user
--      mutations / handle :remove() / user `require`s win
--   5. let `ttymap.pack` load the plugins that are not shipped, last,
--      so the user may have chosen among them
--
-- The user-config loader is a Lua lib (`ttymap.user_config`); Rust
-- never names the user-config path. To replace the bundled set
-- entirely, point `$TTYMAP_RUNTIME` at your own runtime layer with
-- its own `init.lua`.
--
-- These lines are the shipping defaults; the Rust seeds in
-- `ttymap-config/src/lib.rs` and `ttymap-engine/src/config.rs` apply
-- only where a line here is missing. Editing a line here changes the
-- shipping default (via PR); users
-- override per-leaf in their own init.lua.

------------------------------------------------------------
-- 1. ttymap.opt.map — initial viewport + zoom envelope.
------------------------------------------------------------
ttymap.opt.map.lat = 52.51298 -- Berlin
ttymap.opt.map.lon = 13.42012
ttymap.opt.map.zoom = nil -- nil → auto-zoom on startup. Set 0..max_zoom to pin.
ttymap.opt.map.max_zoom = 18.0 -- Upper bound on user zoom.
ttymap.opt.map.zoom_step = 0.2 -- Per-keypress zoom delta (`+` / `-`).

------------------------------------------------------------
-- ttymap.opt.render — visual theme, label language, 3D terrain, sky, 24-bit colors.
------------------------------------------------------------
ttymap.opt.render.style = "dark" -- "dark" | "bright"
ttymap.opt.render.language = "en" -- MVT label tag suffix, e.g. "en", "ja", "de"
ttymap.opt.render.terrain = true -- Mountains and valleys in the 3D view (AWS Terrain Tiles); false = flat ground
ttymap.opt.render.sky = true -- The 3D view's sky: true = by the clock, "morning" / "noon" / "evening" / "night" = that look, "18:30" = that solar time at the map's center, false = none
ttymap.opt.render.stars = true -- Stars in the 3D view's night sky and in space
ttymap.opt.render.blocks = true -- Draw the 3D view's skyline in block elements; false if your terminal shows gaps between them
ttymap.opt.render.truecolor = nil -- Draw "#rrggbb" colors in 24 bits; nil → when $COLORTERM is truecolor or 24bit, or $WT_SESSION is set
ttymap.opt.render.cell_aspect = nil -- A cell's height over its width in pixels, e.g. 2.25 for 8x18; nil → ask the terminal

------------------------------------------------------------
-- ttymap.opt.colors — colors over those of the style, by name. None
-- by default; docs/configuration.md lists the names.
------------------------------------------------------------
-- ttymap.opt.colors.water         = "#90daee"
-- ttymap.opt.colors.road_motorway = 67

------------------------------------------------------------
-- ttymap.opt.cache — tile cache knobs.
------------------------------------------------------------
ttymap.opt.cache.tiles = true -- Persist decoded tiles under ~/.cache/ttymap/
ttymap.opt.cache.memory_tiles = 512 -- Decoded-tile LRU capacity. ~22 tiles per view.
ttymap.opt.cache.memory_mb = 256 -- ...and its size cap in MiB; a dense OpenFreeMap tile decodes to 3-6 MiB.
ttymap.opt.cache.disk_mb = 512 -- Size cap of ~/.cache/ttymap/ tiles in MiB; least-recently-used go first.

------------------------------------------------------------
-- ttymap.opt.tile — where map tiles come from.
------------------------------------------------------------
ttymap.opt.tile.source = "openfreemap" -- OpenFreeMap (weekly OSM builds), the only source

------------------------------------------------------------
-- ttymap.opt.runtime — event-loop / overlay redraw rates.
------------------------------------------------------------
ttymap.opt.runtime.poll_timeout_ms = 50 -- Main loop wake interval (20 Hz).
ttymap.opt.runtime.overlay_redraw_ms = 100 -- Min interval between overlay-driven redraws (10 Hz).
ttymap.opt.runtime.show_ui = true -- Show border + bundled info/scale/compass/minimap/attribution chrome.
ttymap.opt.runtime.window_width = 40 -- Width of a left or right window, in columns.
ttymap.opt.runtime.engine_command = nil -- Start the engine elsewhere, e.g. { "ssh", "-T", "host", "ttymap", "engine-worker" }; nil → here

------------------------------------------------------------
-- 2. Default keybindings. nvim-style: the defaults are ordinary
-- `ttymap.keymap.set(name, keys)` calls, not hardcoded in Rust, so
-- user init.lua can rebind or `ttymap.keymap.del(name)` any of them.
-- Set before libs / plugins so a later require error can't strip the
-- bindings (the keymap is harvested after this whole file runs).
-- `name` is a UserCommand config name; the action behaviour (pan
-- deltas, zoom step, …) lives in Rust — only the key↔name mapping is
-- configured here.
------------------------------------------------------------
ttymap.keymap.set("pan_left", { "h", "Left" })
ttymap.keymap.set("pan_right", { "l", "Right" })
ttymap.keymap.set("pan_up", { "k", "Up" })
ttymap.keymap.set("pan_down", { "j", "Down" })
ttymap.keymap.set("pan_left_fast", { "b" })
ttymap.keymap.set("pan_right_fast", { "w" })
ttymap.keymap.set("pan_up_half", { "C-u" })
ttymap.keymap.set("pan_down_half", { "C-d" })
ttymap.keymap.set("zoom_in", { "a", "+" })
ttymap.keymap.set("zoom_out", { "z", "-" })
ttymap.keymap.set("reset_position", { "0" })
ttymap.keymap.set("toggle_3d", { "3" })
ttymap.keymap.set("rotate_left", { "<" })
ttymap.keymap.set("rotate_right", { ">" })
ttymap.keymap.set("north_up", { "n" })
ttymap.keymap.set("pitch_up", { "(" })
ttymap.keymap.set("pitch_down", { ")" })
ttymap.keymap.set("quit", { "q" })
ttymap.keymap.set("toggle_windows", { "\\" })

------------------------------------------------------------
-- 3. Bundled libs — infrastructure consumed by every plugin's
-- `ttymap.notify(msg)` calls. A lib (not plugin) so users can
-- pass `setup({ ttl_secs = …, ring_cap = …, max_text_width = … })`
-- to tweak the renderer; skipping the call disables it entirely.
-- `ttymap.ctl` adds the control socket's `camera`, `goto` and `say`
-- methods, which `ttymap ctl` relies on.
------------------------------------------------------------
local try = require("ttymap.user_config").try

try("ttymap.toast", function(toast) toast.setup() end)
try("ttymap.ctl", function(ctl) ctl.setup() end)

------------------------------------------------------------
-- 4. Plugins needed offline or on every start — chrome first, then
-- everything else (alphabetical). The rest come last, through
-- `ttymap.pack`. Adjust per file to taste. Each lives at
-- `<layer>/lua/plugin/<name>.lua` (or `<name>/init.lua`) and is
-- required as a standard Lua module via `package.path` — no
-- custom searcher, no host-side plugin attribution. "Plugin"
-- is just a `.lua` file's worth of `register_*` calls. `try` reports
-- a plugin or lib that fails and goes on with the rest.
------------------------------------------------------------
try "plugin.info"
try "plugin.attribution" -- before scalebar, which yields to it
try "plugin.scalebar"
try "plugin.compass"
try "plugin.minimap"
try "plugin.help"

try "plugin.areas"
try "plugin.bookmark"
try "plugin.center"
try "plugin.export"
try "plugin.find"
try "plugin.here"
try "plugin.plugins"
try "plugin.search"
try "plugin.sky"
try "plugin.turn_hint"

------------------------------------------------------------
-- 5. User init.lua — runs after the above so the user wins:
--   * override any `ttymap.opt.*` set above
--   * `ttymap.keymap.set/del`
--   * `require` user plugins (their registrations stack on top of
--     the above; the registry scans in registration order, so for a
--     keybind conflict the user must `:remove()` the bundled handle
--     first — bundled plugins don't expose their handles by default,
--     so this is mostly a "use a different keybind" situation. A
--     plugin loaded in step 6 loses to the user's keybind instead)
--   * use the handle returned by your own `register_palette_command`
--     / `register_keybind` / `on_event` and call `:remove()` on it
--     to drop a registration later
-- Missing user file = skipped. A broken one stops at the error, which
-- is logged and notified; the host keeps booting.
------------------------------------------------------------
require("ttymap.user_config").load()

------------------------------------------------------------
-- 6. The plugins in ttymap's repository that are not shipped. Does
-- nothing if the user's init.lua declared that repository.
------------------------------------------------------------
require("ttymap.pack").add_defaults()
