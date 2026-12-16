# Bundled plugins

20 plugins. Twelve ship with the runtime; the 8 marked ⬇ are fetched from this repository, at the tag of the running version, on the first start after an install or update (see [Requirements](install.md#requirements)). Choose among those in [`init.lua`](configuration.md#choosing-plugins). Each is a reference for one shape — toggleable overlay, palette one-shot, window, palette provider, and a quick game. The list is the answer to "what is ttymap actually for". Plus two bundled libs: `ttymap.toast` renders `ttymap.notify(...)` toasts bottom-right for every plugin, and `ttymap.ctl` gives the [control socket](usage.md#external-control-unix-only-opt-in) its `camera`, `goto` and `say` methods (`ttymap ctl turn`, `ttymap ctl goto Tokyo Tower`, `ttymap ctl say ...`).

| Plugin | What it does |
| --- | --- |
| `aircraft` ⬇ | Live aircraft markers from the OpenSky ADS-B feed; a window lists altitude / speed; Enter centers the map. Anonymous by default; set OpenSky OAuth2 credentials via `require("ttymap.aircraft")` to lift the rate limit. |
| `attribution` | Always-on © OpenStreetMap chrome (legal hygiene for a map renderer). |
| `bookmark` | `m` opens the list of saved places: `Enter` flies there, `a` adds the current view, `r` renames, `d` `d` deletes. `require("plugin.bookmark").open("home")` goes there from Lua. Persists across sessions via `ttymap.storage`. Reference for runtime-saved state with zero new Rust. |
| `center` | Crosshair at the map center — handy when fast-panning. |
| `compass` | Bottom-right dial above the scale bar: the needle points north and turns with the camera, a tick marks where the camera faces, and a line names the heading. Hidden on maps under 20 rows. The needle's color is `require("plugin.compass").needle`. |
| `export` | `:` palette → dump current frame as ANSI to disk; pipe to `cat` or share as a snapshot. |
| `find` | `/` → find a place among the names the map shows, as Vim's `/` searches the text on screen: no network, flat or 3D. The selected name is shown reversed on the map; Enter flies there. With no match it names the world search's key. |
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
| `search` | `s` → search the world: forward geocoding via Nominatim, submitted with Enter. Enter on a result flies there and zooms in to show the place whole (street level when it has no extent, zoom 10 for a natural feature such as a mountain; a country no farther out than zoom 4 and a state than 6, as their extents take in far islands), never farther out than the view was when the place is in it or within half a screen of it, unless the place would not fit; elsewhere, at the zoom that fits the place. Each result shows its distance and direction from the view's centre, and among places named alike the near ones come first. Its id stays `search`, so a key bound to it with `ttymap.keymap.set` still opens it. |
| `terminator` ⬇ | Day/night boundary as a polyline; ☀ subsolar / ☾ antisolar markers; updates from the wall clock. |
| `tps` ⬇ | `f` → fly a plane over the 3D map, a wireframe airliner with the camera chasing it from behind and above; `:` palette → *Toggle fighter flight* flies a fighter instead (or switches to it in flight), *Haneda approach demo* replays an approach into Haneda RWY 34L. See [Flight](#flight-tps). |
| `turn_hint` | The first time per run the map is drawn in 3D, a notification says how to turn the camera. |
| `wiki` ⬇ | Wikipedia geosearch — markers + a window of nearby articles; Enter opens an extract paragraph. |

Each lives as a single `*.lua` (or directory with `init.lua`) under [`runtime/lua/plugin/`](../runtime/lua/plugin/) or [`plugins/lua/plugin/`](../plugins/lua/plugin/) — readable as a tutorial for writing your own. How they are laid out and loaded: [lua-architecture.md](lua-architecture.md#bundled-plugins).

## Flight (`tps`)

`f` (palette: *Toggle flight*) starts a flight where the map is centred,
500 m over the ground, heading where the camera faces, and enters 3D if
needed. While finer terrain loads in the first seconds, the plane keeps
that height over it, until you climb or descend. `f` again stops it,
whichever plane flies. *Toggle fighter flight* in the palette does the
same in a fighter, which turns, climbs and speeds up faster (see below).
In flight, choosing the other plane's entry in the palette switches to
it where the plane is, as high, on the same heading and as fast;
choosing the one flying stops it. A plane switched in above its ceiling
sinks to it. *Haneda approach demo* in the palette replays a four-minute
approach into Haneda RWY 34L instead: a base leg over Tokyo Bay, a left
turn onto a 12 km final, a 3° glide slope down to the runway, and the
roll-out, after which it stops by itself.

While a flight runs, the map's own keys fly the plane, which always flies
forward, and look around it (they are the plane's only then, and follow
your [rebinds](configuration.md#keys) of the map actions); `K` / `J` are
the flight's own:

| Keys | Map action | What it does in flight |
| --- | --- | --- |
| `h` / `l`, `Left` / `Right` | pan left / right | Turn left / right; each press banks more, up to the plane's most (below) |
| `K` / `J` | | Nose up / down: climb / descend; each press pitches more, up to the plane's most |
| `<` / `>` | turn | Look left / right: swing the camera round the plane, the way they turn the map |
| `(` / `)` | pitch up / down | Look up / down, within the map's range (12° to 80° down) |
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
it, and swings behind it half a second after a turn. In a steep bank,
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

