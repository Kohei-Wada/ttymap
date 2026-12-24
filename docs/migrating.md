# Migrating plugins

Old lines on the left, new on the right. An old name now stops with an
error that names the new one. What cannot raise one keeps running with a
new meaning: the camera's `alt`, cells, F keys, the arguments of
`loc.get`, `loc.cached` and `nominatim.reverse_url`, a satellite's
position fields, and a pack entry's `config`.

## `alt` on the camera is measured from the ground

`set_camera` and `follower:set` took `alt` in metres above the sea, while
models, marks and the per-frame drawing took it above the ground. Now all
of them measure from the ground. **An old line keeps working and puts the
camera higher**, by the height of the ground under it. Add `sea = true`
where the height is above the sea:

| Before | After |
|---|---|
| `ttymap.map:set_camera{ alt = plane.alt }` | `ttymap.map.set_camera{ alt = plane.alt, sea = true }` |
| `follower:set{ alt = 3000 }` (above the sea) | `follower:set{ alt = 3000, sea = true }` |

## Cells count from the map

`project`, `unproject`, `cursor_cell`, `text_at` and the `col` / `row`
of `labels()` counted cells from the terminal's top left; now they count
from the map area's, as `area_width`, `area_height` and `text_anchored`
always did. While the map fills the terminal, as it does today, the
numbers are the same. **An old line keeps working**; one that adds or
takes away the map's offset itself is now off by it.

| Before | After |
|---|---|
| `frame:text_at(col + x0, row + y0, s)` | `frame:text_at(col, row, s)` |

## F keys have their own code

A window's `handle_key` got `code = "Other"` for F1 to F12; now `code`
is `"F1"` to `"F12"`. `key.name` was and is `"F5"`.

| Before | After |
|---|---|
| `key.code == "Other" and key.name == "F5"` | `key.code == "F5"` |

## Namespaces take a dot

A namespace is a table of functions. Only things that hold state take a
colon: a job, a store, a handle, a follower, the per-frame `frame`.
`ttymap.http:fetch(url)` is an error that says to use the dot.

| Before | After |
|---|---|
| `ttymap.http:fetch(url)` | `ttymap.http.fetch(url)` |
| `ttymap.http:fetch_cached(url, ttl)` | `ttymap.http.fetch_cached(url, ttl)` |
| `ttymap.json:parse(s)` | `ttymap.json.parse(s)` |
| `ttymap.map:camera()` | `ttymap.map.camera()` |
| `ttymap.map:set_camera{ ... }` | `ttymap.map.set_camera{ ... }` |
| `ttymap.map:fly(target, opts)` | `ttymap.map.fly(target, opts)` |
| `ttymap.map:follow{ ... }` | `ttymap.map.follow{ ... }` |
| `ttymap.map:add_model{ ... }` | `ttymap.map.add_model{ ... }` |
| `ttymap.process:spawn(argv)` | `ttymap.process.spawn(argv)` |
| `ttymap.sgp4:propagate(tle)` | `ttymap.sgp4.propagate(tle)` |
| `ttymap.log:warn(msg)` | `ttymap.log.warn(msg)` |
| `ttymap.storage:open(ns)` | `ttymap.storage.open(ns)` |
| `ttymap.tile:attribution()` | `ttymap.tile.attribution()` |
| `job:try_take()`, `store:get(k)`, `handle:remove()` | unchanged |

## `ttymap.api` is gone

For one release every name under `ttymap.api` is an error that names
the new place.

| Before | After |
|---|---|
| `ttymap.api.window.open(spec)` | `ttymap.window.open(spec)` |
| `ttymap.api.window.focused()` | `ttymap.window.focused()` |
| `ttymap.api.palette.open(spec)` | `ttymap.palette.open(spec)` |
| `ttymap.api.frame.on_tick(fn)` | `ttymap.on_tick(fn)` |
| `ttymap.api.frame.now()` | `ttymap.now()` |
| `ttymap.api.frame.to_ansi()` | `ttymap.frame.to_ansi()` |
| `ttymap.api.frame.tick_stats(opts)` | `ttymap.frame.tick_stats(opts)` |
| `ttymap.api.ctl.handle(method, spec, fn)` | `ttymap.ctl.handle(method, spec, fn)` |

`require "ttymap.window"` and `require "ttymap.ctl"` now return
`ttymap.window` and `ttymap.ctl`, with their helpers added. The toast lib
that draws notifications moved to its own name:

| Before | After |
|---|---|
| `require("ttymap.notify").setup{ ttl_s = 8 }` | `require("ttymap.toast").setup{ ttl_secs = 8 }` |
| `ttymap.notify("hi")` | unchanged |

## One way to move the camera

| Before | After |
|---|---|
| `require("ttymap.animation").fly_to(t, opts)` | `ttymap.map.fly(t, opts)` |
| `ttymap.map:jump(lon, lat)` | `ttymap.map.set_camera{ lon = lon, lat = lat }` |

## Points put lon first

| Before | After |
|---|---|
| `geo.haversine_m(a.lat, a.lon, b.lat, b.lon)` | `geo.distance(a, b)` |
| `geo.bearing_label(lat1, lon1, lat2, lon2)` | `geo.compass(geo.bearing(a, b))` (`bearing` is nil where the points coincide) |
| `loc.get(function(lat, lon, source) ... end)` | `loc.get(function(here) ... here.lon, here.lat, here.source ... end)` (`here` is nil on failure) |
| `local lat, lon = loc.cached()` | `local here = loc.cached()` |
| `nominatim.reverse_url(lat, lon)` | `nominatim.reverse_url(lon, lat)` |

## Satellites in metres

| Before | After |
|---|---|
| `pos.alt_km` | `pos.alt / 1000` (`pos.alt` is metres) |
| `pos.vel_kms` | `pos.speed / 1000` (`pos.speed` is m/s) |
| `tle:name()` | gone: the name is the line above the TLE's two lines |

## A plugin gets its options in `setup`

As in lazy.nvim, a plugin returns a table with `setup(opts)`, and
`ttymap.pack` calls it with the `opts` of the plugin's entry. The settings
modules are gone; each old name is an error that shows the new line.

| Before | After |
|---|---|
| `require("ttymap.aircraft").client_id = "id"` | `{ "Kohei-Wada/ttymap", opts = { aircraft = { client_id = "id", client_secret = "secret" } } }` |
| `require("ttymap.aircraft").interval_sec = 8` | `opts = { aircraft = { interval_secs = 8 } }` |
| `config = function() require("tps.config").default = "fighter" end` | `opts = { tps = { default = "fighter" } }` |
| `table.insert(require("tps.config").aircraft, "glider")` | `opts = { tps = { aircraft = { "plugin.tps.aircraft.airliner", "plugin.tps.aircraft.fighter", "plugin.tps.aircraft.drone", "glider" } } }` |
| `require "ttymap.cities"` | gone: geo_quiz keeps its own list, `plugin.geo_quiz.cities` |
| `lua/hello/config.lua` and `require "hello.config"` in `lua/plugin/hello.lua` | `function M.setup(opts) ... end` in `lua/plugin/hello.lua`, which registers there ([Writing plugins](plugin-api.md#in-a-git-repository)) |

`config` changed. It ran before the plugins were loaded; now it runs after,
gets `opts`, and takes the place of their `setup`. **A `config` that only
set options now leaves the plugins that have `setup` unstarted.** Move its
lines to `opts`, or call `require("plugin.<name>").setup(opts)` in it.

## More mistakes are errors

These used to log and carry on; now they stop where they are written:

- a color name that is neither a style keyword nor a `ttymap.opt.colors`
  name, in a window line or in `point`, `label`, `polyline`, `arc`,
  `text_anchored`, `text_at`, marks and models;
- a palette `execute` or `cancel` that returns a table with a field other
  than `close` and `switch`, or a `switch` that is not a valid spec.

A `ttymap.opt.windows` entry that names no place is shown at start, and
a plugin from a git repository that fails to load says why.

## Per-frame drawing is called `frame`

Nothing to change: the name of the argument is yours. The docs and the
bundled plugins now call it `frame`, so it is not mistaken for
`ttymap.map`.

```lua
ttymap.on_tick(function(frame, dt)
    local drawn = frame:camera()       -- the camera this frame was drawn from
    local latest = ttymap.map.camera() -- the camera as it is now
end)
```

## A plugin in its own repository

A repository holds one plugin, found by its name
([how](plugins-from-git.md#plugins-from-git-repositories)). Only
`Kohei-Wada/ttymap` keeps `plugins = { ... }`. A plugin that moved to the
[ttymap org](https://github.com/ttymap) is declared by its repository, with
its options unkeyed.

| Before | After |
|---|---|
| `{ "o/r", plugins = { "name" } }` | `"o/r"`, or `{ "o/r", main = "name" }` where it is not found |
| `{ "Kohei-Wada/ttymap", opts = { x = { ... } } }` | `{ "ttymap/ttymap-x", opts = { ... } }` |
| `{ "Kohei-Wada/ttymap", plugins = { ... } }` without `x` | `{ "ttymap/ttymap-x", enabled = false }` |
