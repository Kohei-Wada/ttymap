# Bundled plugins

25 plugins. Thirteen ship with the runtime; the 12 marked ⬇ are fetched from this repository, at the tag of the running version, on the first start after an install or update (see [Requirements](install.md#requirements)). Choose among those in [`init.lua`](configuration.md#choosing-plugins). Each is a reference for one shape — toggleable overlay, palette one-shot, window, palette provider, and a quick game. The list is the answer to "what is ttymap actually for". Plus one bundled lib (`ttymap.notify`) that renders `ttymap.notify(...)` toasts bottom-right for every plugin.

| Plugin | What it does |
| --- | --- |
| `aircraft` ⬇ | Live aircraft markers from the OpenSky ADS-B feed; a window lists altitude / speed; Enter centers the map. Anonymous by default; set OpenSky OAuth2 credentials via `require("ttymap.aircraft")` to lift the rate limit. |
| `antipode` ⬇ | `:` palette → fly to the diametrically opposite point on the sphere. "What's directly below me through Earth?" |
| `attribution` | Always-on © OpenStreetMap chrome (legal hygiene for a map renderer). |
| `autospin` ⬇ | `:` palette → camera drifts eastward at a constant rate, looping at the antimeridian. The "this is a globe" demo. Manual pan yields the spin. |
| `bookmark` | `m` opens the list of saved places: `Enter` flies there, `a` adds the current view, `r` renames, `d` `d` deletes. `require("plugin.bookmark").open("home")` goes there from Lua. Persists across sessions via `ttymap.storage`. Reference for runtime-saved state with zero new Rust. |
| `center` | Crosshair at the map center — handy when fast-panning. |
| `compass` | Bottom-right dial above the scale bar: the needle points north and turns with the camera, a tick marks where the camera faces, and a line names the heading. Hidden on maps under 20 rows. The needle's color is `require("plugin.compass").needle`. |
| `ctl` | The `camera`, `goto` and `say` methods of the [control socket](usage.md#external-control-unix-only-opt-in) (`ttymap ctl turn`, `ttymap ctl goto Tokyo Tower`, `ttymap ctl say ...`): fly with `ttymap.animation`, look names up with Nominatim, show a caption with `ttymap.caption`. |
| `export` | `:` palette → dump current frame as ANSI to disk; pipe to `cat` or share as a snapshot. |
| `geo_quiz` ⬇ | "Find this city before time runs out" — a target pops up, you have ~30 s to pan / zoom so the map center lands as close as possible. Submit with Enter; the camera flies out to a view that frames both your guess and the real city with ◎ markers + a connecting line. Score is cumulative km error (golf-style, lower is better). Easy mode shows the country, hard mode doesn't. |
| `geohash` ⬇ | `:` palette → today's [xkcd #426](https://xkcd.com/426/) geohash in your geoip graticule, or any date in the map-center graticule. MD5 of date + DJIA opening (keyless, from geo.crox.net, cached), 30W rule included; ◎ marker, graticule outline, a window with distance from you. |
| `help` | `?` opens the keys of the focused window, then those of plugins and the map. |
| `here` | `:` palette → IP-geolocate then animate the camera home. |
| `info` | Top-right readouts: center / cursor / zoom / pan speed + bearing / solar time / distance from your geoip home / reverse-geocoded place name. |
| `ping_simulation` ⬇ | "Cyber-attack visualisation"-style growing lines pinging between cities — reference for animated polyline overlays. |
| `plugins` | `:` palette → a window with where the loaded plugins come from, their versions, and what failed to install; Enter opens a row, `u` updates, `R` restores. |
| `quake` ⬇ | USGS magnitude-2.5+ earthquakes from the past 24 hours; colored markers + a list window, auto-jumps to the highest-magnitude event. |
| `satellite` ⬇ | Multi-sat tracker (ISS, Hubble, …) with TLE fetch from CelesTrak and SGP4 propagation (the host's `ttymap.sgp4`). |
| `scalebar` | Bottom-right scale ruler on the last row that adapts to current zoom; in 3D it is the scale at the screen's center. |
| `search` | Forward geocoding via Nominatim, palette-provider style with debounced input. |
| `terminator` ⬇ | Day/night boundary as a polyline; ☀ subsolar / ☾ antisolar markers; updates from the wall clock. |
| `traceroute` ⬇ | `r` → host prompt → animated polyline grows hop-by-hop along the route as `traceroute(8)` resolves each next-hop IP via ip-api.com; a window lists hops (Enter to fly to a router), per-hop colour gradient, consecutive `*` runs collapsed in the panel. Its `require("ttymap.traceroute").command` override is unstable: its form will change. |
| `travel` ⬇ | Curated multi-country itineraries (Japan + Italy out of the box) with an animated tour: pre-overview → stop loop → post-overview, driven by `ttymap.director`. |
| `turn_hint` | The first time per run the map is drawn in 3D, a notification says how to turn the camera. |
| `wiki` ⬇ | Wikipedia geosearch — markers + a window of nearby articles; Enter opens an extract paragraph. |

Each lives as a single `*.lua` (or directory with `init.lua`) under [`runtime/lua/plugin/`](../runtime/lua/plugin/) or [`plugins/lua/plugin/`](../plugins/lua/plugin/) — readable as a tutorial for writing your own. How they are laid out and loaded: [lua-architecture.md](lua-architecture.md#bundled-plugins).
