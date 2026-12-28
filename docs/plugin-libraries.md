# Libraries and settings

Part of [Writing plugins](plugin-api.md).

## Libraries

`require`-only Lua modules in `runtime/lua/ttymap/`, each useful from
any plugin or `init.lua`. Their files carry their own comments.

| Module                  | Surface                                                        |
| ----------------------- | -------------------------------------------------------------- |
| `ttymap.fmt`            | `.distance(meters)` — short human-readable distance string; `.width(s)` / `.wrap(s, cols, max_lines)` — display width (CJK as two columns) and wrapping |
| `ttymap.geo`            | `.distance(a, b)` (metres) / `.bearing(a, b)` (degrees `0..360`, nil where the points coincide) / `.compass(deg)` (`"NE"`) / `.destination(p, bearing, metres)` (the point that far along the great circle, `{ lon =, lat = }`) / `.wrap_lon(lon)` (into `-180..180`) — great-circle math over points `{ lon =, lat = }` |
| `ttymap.window`         | `.up_pressed` / `.down_pressed` / `.is_close_key` / `.cycle` / `.bar(done, total, width)` (a thin progress bar, as spans), added to the host's `ttymap.window`: the lib returns that table |
| `ttymap.options`        | `.merge(defaults, opts)` → a new table: `opts` over `defaults`; a name `defaults` lacks is an error that lists the names it has (give an option without a default value `false`). A table option replaces the default whole |
| `ttymap.pack`           | `.setup(list)` — the plugin manager ([Plugins from git repositories](plugins-from-git.md#plugins-from-git-repositories)); `.list()` → `{ packages, problems }`, each package with its `state` and `plugins = { { name, state }, … }`, a plugin `"waiting"`, `"loaded"` or `"failed"` (`pack.lua` lists all fields) |
| `ttymap.test`           | `.keys` / `.step` / `.screen` / `.http` — for a plugin's tests under `ttymap test` ([Testing a plugin](plugin-testing.md)) |
| `ttymap.location`       | `.get(cb)` / `.refresh(cb)` / `.cached()` — shared IP-geoip user-location cache |
| `ttymap.nominatim`      | `.url(query, view?, language?)` (10 results, ranked toward `view`, a `camera()` table, named in `language`) / `.viewbox(view)` / `.reverse_url(lon, lat)` / `.parse(payload, query?)` (places with a name, in any language, containing `query` first, unless one is named it exactly; second result: whether any hit has a name, in any language, containing `query`) — Nominatim geocoding client |
| `ttymap.place_search`   | `.start(query, view?)` → a job whose `try_take()` gives the candidates `{ name, lon, lat }`, or nil and an error: Nominatim, and Photon too when no Nominatim hit has a name containing `query`, its hits so named, or at the house number and street in `query`, first, then GSI's (国土地理院) for a Japanese address (`.japanese_address`, after `.normalize` makes full-width digits ASCII), a hit both give listed once; among hits named alike, those inside the view's box nearest first unless a far one is much better known (`.near_first`). `plugin.search` and `goto` use it. Both services name places in `.language()`, `ttymap.opt.render.language` (none when unset or `"local"`); Photon knows only `de`, `en` and `fr` |
| `ttymap.ctl`            | `.setup()` — the control socket's `camera`, `goto` and `say` methods, added to the host's `ttymap.ctl`; `runtime/init.lua` calls it |
| `ttymap.toast`          | `.setup(opts?)` — draws `notify` events; `runtime/init.lua` calls it |
| `ttymap.attribution`    | `.add(text)` → a credit shown on the attribution line after the map's own until `credit:remove()`; `.list()` — see [Data credits](plugin-host.md#data-credits) |
| `ttymap.caption`        | `.show(text, seconds?)` / `.clear()` — the caption box behind `ttymap ctl say` |
| `ttymap.held`           | `.new(opts?)` → keys for a plugin's axes. `:down` / `:up` where the terminal sends releases, `:press` for each press and repeat elsewhere; `:value(axis, t)` → -1, 0 or 1, where the axis is held — see [Held keys](#held-keys) |
| `ttymap.wire`           | `.seg(out, a, b)` / `.ring(out, pts)` / `.box(out, x0, y0, z0, x1, y1, z1)` add lines to a model's `segments`; `.face(out, pts)` / `.band(out, ring_a, ring_b)` / `.cone(out, ring, tip)` add polygons to its `faces`; `.paint(colors, faces, ...)` fills `face_colors` — see [Models](#models) |

`ttymap.location` resolves "where is the user, in lon/lat" once
via IP geoip and serves the answer to every plugin that asks.
Three layers: in-memory (this session), `ttymap.storage` (across
sessions, TTL-bounded — default 24h), and an HTTP fetch against
`require("ttymap.here").endpoint` (the canonical source, shared
with the `here` plugin).

Concurrent `loc.get` calls coalesce onto
a single in-flight job; the cb fires sync on cache hit or once the
shared response lands, with `{ lon =, lat =, source = }` (`source` is
`"memory"`, `"storage"` or `"network"`).

A failed fetch (network error,
non-2xx status, or a response without lat/lon) fires `cb(nil)`
plus a `ttymap.notify` warning, and the next `loc.get` retries. `loc.refresh(cb)` skips the TTL
and always re-fetches; `loc.cached()` is a sync read that returns
`{ lon =, lat = }`, or nil on miss / stale, and never starts a fetch.

## Models

`ttymap.wire` builds what [`ttymap.map.add_model`](plugin-marks.md#models)
takes. A point is `{ x, y, z }`, x right, y ahead, z up; `out` is the
list it appends to. It is stable, before API 1.0 too: its functions keep
their names, arguments and results.

```lua
local wire = require("ttymap.wire")
local s, f = {}, {}
wire.box(s, -1, -2, 0, 1, 2, 1)
wire.face(f, { { -1, 2, 1 }, { 1, 2, 1 }, { 0, 4, 0.5 } })
ttymap.map.add_model({ segments = s, faces = f, lon = 139.7, lat = 35.7, alt = 100 })
```

## Held keys

`ttymap.held` tells, for a plugin that moves while a key is down,
whether it still is, on any terminal ([Holding a key](plugin-loops.md#holding-a-key)).
Without releases, a first press holds for the terminal's repeat delay
and each repeat a little over its interval, both learned across plugins
in a session. A key held when another came is carried while the newer
one repeats, then `carry` seconds more.

```lua
local keys = require("ttymap.held").new({ tap = { turn = 0.1 }, carry = { turn = 0 } })
ttymap.register_keybind({
    id = "go", key = "w",
    invoke = function()
        if ttymap.keymap.releases() then keys:down("fwd", 1) else keys:press("fwd", 1, ttymap.now()) end
    end,
    on_release = function() keys:up("fwd", 1) end,
})
-- each frame: local fwd = keys:value("fwd", ttymap.now())
```

`tap` is the seconds a first press of the axis holds in place of the
repeat delay; `carry` defaults to 1. `:down` and `:up` return whether
the key was newly down or was down; `:forget(axis)` drops a hold seen
without releases, as when another key rules it out.

## Settings

Every plugin and `init.lua` share one Lua state, so a setting can be a
table: a plugin exports a config holder under `<runtime>/lua/ttymap/<name>.lua`,
the plugin reads it via `require`, and `init.lua` mutates it via
`require`:

```lua
-- runtime/lua/ttymap/here.lua  (config holder)
return { endpoint = "https://ipapi.co/json/" }
```

```lua
-- runtime/lua/ttymap/location.lua  (read by the `here` plugin, info, …)
local here = require "ttymap.here"
-- … on every lookup:
_job = ttymap.http.fetch(here.endpoint)
```

```lua
-- ~/.config/ttymap/init.lua  (user override)
require("ttymap.here").endpoint = "https://my-geoip.example.com/json"
```

The user changes one line in `init.lua` instead of copying the plugin.
A file of the same name in the user's runtime layer still replaces the
whole plugin.
