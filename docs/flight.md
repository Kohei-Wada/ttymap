# Flight

![A fighter seen from behind over Tokyo Bay](img/flight.png)

`f` flies an aircraft over the [3D view](3d-view.md), with the camera
chasing it from behind and above. It starts where the map is centred,
500 m over the ground, heading where the camera faces, and enters 3D if needed. It flies the
[default](#settings), else the one flown last in this session, else the
airliner. `f` again stops it.

*Fly* in the `:` palette lists the aircraft: the airliner, the fighter,
the [drone](#drone) and [your own](flight-api.md). Enter flies the one
chosen. In flight, choosing another switches to it where the aircraft
is, as high and on the same heading; choosing the one flying stops it.
The last row, *Haneda approach demo*, replays a four-minute approach
into Haneda RWY 34L and stops by itself after the roll-out. In the demo
only the look keys, the zoom keys and `f` apply.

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
| `k` `Up` / `j` `Down` | pan up / down | Speed up / slow down, 40–1400 m/s: 10 m/s a press up to 250 m/s, 50 m/s a press above |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: cockpit, then the chase distances |
| `f` | | Stop |

The look keys move the camera 5° a tap, and two seconds after the last
one it swings back behind the plane. The wheel steps the camera like the
zoom keys, once a swipe. A drag with either button swings the camera
round the plane, or looks around from the cockpit.

Keys that move the map (`b` / `w`, `C-u` / `C-d`, `gg`, `0`, `3`, `n`, a
jump to a search result or bookmark) stop the flight, at zoom 16 unless
they bring their own. Opening `:`, `/`,
`s`, `?`, `m` or `\` leaves it flying; `q` quits.

## Airliner and fighter

| | Airliner | Fighter |
| --- | --- | --- |
| Size | 39 m long, 34 m span | 17.5 m long, 11 m span, twin fins |
| Bank | 15° a press, up to 45° | 25° a press, up to 75° |
| Turn at full bank | 20°/s | 45°/s |
| Nose up / down | 5° a press, up to 20° | 10° a press, up to 40° |
| Climb at 250 m/s | about 85 m/s | about 160 m/s |
| Speed | starts at 80 m/s, reaches 90% of a new speed in about 3.4 s | starts at 250 m/s, about 1.1 s |
| Ceiling | 12000 m above the sea | 15000 m |
| Chase distances | 60, 120 (start), 250, 500, 1000 m | 30, 60 (start), 120, 250, 500 m |

## Things to know

- A terminal sends key presses and repeats but no releases, so a held
  key keeps the plane turning or climbing, and it levels out about a
  second after the presses stop. Where the terminal sends releases, a
  held look key turns the camera 90°/s (up and down 50°/s).
- There is no stall and no crash: the plane never flies lower than 15 m
  over the ground (over the sea where the terrain is not loaded), and
  pulls up there.
- A plane meeting a wall slides along it and turns with it, or, met head
  on, climbs its face; it keeps 2.5 m over roofs. This needs the
  buildings drawn: where they are not loaded yet, it flies through.
- At the start distance the whole plane is always in view; closer in, in
  a steep bank or dive, it may not be. The cockpit does not roll with
  the plane, and the plane is not drawn.
- The 3D view draws no runways, so the demo lands on the bare ground.

## Drone

The drone hovers 150 m over the place the map shows, facing where the
camera faces, to look at a town down to street height. It goes where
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

Where the terminal sends key releases, a tap moves it a little and a
held key moves it at full speed. Elsewhere it moves while the terminal
repeats the key, so after a tap it goes on for the terminal's repeat
delay. The wheel steps the camera; a drag turns the drone and tilts its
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
| `aircraft` | the airliner, the fighter and the drone | Modules that each return an aircraft, in the order *Fly* lists them. A list given replaces this one |
| `colors` | `{}` | Colors by aircraft id, over the aircraft's own |

`"glider"` above is an aircraft of your own: [Your own aircraft](flight-api.md).
