# Bundled plugins

Most plugins ship with ttymap; the [plugin page](https://kohei-wada.github.io/ttymap/plugins.html) shows them at work. Those marked ⬇ come from git, from the repository named in their row, at the tag the running version names, on the first start after an install or update (see [Requirements](install.md#requirements)). Choose among them in [`init.lua`](plugins-from-git.md#choosing-plugins). The bundled libs, such as `ttymap.toast` for notifications, are in [Writing plugins](plugin-libraries.md#libraries).

| Plugin | What it does |
| --- | --- |
| `aircraft` ⬇ [ttymap](https://github.com/Kohei-Wada/ttymap/tree/main/plugins/lua/plugin/aircraft) | Live aircraft from the OpenSky ADS-B feed, with their callsigns, in their own color ([`aircraft`](configuration.md#colors)). In 3D each one in the air is an airliner ([Aircraft in 3D](#aircraft-in-3d)). A window lists altitude / speed; Enter centers the map. Anonymous by default; give it OpenSky OAuth2 credentials to lift the rate limit (see [Aircraft settings](#aircraft-settings)). |
| `areas` | `:` palette → *Save this area* keeps the view's map and elevation for use offline, in several downloads when large; *Saved areas*: `Enter` flies there, `u` updates, `r` renames, `d` `d` deletes. |
| `attribution` | The map data's credits, always on. |
| `bookmark` | `m` opens the list of saved places: `Enter` flies there, `a` adds the current view, `r` renames, `d` `d` deletes. `require("plugin.bookmark").open("home")` goes there from Lua. Kept across sessions. |
| `center` | Crosshair at the map center. |
| `compass` | On the flat map, a bottom-right dial above the scale bar: the needle points north and turns with the camera, a tick marks where the camera faces, and a line names the heading. Hidden on maps under 20 rows. The needle's color is `require("plugin.compass").needle`. |
| `export` | `:` palette → save the frame as ANSI to a file. |
| `find` | `/` → find a place among the names on screen, as Vim's `/` does, without the network, flat or 3D. Each name is listed in its map color with what it is, a house number with the nearest named street (`1600 · near Pennsylvania Avenue`, a guess, and none in Japan; the street is matched too); the selected one is shown reversed on the map; Enter flies there. |
| `geo_quiz` ⬇ [ttymap-geo-quiz](https://github.com/ttymap/ttymap-geo-quiz) | Find a city before time runs out: about 30 s to bring the map's center as close as you can, Enter to answer, then a view of your guess and the city. The score is the total km off, lower is better. Easy mode shows the country. |
| `geohash` ⬇ [ttymap-geohash](https://github.com/ttymap/ttymap-geohash) | `:` palette → today's [xkcd #426](https://xkcd.com/426/) geohash in your graticule, or any date's in the map center's, from the DJIA opening at geo.crox.net; a marker, the graticule and your distance. |
| `help` | `?` opens the keys of the focused window, then those of plugins and the map. |
| `here` | `:` palette → find where you are from your IP address and fly there. |
| `info` | Top right: the center, the cursor, the zoom, the pan speed and bearing, the solar time, the name of the place from the map tiles, and the distance from where you are once *Jump to here* found it. |
| `minimap` | In 3D, a small flat map bottom left around the camera or the flying aircraft, heading up; `M` shows and hides it: [Minimap](3d-view.md#minimap). |
| `plugins` | `:` palette → a window with where the loaded plugins come from, their versions, and what failed to install; Enter opens a row, `u` updates, `R` restores. |
| `quake` ⬇ [ttymap](https://github.com/Kohei-Wada/ttymap/tree/main/plugins/lua/plugin/quake.lua) | Earthquakes of magnitude 2.5 and more in the past 24 hours, from USGS: markers and a list; it jumps to the strongest. |
| `satellite` ⬇ [ttymap](https://github.com/Kohei-Wada/ttymap/tree/main/plugins/lua/plugin/satellite) | Where the ISS, Hubble and other satellites are now, from CelesTrak's orbits. In 3D each is a model at its height, about ten cells across far off and true size near. |
| `scalebar` | Bottom-right scale; in 3D the scale at the screen's center. |
| `sky` | `:` palette → *Sky*: hold the 3D view's [sky](configuration.md#sky) at a time of day, follow the clock again, or turn it off, for the session. Escape puts the old one back. |
| `search` | `s` → search the world for a place or an address with Nominatim and Photon, and GSI for a Japanese address ([`goto`](scripting.md) says how), on Enter. Each result shows its distance and direction and what it is, in its map color; near places come first. Enter flies there and zooms to show the place whole, street level for a point, zoom 10 for a mountain; it does not zoom out when the place is already near the view. |
| `terminator` ⬇ [ttymap-terminator](https://github.com/ttymap/ttymap-terminator) | The line between day and night, with where the sun and the opposite point are overhead. |
| `tps` ⬇ [ttymap](https://github.com/Kohei-Wada/ttymap/tree/main/plugins/lua/plugin/tps) | `f` → fly an airliner, a fighter, a drone, a shuttle or your own aircraft over the 3D map, chosen with *Fly* in the `:` palette: [Flight](flight.md). |
| `turn_hint` | Says how to open help at each start until it is opened, then, after an update, that it has what's new; and how to turn the camera in 3D. |
| `wiki` ⬇ [ttymap-wiki](https://github.com/ttymap/ttymap-wiki) | Wikipedia articles near the map's center, as markers and a list; Enter shows the first paragraph. |

Each lives as a single `*.lua` (or directory with `init.lua`) under [`runtime/lua/plugin/`](https://github.com/Kohei-Wada/ttymap/tree/main/runtime/lua/plugin) or [`plugins/lua/plugin/`](https://github.com/Kohei-Wada/ttymap/tree/main/plugins/lua/plugin), or in its own repository — readable as examples for writing your own. How they are loaded: [Lua subsystem](lua-architecture.md#bundled-plugins).

## Aircraft in 3D

In 3D, each aircraft in the air is a model airliner at
its altitude, heading and climb, with its callsign beside it. One far off
draws in five strokes, about five cells across.

It is drawn out to the horizon, about as far as the box the feed is asked
for (`bbox_half_deg`). Aircraft on the ground keep their marker, out to the near ground.

Between the feed's updates each aircraft flies on at its speed, heading,
climb and turn. An update that finds it elsewhere moves it there over
three seconds. One whose position the feed has not
had for a minute stays where it was last seen.

## Aircraft settings

OpenSky lets anonymous users spend 400 credits a day; a query around the
map costs one to four. An API client, made at
<https://opensky-network.org> under Account → API clients, gets 4000.
Give `aircraft` its credentials as options of ttymap's repository in
[`ttymap.pack`](plugins-from-git.md#choosing-plugins):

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
