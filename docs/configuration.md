# Configuration

ttymap is configured through a single Lua file:
`~/.config/ttymap/init.lua` (Neovim-style).

## Example

```lua
ttymap.opt.map.lat            = 35.6828
ttymap.opt.map.lon            = 139.7595
ttymap.opt.map.zoom           = 10
ttymap.opt.render.style       = "bright"   -- "dark" | "bright"
ttymap.opt.render.language    = "ja"
ttymap.opt.runtime.show_ui    = false      -- hide bundled info/scale/compass/minimap/attribution chrome

-- Per-plugin endpoint overrides live in their own Lua libs, not on
-- `ttymap.opt.*`. e.g. point the `here` plugin at a private
-- IP-geolocation service:
require("ttymap.here").endpoint = "https://my-geoip.example.com/json"

ttymap.keymap.set("zoom_in", { "i", "+" })
ttymap.keymap.set("quit",    { "q", "C-q" })
ttymap.keymap.set("help",    "H")   -- a plugin's key, by its id

-- Activate a user plugin.
require "plugin.myplug"

-- Computed config:
local heavy = os.getenv("TTYMAP_HEAVY") ~= nil
ttymap.opt.cache.memory_tiles = heavy and 2048 or 512
```

Your `init.lua` runs after the plugins shipped with ttymap
(`runtime/init.lua` lists them) and before the ones ttymap fetches.
See [Choosing plugins](plugins-from-git.md#choosing-plugins) for leaving some of those out.

Every option is optional; omitted ones keep their defaults
(`runtime/init.lua`).

An error in `init.lua` (syntax, runtime exception, a
missing module) stops it there and shows as a notification with the
file, line and message; it is logged too, and the app keeps booting
with the defaults for whatever the file had not set yet.

An error in
a file of yours that replaces a bundled one (see
[Runtime path resolution](#runtime-path-resolution)) shows the same
way, naming that file; that one plugin is left out, and the other
plugins and your `init.lua` still load.

## Lua from the command line

```bash
ttymap -c 'require("plugin.bookmark").open("home")'
ttymap -c 'ttymap.opt.render.language = "ja"'
```

`-c` takes one piece of Lua and runs it after `init.lua` and every
installed plugin, so it can do what `init.lua` can. `--lat`, `--style` and
the other flags still win over a `ttymap.opt` it sets, but a place it moves
the map to wins over `--lat`, `--lon` and `--zoom`. If the Lua fails, ttymap
prints why and exits with status 1.

The map is not there yet when it runs: `ttymap.map.camera()` does not
say where the map will start.

## Options reference

The option tree lives in `runtime/init.lua` —
that file *is* the bundled defaults, and your
`~/.config/ttymap/init.lua` runs near its end in the same Lua state
(last-wins on `ttymap.opt.*`). Its comments describe each option.

Top-level namespaces:

| Namespace | What it controls |
|---|---|
| `ttymap.opt.map` | initial lat/lon/zoom + zoom envelope |
| `ttymap.opt.render` | style preset, label language, [3D terrain](#terrain), [3D sky](#sky), [24-bit colors](#colors), [cell shape](#cell-shape) |
| `ttymap.opt.colors` | [your own colors](#colors) |
| `ttymap.opt.cache` | memory and disk cache sizes, on-disk persist toggle |
| `ttymap.opt.tile` | tile source: `"openfreemap"`, the only one (weekly OSM builds); the removed `"mapscii"` falls back to it with a notice |
| `ttymap.opt.runtime` | poll/redraw cadence, window width (`window_width`), UI chrome visibility, [the engine's command](install.md#the-engine-on-another-machine) |
| `ttymap.opt.windows` | [where each window sits](#windows) |
| `require("ttymap.here")` | the geoip endpoint of *Jump to here* (`endpoint`); other plugins take options in [`ttymap.pack`](plugins-from-git.md#choosing-plugins) |
| `require("plugin.info").setup(opts)` | the info window: `street = false`, `place = false` drop the center's street and place, read from the tiles ([`frame:street`](plugin-drawing.md#the-street), [`ttymap.world.place`](plugin-world.md#the-places-name)); `number_first = true` writes the house number before the street; `locate = true` asks ipapi.co where you are at start |
| `require("plugin.minimap").setup(opts)` | the 3D view's [minimap](3d-view.md#minimap): `shown = false` starts it hidden |
| `require("plugin.turn_hint").setup(opts)` | `whats_new = false`: no what's-new notice |
| `ttymap.keymap.set(name, keys)` | rebind a built-in action or a plugin key |
| `ttymap.keymap.del(name)` | unbind it |
| `require "plugin.<name>"` | activate a user plugin |
| `require("ttymap.pack").setup(list)` | choose ttymap's own plugins; install and load others from git repositories |

## Keys

`ttymap.keymap.set(name, keys)` binds an action or a plugin key to one
key or a list of them; `ttymap.keymap.del(name)` unbinds it. The names
and their default keys are in [Keys](usage.md#keys): an action name for
a map key, an id for a plugin key.

Keys are written as one character (`"x"`, `"?"`), `"C-x"` (Ctrl), `"Left"`, `"Right"`, `"Up"`,
`"Down"`, `"Enter"`, `"Esc"`, `"Tab"`, `"Backspace"` or `"F1"` to `"F12"`, and
`"C-"` goes before any of them; anything else is an error.

## Colors

To change some colors of the map and the windows:

```lua
ttymap.opt.colors = {
    water         = "#90daee",
    road_motorway = 67,
}
```

A value is a color number from 0 to 255 (xterm-256), or `"#rrggbb"` or
`"#rgb"`. 0 is drawn as 16, plain black.

A `"#rrggbb"` color is drawn as it is (24-bit) when the terminal draws
24-bit colors, and as the nearest of the colors 16 to 255 when it does
not. ttymap takes the terminal to draw them when `$COLORTERM` is
`truecolor` or `24bit` (most terminals that do set it), or when
`$WT_SESSION` is set (Windows Terminal, which does not set
`$COLORTERM`). Say so yourself when yours does not, or when ttymap
guesses wrong:

```lua
ttymap.opt.render.truecolor = true  -- or false; nil (the default) asks the environment
```

Over `ssh`, `$COLORTERM` usually does not reach ttymap, so it draws the
256 colors. If your terminal draws 24-bit colors, set
`ttymap.opt.render.truecolor = true`.

The 3D view's shading (the terrain's colors between its heights, the
haze far ground fades into, buildings toward the background) blends
24-bit colors in 24 bits, so a theme given in `"#rrggbb"` shades
smoothly instead of in the steps of the 256 colors. Number colors stay
as they are. The `dark` style's own background and ground (`#151a2c`),
building faces (`#1f2540`) and building edges (`#b8bce0`) are 24-bit
colors; without 24-bit colors they are 234, 236 and 146.

Your colors apply to both styles, `dark` and `bright`, to the 3D view and
to `ttymap snap`. Your `background`, light or dark, also lies under the
3D view's ground and buildings, unless you set `ground` or
`building_face` too.

A color you do not set stays the one of the style. An
unknown name or a bad value is left out, and a notification names it.
The 3D view draws no borders or names of shops and roads, so
`border`, `label_poi` and `label_road` do not show there.

The compass needle takes its own color, `label_city` unless you set
another name or number: `require("plugin.compass").needle = 196`. The
flight's compass dial and the minimap's N take it too.

| Name | What it colors |
|---|---|
| `background` | behind the map and in the windows; in the 3D view also `ground` and `building_face` |
| `ground` | the ground of the 3D view |
| `building_face` | the faces of buildings in the 3D view, behind their dots |
| `text` | text |
| `muted` | less important text, borders |
| `focus` | the focused border, the selected row |
| `accent` | country names, markers; in the bright style also highlights in windows |
| `accent_alt` | a second color for markers; in the bright style also highlights in windows |
| `water` | sea and lakes |
| `river` | rivers, canals |
| `park` | parks, nature reserves |
| `wood` | woods |
| `building` | buildings; in the 3D view the tones of low and mid-rise buildings and the edges of all |
| `building_tall` | tall buildings in the 3D view |
| `terrain_low` | 3D terrain dots near sea level |
| `terrain_mid` | 3D terrain dots around 1300 m |
| `terrain_high` | 3D terrain dots around 2000 m |
| `terrain_rock` | 3D terrain dots around 3100 m |
| `terrain_snow` | 3D terrain dots from 3500 m up |
| `terrain_ridge` | outlines of big ridges in the 3D view |
| `sky` | the haze far ground fades into and the sky just above the horizon in the 3D view |
| `sky_morning`, `sky_noon`, `sky_evening`, `sky_night` | the [3D view's sky](#sky) at that time of day, high up |
| `sky_morning_low`, `sky_noon_low`, ... | the same, near the horizon |
| `sky_morning_glow`, `sky_noon_glow`, ... | the same, the glow over the horizon |
| `sky_morning_horizon`, `sky_noon_horizon`, ... | the same, the band right on the horizon |
| `road_motorway` | motorways and their tunnels |
| `road_main` | trunk and other main roads, their tunnels |
| `road_street` | streets |
| `road_path` | paths |
| `road_rail` | railways |
| `border` | borders of countries and regions |
| `label_city` | names of cities |
| `label_town` | names of towns and villages |
| `label_place` | names of other places |
| `label_water` | names of seas and lakes |
| `label_poi` | names of shops, sights and the like |
| `label_station` | names of stations |
| `label_road` | names of roads |
| `aircraft` | live aircraft of the `aircraft` plugin, their markers, names and 3D models |

## Cell shape

ttymap asks the terminal how tall a cell is against its width
([Fonts](install.md#fonts)). If yours does not say, as herdr does not,
give a cell's height over its width in pixels, 2.25 for 8x18 px cells:

```lua
ttymap.opt.render.cell_aspect = 2.25  -- nil (the default) asks the terminal
```

Set, it wins over what the terminal says.

## Terrain

The [3D view](3d-view.md) raises the ground to its real elevation,
from [AWS Terrain Tiles](https://registry.opendata.aws/terrain-tiles/),
fetched as needed and cached with the map tiles (inside
`ttymap.opt.cache.disk_mb`). Their sources:
[Terrain data and attribution](3d-view.md#terrain-data-and-attribution).
To draw flat ground, with no far terrain, and fetch no elevation:

```lua
ttymap.opt.render.terrain = false
```

The option is read at startup. The flat map is the same either way.

## Sky

The 3D view paints a sky over the ground, colored by the sun's height at
the map's center, worked out from the place and the clock with no
network. To hold the sky at one time of day, or to draw none:

```lua
ttymap.opt.render.sky = "evening" -- or "morning", "noon", "night": that look, anywhere, in any season
ttymap.opt.render.sky = "18:30"   -- mean solar time at the map's center: "12:00" is noon anywhere
ttymap.opt.render.sky = false
```

`true`, the default, follows the clock, which a plugin may set
([`ttymap.set_clock`](plugin-loops.md#the-worlds-clock)). The *Sky* command in the `:`
palette changes it while ttymap runs, for that session only: moving
through its list shows each sky, Enter keeps one, Escape goes back. To
keep a choice, set the option above in your `init.lua`; to give the
command a key, `ttymap.keymap.set("sky", "S")`. `ttymap snap --time` draws a still
for a given moment ([Headless snapshot](scripting.md#headless-snapshot)).

The sky has four looks, morning, noon, evening and night, and runs from
one into the next by the sun's height; while the sun climbs it is the
morning, while it sinks the evening. Over 10 km up it darkens toward
the night's `sky_night` color, all of it by 100 km. Each look has four
[colors](#colors), from high up to the horizon:

```lua
ttymap.opt.colors = {
  sky_evening = "#09193c",         -- high up
  sky_evening_low = "#142f59",     -- near the horizon
  sky_evening_glow = "#5a3a6a",    -- the glow over the horizon
  sky_evening_horizon = "#c56631", -- the band right on it
}
```

and the same for `sky_morning`, `sky_noon` and `sky_night`. Those are the
`dark` style's; each style keeps its own, as with the other colors, and
`ttymap.opt.colors` lays yours over the style in use. The `bright`
style's evening is `#c8bce0`, `#e6cfe0`, `#f6d0bc` and `#f8c49c`.

Without
24-bit colors the sky is one fixed xterm color for each look instead of
a gradient, whatever the colors above: in the `dark` style 24 in the
morning, 25 at noon, 60 in the evening and 17 at night; in the `bright`
style 195, 153, 224 and 146.

Where the ground meets the sky, a cell gets a block element (`▁` to
`▇`, quadrants such as `▙`), so the skyline is smooth to an eighth of a
cell. Terminals that draw block elements themselves, as ghostty does,
show them without gaps. If yours takes them from a font and shows gaps,
turn them off; the skyline then keeps its braille dots, and the sky
steps once a cell row:

```lua
ttymap.opt.render.blocks = false
```

Stars come out at night, and by day from high up. To leave them out:

```lua
ttymap.opt.render.stars = false
```

The options are read at startup.

## Windows

Plugin windows float over the map, in a column at the left, a column at
the right, or the center. To choose the place of one, use the name in its
border:

```lua
ttymap.opt.windows.wiki = "right"

-- or several at once
ttymap.opt.windows = { wiki = "right", quake = "left", help = "center" }

-- a place and a size, in cells inside the border
ttymap.opt.windows.directions = { place = "right", width = 48, height = 30 }
```

A window not listed, or a part left out, is as its plugin asks
([size](plugin-windows.md#window-size)), or at the left. The setting is
read when the window opens.

A window is as tall as its content, up to 60% of its column or its
`height`.

When a column does not fit, the window focused last stays open and the
others shrink to their title; `Tab` goes through them. On a terminal too
narrow for both columns and 20 map columns between them, only the side
window focused last is drawn. `\` hides and shows all windows. The key
of a window that is open but hidden shows them too.

## Choosing plugins

Which of ttymap's own plugins load, and plugins from other
repositories: [Plugins from git](plugins-from-git.md).

## Runtime path resolution

The binary builds an ordered list of runtime layers (Neovim-style
runtimepath). Higher layers shadow lower ones — drop a
`~/.config/ttymap/lua/plugin/wiki.lua` to replace ttymap's `wiki`.

1. `$TTYMAP_RUNTIME` — env override (escape hatch for hackers / CI / multiple checkouts)
2. `<workspace-root>/runtime` — debug builds only: `cargo run` from a git checkout (dev wins over stale install)
3. `$XDG_CONFIG_HOME/ttymap` (default `~/.config/ttymap`) — user overrides
4. `$XDG_DATA_HOME/ttymap` (default `~/.local/share/ttymap`) — `make install` target
5. `/usr/local/share/ttymap`, then `/usr/share/ttymap` — distro packages

A layer counts when its directory exists.
The user-tier is empty by default; you opt in by creating
`~/.config/ttymap/lua/plugin/` (require-able plugin modules — activate
by adding a `require "plugin.<name>"` to your init.lua) or
`~/.config/ttymap/lua/` (`require`'d shared libs).

## File locations

| Path | Content |
|------|---------|
| `~/.config/ttymap/init.lua` | Configuration |
| `~/.config/ttymap/lua/plugin/` | User Lua plugins (`*.lua` or `<name>/init.lua`); activate via `require "plugin.<name>"` in init.lua |
| `~/.config/ttymap/pack-lock.json` | Commits of the plugins declared with `ttymap.pack` |
| `~/.local/share/ttymap/pack/` | Checkouts of those plugins and of ttymap's own |
| `~/.local/share/ttymap/pack/following.json` | Commit of ttymap's own plugins |
| `~/.config/ttymap/lua/` | User shared libs / overrides for bundled `lua/` scripts |
| `~/.local/share/ttymap/lua/plugin/` | Bundled Lua plugins (placed by `make install`) |
| `~/.local/share/ttymap/lua/ttymap/` | Bundled shared libs (`ttymap.*`: `toast`, `ctl`, `pack`, `fmt`, `window`, `geo`, …) |
| `/tmp/ttymap-<date>-<time>.ans` | Frame exports (palette → "Export frame as ANSI") |
| `~/.cache/ttymap/` | Disk tile cache |
| `~/.local/state/ttymap/ttymap.log` | Log file (only when `--log` is passed; truncated at each start, never rotated; the engine worker appends to it too) |
| `~/.local/state/ttymap/keys.log` | Every key and focus event the terminal sends and what ttymap makes of it, with its time in ms (only when `--key-log` is passed; truncated at each start) |
