# Flight

![A fighter banking left over Tokyo Bay](img/flight.png)

`f` flies an aircraft over the [3D view](3d-view.md), with the camera
chasing it from behind and above. It starts where the map is centred,
500 m over the ground, heading where the camera faces, and enters 3D if needed. It flies the
[default](#settings), else the one flown last in this session, else the
airliner. `f` again stops it.

*Fly* in the `:` palette lists the aircraft: the airliner, the fighter,
the [drone](#drone) and [your own](flight-api.md). Enter flies the one
chosen. In flight, choosing another switches to it in place; choosing
the one flying stops it.
The last row, *Haneda approach demo*, replays a four-minute approach
into Haneda RWY 34L and stops after the roll-out. In the demo
only the look keys, `v`, the zoom keys, `M` and `f` apply.

## Keys

While a flight runs, the map's keys fly the plane, which always flies
forward. They follow your [rebinds](configuration.md#keys) of the map
actions; `K` / `J` are the flight's own:

| Keys | Map action | What it does in flight |
| --- | --- | --- |
| `h` / `l`, `Left` / `Right` | pan left / right | Turn left / right; each press banks more, up to the plane's most |
| `K` / `J` | | Nose up / down: climb / descend |
| `<` / `>` | turn | Look left / right round the plane |
| `(` / `)` | pitch up / down | Look up / down, from 80° down at the plane up to 5° above level |
| `v` | | Look behind the plane |
| `k` `Up` / `j` `Down` | pan up / down | Speed up / slow down, 40–1400 m/s: 10 m/s a press up to 250 m/s, 50 m/s a press above |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: cockpit, then the chase distances |
| `f` | | Stop |

A look key moves the camera 5° a tap; two seconds after the last it
swings back behind the plane, unless *Flight: look back* in `:` turned
that off. The wheel steps the camera like the zoom
keys, once a swipe; a drag swings it round the plane, or looks around
from the cockpit.

Keys that move the map (`b` / `w`, `C-u` / `C-d`, `gg`, `0`, `3`, `n`, a
jump to a search result or bookmark) stop the flight, at zoom 16 unless
they bring their own. Other keys leave it flying.

## Airliner and fighter

| | Airliner | Fighter |
| --- | --- | --- |
| Bank | 15° a press, up to 45° | 25° a press, up to 75° |
| Turn at full bank | 20°/s | 45°/s |
| Nose up / down | 5° a press, up to 20° | 10° a press, up to 40° |
| Climb at 250 m/s | about 85 m/s | about 160 m/s |
| Speed | starts at 80 m/s, reaches 90% of a new speed in about 3.4 s | starts at 250 m/s, about 1.1 s |
| Ceiling | 12000 m above the sea | 15000 m |
| Chase distances | 60, 120 (start), 250, 500, 1000 m | 30, 60 (start), 120, 250, 500 m |
| Afterburner | | A flickering flame behind the nozzle, 1 m at 40 m/s to 16 m at 1400 m/s |

## Things to know

- Without key releases, a held key keeps the plane turning or climbing
  until about a second after the repeats stop. With releases, a held
  look key turns the camera 90°/s (up and down 50°/s).
- There is no stall and no crash: the plane never flies lower than 15 m
  over the ground (over the sea where the terrain is not loaded), and
  pulls up there.
- A plane meeting a wall slides along it and turns with it, or, met head
  on, climbs its face; it keeps 2.5 m over roofs. Where the buildings
  are not loaded yet, it flies through.
- Closer than the start distance, a banked plane may leave the view. The
  cockpit does not roll with the plane.

## Dials

While a flight runs, round dials bottom right take the place of the info
window and the line bottom left: speed and height over the ground on
log scales, the attitude and the compass turned to where the aircraft
flies. Where four do not fit, the attitude goes first; below three, the
line comes back.

The camera's distance and the drone's speed and look show bottom left
for a few seconds when they change.

The [minimap](3d-view.md#minimap) bottom left centres on the
aircraft, its heading up.

## Drone

The drone hovers 150 m over the place the map shows, facing where the
camera faces. It goes where
its keys say, stops when they are let go, and slides along walls.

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

With key releases a tap moves it a little and a held key at full speed;
without, it moves while the terminal repeats the key. The wheel steps the camera; a drag turns the drone and tilts its
camera.

## Settings

The settings are the `tps` options of ttymap's repository in
[`ttymap.pack`](plugins-from-git.md#choosing-plugins):

```lua
require("ttymap.pack").setup({
    {
        "Kohei-Wada/ttymap",
        opts = {
            tps = {
                default = "fighter",                 -- what `f` flies
                colors = { airliner = "#ff8800" },   -- as frame:point takes it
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
| `default` | `false` | The id of the aircraft `f` flies, the last part of its module's name |
| `aircraft` | the airliner, the fighter and the drone | Aircraft modules, in *Fly*'s order; a list given replaces this one |
| `colors` | `{}` | One color by aircraft id for the whole aircraft, in place of its paint |
| `dials` | `true` | The [dials](#dials) while flying; false: the line bottom left |
| `look_back` | `true` | The look swings back behind the plane; false: it stays until `v` |
| `afterburner` | `true` | The flame behind the fighter; false: none |

`"glider"` above is an aircraft of your own: [Your own aircraft](flight-api.md).
