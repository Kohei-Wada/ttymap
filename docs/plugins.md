# Bundled plugins

Most plugins ship with ttymap. Those marked ⬇ are fetched from this repository, at the tag of the running version, on the first start after an install or update (see [Requirements](install.md#requirements)); choose among them in [`init.lua`](configuration.md#choosing-plugins). Each is a reference for one shape: chrome, overlay, window, palette command, palette provider, camera follower, game. The bundled libs, such as `ttymap.toast` for notifications and `ttymap.ctl` for the [control socket](usage.md#external-control-unix-only-opt-in), are in [plugin-api.md](plugin-api.md#libraries).

| Plugin | What it does |
| --- | --- |
| `aircraft` ⬇ | Live aircraft markers from the OpenSky ADS-B feed; a window lists altitude / speed; Enter centers the map. Anonymous by default; give it OpenSky OAuth2 credentials to lift the rate limit (see [Aircraft settings](#aircraft-settings)). |
| `attribution` | Always-on © OpenStreetMap chrome (legal hygiene for a map renderer). |
| `bookmark` | `m` opens the list of saved places: `Enter` flies there, `a` adds the current view, `r` renames, `d` `d` deletes. `require("plugin.bookmark").open("home")` goes there from Lua. Persists across sessions via `ttymap.storage`. Reference for runtime-saved state with zero new Rust. |
| `center` | Crosshair at the map center — handy when fast-panning. |
| `compass` | Bottom-right dial above the scale bar: the needle points north and turns with the camera, a tick marks where the camera faces, and a line names the heading. Hidden on maps under 20 rows. The needle's color is `require("plugin.compass").needle`. |
| `export` | `:` palette → dump current frame as ANSI to disk; pipe to `cat` or share as a snapshot. |
| `find` | `/` → find a place among the names the map shows, as Vim's `/` searches the text on screen: no network, flat or 3D. Each name is listed in its map color with what it is (`Tokyo  city`). The selected name is shown reversed on the map; Enter flies there. With no match it names the world search's key. |
| `geo_quiz` ⬇ | "Find this city before time runs out" — a target pops up, you have ~30 s to pan / zoom so the map center lands as close as possible. Submit with Enter; the camera flies out to a view that frames both your guess and the real city with ◎ markers + a connecting line. Score is cumulative km error (golf-style, lower is better). Easy mode shows the country, hard mode doesn't. |
| `geohash` ⬇ | `:` palette → today's [xkcd #426](https://xkcd.com/426/) geohash in your geoip graticule, or any date in the map-center graticule. MD5 of date + DJIA opening (keyless, from geo.crox.net, cached), 30W rule included; ◎ marker, graticule outline, a window with distance from you. |
| `help` | `?` opens the keys of the focused window, then those of plugins and the map. |
| `here` | `:` palette → IP-geolocate then animate the camera home. |
| `info` | Top-right readouts: center / cursor / zoom / pan speed + bearing / solar time / distance from your geoip home / reverse-geocoded place name. |
| `plugins` | `:` palette → a window with where the loaded plugins come from, their versions, and what failed to install; Enter opens a row, `u` updates, `R` restores. |
| `quake` ⬇ | USGS magnitude-2.5+ earthquakes from the past 24 hours; colored markers + a list window, auto-jumps to the highest-magnitude event. |
| `satellite` ⬇ | Multi-sat tracker (ISS, Hubble, …) with TLE fetch from CelesTrak and SGP4 propagation (the host's `ttymap.sgp4`). |
| `scalebar` | Bottom-right scale ruler on the last row that adapts to current zoom; in 3D it is the scale at the screen's center. |
| `sky` | `:` palette → *Sky*: hold the 3D view's [sky](configuration.md#sky) at morning, noon, evening or night, follow the time again, or turn it off, for the session. Moving through the list shows each on the map; Escape puts the old one back. No key by default. |
| `search` | `s` → search the world: forward geocoding via Nominatim, submitted with Enter. Enter on a result flies there and zooms in to show the place whole (street level when it has no extent, zoom 10 for a natural feature such as a mountain; a country no farther out than zoom 4 and a state than 6, as their extents take in far islands), never farther out than the view was when the place is in it or within half a screen of it, unless the place would not fit; elsewhere, at the zoom that fits the place. Each result shows its distance and direction from the view's centre, and, where the service says so, what it is, in the color the map draws that kind of place in. Among places named alike the near ones come first. Its id stays `search`, so a key bound to it with `ttymap.keymap.set` still opens it. |
| `terminator` ⬇ | Day/night boundary as a polyline; ☀ subsolar / ☾ antisolar markers; updates from the wall clock. |
| `tps` ⬇ | `f` → fly an aircraft over the 3D map, a wireframe airliner by default, with the camera chasing it from behind and above; `:` palette → *Fly* lists the aircraft (airliner, fighter, a drone to look at towns, your own) and a replayed approach into Haneda RWY 34L. See [Flight](#flight-tps). |
| `turn_hint` | The first time per run the map is drawn in 3D, a notification says how to turn the camera. |
| `wiki` ⬇ | Wikipedia geosearch — markers + a window of nearby articles; Enter opens an extract paragraph. |

Each lives as a single `*.lua` (or directory with `init.lua`) under [`runtime/lua/plugin/`](../runtime/lua/plugin/) or [`plugins/lua/plugin/`](../plugins/lua/plugin/) — readable as a tutorial for writing your own. How they are laid out and loaded: [lua-architecture.md](lua-architecture.md#bundled-plugins).

## Flight (`tps`)

`f` starts a flight where the map is centred, 500 m over the ground,
heading where the camera faces, and enters 3D if needed. It flies the
aircraft set as the default (see [Settings](#settings)), else the one
flown last in this session, else the airliner. While finer terrain loads
in the first seconds, the plane keeps that height over it, until you
climb or descend. `f` again stops it, whichever aircraft flies.

*Fly* in the `:` palette lists the aircraft: the airliner, the fighter,
which turns, climbs and speeds up faster (see below), the
[drone](#drone), and [your own](#your-own-aircraft). Enter flies the one chosen. In flight,
choosing another switches to it where the aircraft is, as high and on
the same heading, a plane as fast; choosing the one flying stops it. A
plane switched in above its ceiling sinks to it. The last row, *Haneda
approach demo*, replays a four-minute approach into Haneda RWY 34L
instead: a base leg over Tokyo Bay, a left turn onto a 12 km final, a 3°
glide slope down to the runway, and the roll-out, after which it stops
by itself.

While a flight runs, the map's own keys fly the plane, which always flies
forward, and look around it (they are the plane's only then, and follow
your [rebinds](configuration.md#keys) of the map actions); `K` / `J` are
the flight's own:

| Keys | Map action | What it does in flight |
| --- | --- | --- |
| `h` / `l`, `Left` / `Right` | pan left / right | Turn left / right; each press banks more, up to the plane's most (below) |
| `K` / `J` | | Nose up / down: climb / descend; each press pitches more, up to the plane's most |
| `<` / `>` | turn | Look left / right: swing the camera round the plane, the way they turn the map |
| `(` / `)` | pitch up / down | Look up / down, from 80° down at the plane up to 5° above level |
| `k` `Up` / `j` `Down` | pan up / down | Speed up / slow down, 40–1400 m/s (about 5000 km/h): 10 m/s a press up to 250 m/s, 50 m/s a press above |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: cockpit, then the plane's chase distances |
| `f` | | Stop |

The two planes differ in how they handle and where the camera stands:

| | Airliner | Fighter |
| --- | --- | --- |
| Size | 39 m long, 34 m span | 17.5 m long, 11 m span, twin fins |
| Bank | 15° a press, up to 45° | 25° a press, up to 75° |
| Turn at full bank | 20°/s | 45°/s |
| Nose up / down | 5° a press, up to 20° | 10° a press, up to 40° |
| Climb at 250 m/s | about 85 m/s | about 160 m/s |
| Speed | starts at 80 m/s, takes about 3.4 s to reach 90% of a new speed | starts at 250 m/s, about 1.1 s |
| Ceiling | 12000 m above the sea | 15000 m |
| Chase distances | 60, 120 (start), 250, 500, 1000 m | 30, 60 (start), 120, 250, 500 m |

The fighter is drawn at its real size, half the airliner's, so its
camera starts half as far away.

A terminal sends key presses and their repeats but no releases, so a held
key keeps the plane turning or climbing and it levels out about a second
after the presses stop. There is no stall; the plane never flies lower
than 15 m over the ground (the sea where the terrain is not loaded): the
ground holds it up there and it pulls up, rather than crashing. In the
demo only the look keys, the zoom keys and `f` apply.

The plane does not fly through the buildings drawn near it. It looks
ahead along the path your steering makes, three seconds of its flight
or as far as it takes to turn 90° or climb 150 m if that is further,
for a building that would come within its span and 8 m of a wingtip, or
whose roof would come within 15 m under it. Already that close to a
wall, it looks past it with the room it has. When a building would
come that close, it banks round it or climbs over it, whichever is the
smaller change, as far as clears it and no faster than a key press
turns it, up to three times as fast when the building is under 1.5 s
away; it may climb up to twice as steeply as its keys let it (60° at
most), and when nothing clears it climbs as steeply as tops the roof.
Between towers, along walls and low over streets it flies as you steer
it, and your steering takes over again as soon as it leads clear. It
starts over a building it would start in or could not fly round. A
roof it comes within 15 m of all the same (one that loads in right
ahead, or at top speed) lifts it over about half a second, and it
pulls up.
The chase camera comes in toward the plane when a building stands
between them and goes back out over half a second; looking level, it
stands over the roofs as over the ground.

The look keys move the camera 5° a tap. Where the terminal sends key
releases, a held key turns it 90°/s (up and down 50°/s) after the first
0.2 s; elsewhere each press and repeat is a 5° step, eased in. Two
seconds after the last look key is let go, as after a drag, the camera
swings back behind the plane. A look key and a flight key held together
each stop when let go. In the cockpit they look around from the nose.

The other keys keep their meaning. Those that move the map (`b` / `w`,
`C-u` / `C-d`, `gg`, `0`, `3`, `n`, a jump to a search result
or bookmark) hand the camera back and stop the flight at zoom 16, unless
they bring their own zoom (`0`, a search result); opening `:`, `/`, `s`,
`?` or `m`, and `\`, leave it flying; `q` quits.

The mouse stays with the flight. The wheel steps the camera as the zoom
keys do, once a swipe, so a trackpad does not run through every step. A
drag, with either button, swings the camera round the plane (or looks
around from the cockpit) the way a right drag turns the 3D map; two
seconds after the last drag it swings back behind the plane.

The chase camera stands behind and above the plane, looking 15° down at
it, and swings behind it half a second after a turn. Looking up past 12°
down, which the map's own camera does not go past, it stands as an eye
(`eye = true`), up to 5° above level with the plane, never lower than 2 m over
the ground. In a steep bank,
climb or dive it aims lower or higher than the plane, as little as keeps
the whole plane a few rows inside the map; at the start distance it
always fits, closer in it may not. The cockpit view
puts the eye at the nose, looking along the heading 12° down (the 3D
camera looks down at least that much), more when the nose is down; it
does not roll with the plane, and the plane is not drawn. The 3D view
does not draw runways yet, so the demo lands on the bare ground.

The camera follows with `ttymap.map.follow` and the plane is a model from
`ttymap.map.add_model`; `set_camera`'s `alt` and `distance` put the
camera at the plane's height (see
[The camera](plugin-api.md#the-camera)).

### Drone

The drone hovers over the place the map shows, 150 m over the ground,
facing where the camera faces, and looks at the town from there down to
street height. It goes where its keys say and stops when they are let
go. It stops at a wall and slides along it, and stands on a roof as on
the ground; started inside a building, it stands on its roof. Its keys:

| Keys | Map action | What it does |
| --- | --- | --- |
| `k` `Up` / `j` `Down` | pan up / down | Forward / back, where it faces |
| `h` `Left` / `l` `Right` | pan left / right | Sideways left / right |
| `<` / `>` | turn | Turn left / right |
| `K` / `J` | | Up / down, 1.5 to 300 m over the ground |
| `(` / `)` | pitch up / down | Its camera looks up / down, from straight down to 60° above level |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: 120, 60, 30, 12 m behind it, then its own camera |
| `e` | | Speed: walk (5 km/h), town (29 km/h, the start), fast (101 km/h) |
| `Space` | | Stop |
| `f` | | Stop flying |

Where the terminal sends key releases, a press moves it at half speed
for 0.2 s, which is all a tap does, then at full speed while the key is
held, and letting go stops it within 0.04 s; two keys held together
each stop when let go. Elsewhere a press moves it at once and the motion
lasts while the terminal repeats the key, so after a tap it goes on for
the terminal's repeat delay, learned from the repeats it sends. The
camera behind it stands back along where it looks, never lower than 1 m
over the ground, and comes in short of a wall behind it. The wheel steps the camera, a drag turns the drone and
tilts its camera.

### Settings

The settings are the `tps` options of ttymap's repository in
[`ttymap.pack`](configuration.md#choosing-plugins):

```lua
require("ttymap.pack").setup({
    {
        "Kohei-Wada/ttymap",
        opts = {
            tps = {
                default = "fighter",                 -- what `f` flies
                colors = { airliner = "#ff8800" },   -- the airliner's color, as frame:point takes it
                aircraft = {
                    "plugin.tps.aircraft.airliner",
                    "plugin.tps.aircraft.fighter",
                    "plugin.tps.aircraft.drone",
                    "glider",
                },
            },
        },
    },
})
```

| Setting | Default | Meaning |
| --- | --- | --- |
| `default` | `false` | The id of the aircraft `f` flies, the last part of its module's name; false: the one flown last, at first the airliner |
| `aircraft` | `{ "plugin.tps.aircraft.airliner", "plugin.tps.aircraft.fighter", "plugin.tps.aircraft.drone" }` | Modules that each return an aircraft, in the order *Fly* lists them. A list given replaces this one |
| `colors` | `{}` | Colors by aircraft id, over the aircraft's own |

### Your own aircraft

An aircraft is a Lua module that returns a table; its name in
`aircraft` above adds it, as the airliner and the fighter are added. A
module of your own is a file in `~/.config/ttymap/lua/` (`glider.lua` is
`"glider"`), or a file in the `lua/` directory of a
[plugin repository](plugin-api.md#in-a-git-repository) declared in
`ttymap.pack`. A plane takes its flying from `plugin.tps.plane`:

```lua
-- ~/.config/ttymap/lua/glider.lua
local plane = require("plugin.tps.plane")

return plane.aircraft({
    name = "Glider",
    color = "#e0e0e0",
    -- Lines { x1, y1, z1, x2, y2, z2 } in metres: x right, y ahead, z up.
    shape = {
        { 0, -4, 0.5, 0, 3, 0.5 },
        { -9, 0, 0.6, 9, 0, 0.6 },
        { -1.5, -4, 0.6, 1.5, -4, 0.6 },
        { 0, -4, 0.5, 0, -4.5, 1.8 },
    },
    chase = { 15, 30, 60 }, chase_start = 2,
    eye = { 2, 1 },
    handling = {
        max_bank = 50, bank_step = 10, max_pitch = 15, pitch_step = 5,
        turn_rate = 25, attitude_tau = 0.4, speed_tau = 2, start_speed = 25,
        min_speed = 20, max_speed = 70, speed_step = 5, cruise = 70, fast_step = 5,
        ceiling = 4000,
    },
})
```

What the table holds:

| Field | Meaning |
| --- | --- |
| `name` | Its row in *Fly* |
| `color` | The model's color, `"accent_alt"` if nil |
| `shape` | Its drawing, as `ttymap.map.add_model` takes `segments` |
| `far`, `span` | Optional: a drawing of a few strokes for when it is under 14 dots across, and the metres it spans |
| `chase` | Metres from the camera to it, stepped by the zoom keys and the wheel; `chase_start` is the step it starts at |
| `eye` | `{ ahead, up }`: metres from its origin to the nearest step, the cockpit |
| `handling` | For `plugin.tps.plane`: the most it banks and pitches and how much a press adds, the degrees a second it turns at full bank, the seconds its attitude and speed take to follow, the speed it starts at, its speeds in m/s (`speed_step` a press up to `cruise`, `fast_step` above), and its ceiling in metres above the sea |

`plane.aircraft` fills in how a plane moves, and `plugin.tps.hover`'s
`aircraft` how a drone moves (`speeds` and `speed` in place of
`handling`). An aircraft that moves another way gives these itself:

| Field | Meaning |
| --- | --- |
| `start(at, old)` | Returns its state, `craft`, starting at `at` = `{ lon, lat, heading, ground }` (`ground`: metres above the sea), with `alt` too when switched to in flight; `old` is the state of the aircraft switched from |
| `keys` | A list of `{ id, label, map = { actions } or key = { keys }, press = fn(craft), release = fn(craft) }`: keys bound while it flies, `map` taking the keys of those [map actions](configuration.md#keys). The map's turn and pitch actions look around unless it takes them |
| `step(craft, dt, ground_at, frame)` | Moves it `dt` seconds on; `ground_at(lon, lat)` gives the ground's height there, or nil, and `frame` is the frame it flies over, for its buildings (`frame:roof`, `frame:wall`, see [plugin-api.md](plugin-api.md#drawing-each-frame)). A string returned is notified; `craft.ended`, a reason, ends the flight |
| `pose(craft)` | `{ lon, lat, alt, heading, pitch, roll }`, `alt` in metres above the sea |
| `hud(craft)` | The line shown bottom left |
| `hint` | Optional: notified when it starts |
| `look(craft)` | Optional: the heading and pitch (`0..150`, as `eye = true` takes it) its camera looks at; the camera then stands back along them, or at `eye`, and the map's turn and pitch actions do not look around |
| `drag(craft, turn, tilt)` | Optional: what a drag does, in place of looking around |
| `eye_name` | Optional: what the HUD calls the nearest step, `"cockpit"` if nil |

### For other plugins

Another plugin reads the aircraft that flies from `require("plugin.tps")`:

| Function | What it does |
| --- | --- |
| `current()` | The aircraft flying, as `on_step` last gave it, or nil while nothing flies or it waits for the ground to load |
| `on_step(fn)` | `fn(flight, frame)` each frame the aircraft moves, from the flight's own tick, after it moved and was drawn: `flight` is where it is in this frame, whichever `on_tick` runs first, and `frame` is that tick's [frame](plugin-api.md#drawing-each-frame) |
| `on_change(fn)` | `fn(flight)` when a flight starts, on its first step, or switches aircraft; `fn(nil)` when it ends, however it ends |

Each returns a handle whose `:remove()` stops the calls. A function that
raises is dropped with an error notification, and the flight flies on.
`flight` is a new table each step:

| Field | Meaning |
| --- | --- |
| `id`, `name` | The aircraft's id (the last part of its module's name, `"demo"` for the demo) and its row in *Fly* |
| `lon`, `lat`, `alt` | Where it is, `alt` in metres above the sea |
| `heading`, `pitch`, `roll` | Degrees, as `pose` gives them; `heading` in `0..360` |
| `speed` | Metres a second it moved along its path in this step; 0 on its first |
| `span` | Metres from wingtip to wingtip of its drawing |
| `dt` | Seconds it moved by in this step, the `dt` of this frame's tick |

A plugin that keeps something beside the aircraft moves it by `dt`
there, so it never lags a frame behind:

```lua
-- ~/.config/ttymap/lua/plugin/shadow.lua: a mark on the ground under the aircraft.
local tps = require("plugin.tps")
local shadow = ttymap.map.add_marks({})
tps.on_step(function(f)
    shadow:set({ { lon = f.lon, lat = f.lat, glyph = "x" } })
end)
tps.on_change(function(f)
    if not f then shadow:set({}) end
end)
```



## Aircraft settings

OpenSky lets anonymous users spend 400 credits a day; a query around the
map costs one to four. An API client, made at
<https://opensky-network.org> under Account → API clients, gets 4000.
Give `aircraft` its credentials as options of ttymap's repository in
[`ttymap.pack`](configuration.md#choosing-plugins):

```lua
require("ttymap.pack").setup({
    {
        "Kohei-Wada/ttymap",
        opts = {
            aircraft = { client_id = "your-client-id", client_secret = "your-client-secret" },
        },
    },
})
```

| Setting | Default | Meaning |
| --- | --- | --- |
| `client_id`, `client_secret` | `false` | OpenSky API client; false: anonymous |
| `max_count` | `false` | Show only this many aircraft, those nearest the map's center; false: all |
| `interval_secs` | `false` | Seconds between refreshes; false: 5 with credentials, 12 without |
| `bbox_half_deg` | `5` | Half the side of the box queried around the map's center, in degrees. A bigger box shows more aircraft and costs more credits (up to 25 square degrees 1, 100 2, 400 3, else 4) |
