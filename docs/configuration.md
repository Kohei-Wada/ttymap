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
ttymap.opt.runtime.show_ui    = false      -- hide bundled info/scale/compass/attribution chrome

-- Per-plugin endpoint overrides live in their own Lua libs, not on
-- `ttymap.opt.*`. e.g. point the bundled `here` plugin at a private
-- IP-geolocation service:
require("ttymap.here").endpoint = "https://my-geoip.example.com/json"

ttymap.keymap.set("zoom_in", { "i", "+" })
ttymap.keymap.set("quit",    { "q", "C-q" })
ttymap.keymap.set("help",    "H")   -- a plugin's key, by its id

-- Activate a user plugin.
require "plugin.myplug"

-- Conditional / computed config (the killer feature):
local heavy = os.getenv("TTYMAP_HEAVY") ~= nil
ttymap.opt.cache.memory_tiles = heavy and 2048 or 512
```

Your `init.lua` runs after the plugins shipped with ttymap
(`runtime/init.lua` lists them) and before the ones ttymap fetches.
See [Choosing plugins](#choosing-plugins) for leaving some of those out.

Every option is optional; omitted values stay at their built-in
defaults (see `runtime/init.lua` for the full schema with
defaults). An error in `init.lua` (syntax, runtime exception, a
missing module) stops it there and shows as a notification with the
file, line and message; it is logged too, and the app keeps booting
with the defaults for whatever the file had not set yet. An error in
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

The complete option tree lives in `runtime/init.lua` —
that file *is* the bundled defaults, and your
`~/.config/ttymap/init.lua` runs near its end in the same Lua state
(last-wins on `ttymap.opt.*`). Browse it for the canonical list
with inline comments.

Top-level namespaces:

| Namespace | What it controls |
|---|---|
| `ttymap.opt.map` | initial lat/lon/zoom + zoom envelope |
| `ttymap.opt.render` | style preset, label language, [3D terrain](#terrain), [3D sky](#sky), [24-bit colors](#colors) |
| `ttymap.opt.colors` | [your own colors](#colors) |
| `ttymap.opt.cache` | memory and disk cache sizes, on-disk persist toggle |
| `ttymap.opt.tile` | tile source: `"openfreemap"` (default and only source, weekly OSM builds). `"mapscii"` was removed; it starts on OpenFreeMap with a notice |
| `ttymap.opt.runtime` | poll/redraw cadence, window width (`window_width`, default 40), UI chrome visibility |
| `ttymap.opt.windows` | [where each window sits](#windows) |
| `require("ttymap.here")` | the geoip endpoint of *Jump to here* (`endpoint`); other plugins take options in [`ttymap.pack`](#choosing-plugins) |
| `require("plugin.info").setup(opts)` | the info window: `place = true` adds a line with the place name at the map's center, from Nominatim (off by default, as Nominatim discourages periodic requests from apps); `locate = true` asks ipapi.co where you are at start, for the "from here" line, which otherwise waits for *Jump to here* |
| `ttymap.keymap.set(name, keys)` | rebind a built-in action or a plugin key |
| `ttymap.keymap.del(name)` | unbind it |
| `require "plugin.<name>"` | activate a user plugin |
| `require("ttymap.pack").setup(list)` | choose ttymap's own plugins; install and load others from git repositories |

## Keys

`ttymap.keymap.set(name, keys)` binds an action or a plugin key to one
key or a list of them; `ttymap.keymap.del(name)` unbinds it. The names
and their default keys are in the tables in
[usage.md](usage.md#keys): an action name for a map key, an id for a
plugin key.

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
smoothly instead of in the steps of the 256 colors. Number colors and
the styles' own colors stay as they are.

Your colors apply to both styles, `dark` and `bright`, to the 3D view and
to `ttymap snap`. Your `background`, light or dark, also lies under the
3D view's ground and buildings, unless you set `ground` or
`building_face` too. A color you do not set stays the one of the style. An
unknown name or a bad value is left out, and a notification names it.
The 3D view draws no borders, tunnels, or names of shops and roads, so
`border`, `label_poi` and `label_road` do not show there.

The compass needle takes its own color, `label_city` unless you set
another name or number: `require("plugin.compass").needle = 196`.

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

## Terrain

The 3D view raises the ground to its real elevation, so mountains and
valleys stand up and roads, rivers and buildings follow them. Slopes
turned away from the light get dots colored by elevation, and big ridges
get an outline. In cities, unless the mountains are big, the dots thin
out, so a city looks much like it does without terrain; low mountains in
the countryside keep them. Past the roads and buildings, coarser terrain
runs on toward the horizon, so far mountains (Fuji from Tokyo, the Alps
beyond Zermatt) show as outlines with a few dots, and motorways, trunk and
primary roads carry on across it, fading into the haze.

The elevation comes from [AWS Terrain Tiles](https://registry.opendata.aws/terrain-tiles/),
fetched as the 3D view needs them and cached with the map tiles (inside
`ttymap.opt.cache.disk_mb`). While terrain is drawn, the attribution line
credits them; the full list of sources is in
[3d-view.md](3d-view.md#terrain-data-and-attribution).

To draw the 3D view on flat ground, with no far terrain, and fetch no
elevation:

```lua
ttymap.opt.render.terrain = false
```

The option is read at startup. The flat map is the same either way.

## Sky

The 3D view paints a sky over the ground, colored by the sun's height at
the map's center. In the `dark` style it is blue by day, dark at night,
and around sunset and sunrise purple with an orange band on the horizon,
darkening toward the top of the screen. The `bright` style has a pale
sky of its own, as on a paper map, so its dark lines read on it: pale
blue by day with a cream horizon in the morning, peach to lilac in the
evening, a cool gray-blue at night. The sun's height is worked out from
the place and the clock, with no network. While the map stands still, the
sky is drawn again when a minute turns and its colors have changed.

To hold the sky at one time of day, or to draw none:

```lua
ttymap.opt.render.sky = "evening" -- or "morning", "noon", "night": that look, anywhere, in any season
ttymap.opt.render.sky = "18:30"   -- mean solar time at the map's center: "12:00" is noon anywhere
ttymap.opt.render.sky = false
```

`true`, the default, follows the clock. The *Sky* command in the `:`
palette changes it while ttymap runs, for that session only: moving
through its list shows each sky, Enter keeps one, Escape goes back. To
keep a choice, set the option above in your `init.lua`; to give the
command a key, `ttymap.keymap.set("sky", "S")`. `ttymap snap --time` draws a still
for a given moment ([usage.md](usage.md#headless-snapshot)).

The sky has four looks, morning, noon, evening and night, and runs from
one into the next by the sun's height; while the sun climbs it is the
morning, while it sinks the evening. Each look has four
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
style's evening is `#c8bce0`, `#e6cfe0`, `#f6d0bc` and `#f8c49c`. Without
24-bit colors the sky is one fixed xterm color for each look instead of
a gradient, whatever the colors above: in the `dark` style 24 in the
morning, 25 at noon, 60 in the evening and 17 at night; in the `bright`
style 195, 153, 224 and 146.

Where the ground meets the sky, a cell gets a block element in the
ground's color on the sky: `▁` to `▇` on slopes, quadrants such as `▙`
at walls, so the skyline is smooth to an eighth of a cell. Roads, shores,
buildings' edges, models and plugin lines on the skyline keep their braille
dots, and labels stand in front of it. Terminals that draw block elements
themselves, as ghostty does, show them without gaps. If yours takes them from a font and
shows gaps or seams, turn them off; the skyline then keeps its braille
dots, on the sky, and the sky, drawn in half blocks with 24-bit colors,
steps once a cell row:

```lua
ttymap.opt.render.blocks = false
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
```

A window not listed goes where its plugin asks, or to the left. The
setting is read when the window opens.

A window is as tall as its content, up to 60% of its column. When a column
does not fit, the window focused last stays open and the others shrink to
their title; `Tab` goes through them. On a terminal too narrow for both
columns only the side window focused last is drawn. `\` hides and shows all
windows. The key of a window that is open but hidden shows them too.

## Choosing plugins

The plugins marked ⬇ in [plugins.md](plugins.md) are not shipped with
ttymap. It fetches them from its own repository, at the tag of the running version,
on the first start after an install or update. This needs `git` and the
network. Without it, or when the fetch takes more than 10 seconds, they
load from the copy fetched for the version before, with a notification,
until the new one can be fetched; one that lands later loads on the next
start.

All of them load by default. To load only some, declare the repository:

```lua
require("ttymap.pack").setup({
    { "Kohei-Wada/ttymap", plugins = { "wiki", "quake" } },
})
```

A declaration of this repository changes only what it says; the rest
stays the default. `plugins = {}` loads none of them and fetches nothing.
`version` pins them to another tag, branch or commit, recorded in
`pack-lock.json` like [any other plugin](#plugins-from-git-repositories);
without it they follow ttymap and stay out of that file.

`opts` sets their options, keyed by plugin name, as this repository holds
several. Without `plugins`, all of them still load:

```lua
require("ttymap.pack").setup({
    { "Kohei-Wada/ttymap", opts = { tps = { default = "drone" }, aircraft = { max_count = 50 } } },
})
```

The options of each are in [plugins.md](plugins.md). `require "plugin.wiki"`
in `init.lua` does not work, unless you have your own copy of that file: a
`~/.config/ttymap/lua/plugin/wiki.lua` replaces the fetched `wiki`.

If `ttymap plugins: checkout failed` comes up on every start, files in the
fetched copy were edited, or ttymap was stopped in the middle of an update.
Delete `~/.local/share/ttymap/pack/github.com/Kohei-Wada/ttymap` and it is
fetched afresh. If `replaced by another file` comes up, an older install
left its plugins in `~/.local/share/ttymap/lua/plugin/`; delete them.

In a git checkout of ttymap that also holds its `runtime/`, they load
from the checkout's `plugins/` directory instead, and nothing is fetched.

## Plugins from git repositories

Declare plugins that live outside ttymap in your `init.lua`. This needs
`git`.

```lua
require("ttymap.pack").setup({
    {
        "ttymap/ttymap-hello",
        version = "v2.0.0",      -- tag, branch or full commit; default: remote HEAD
        plugins = { "hello" },   -- each is loaded as require "plugin.<name>"
        opts = { greeting = "hi" }, -- optional; the plugin's options
    },
})
```

Each plugin gets its `opts` when it starts, as with lazy.nvim. With more
than one plugin in the repository, as far as ttymap knows (those you list,
and the default ones of a [default repository](#choosing-plugins)), `opts`
is keyed by plugin name, `opts = { wiki = { ... }, quake = { ... } }`, and
a name that is not one of them is an error that lists them. With one, it
is that plugin's own. A wrong option name is an error where the plugin
checks them.

`config = function(opts) ... end` starts the plugins yourself: it runs
once they are loaded, gets `opts` as you wrote it, and ttymap then calls
no plugin's `setup`:

```lua
config = function(opts)
    require("plugin.hello").setup(opts)
end
```

> ⚠️ **There is no sandbox.** Installing a plugin runs its author's code
> with your permissions: it can read your files and run programs. Install
> only code you trust, and pin a `version`.

`root = "some/dir"` loads the plugins from that directory of the
repository instead of its top. `owner/repo` means GitHub; a full URL or `git@host:path` works too, with
your usual git credentials. ttymap never prompts for a password.

`dir = "/path/to/checkout"` loads the package from that directory as it
is, without git or the lockfile, so edits show on the next start: for
working on a plugin ([plugin-api.md](plugin-api.md#in-a-git-repository)).
It does not go with `version`.

A plugin that is not installed yet is fetched in the background when
ttymap starts, and works as soon as it arrives. Apart from
[ttymap's own plugins](#choosing-plugins), which follow the running version,
nothing else is fetched or changed without one of these palette (`:`) commands:

| Command | What it does |
|---|---|
| **Restore plugins** | make every declared plugin match the lockfile |
| **Update plugins** | look every `version` up again and rewrite the lockfile. A tag normally stays put; a branch moves |

Code that is already loaded keeps running until you restart ttymap.

**Plugins** opens a window with one row per source: ttymap itself, its
fetched plugins (`ttymap extras`), your own (`init.lua`), and each package.
Enter opens a row: its plugins, the installed commit, and the whole message
when something failed. Each plugin row also shows its Lua time per frame.
`u` and `R` do the same as the two commands.

The exact commits are recorded in `pack-lock.json` next to your
`init.lua`. Keep both in your dotfiles and another machine installs the
same commits. When something fails, run `ttymap --log` to see what git
said.

## Runtime path resolution

The binary builds an ordered list of runtime layers (Neovim-style
runtimepath). Higher layers shadow lower ones — drop a
`~/.config/ttymap/lua/plugin/wiki.lua` to replace ttymap's `wiki`.

1. `$TTYMAP_RUNTIME` — env override (escape hatch for hackers / CI / multiple checkouts)
2. `<workspace-root>/runtime` — `cargo run` from a git checkout (dev wins over stale install)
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
