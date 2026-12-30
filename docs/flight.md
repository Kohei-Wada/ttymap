# Flight

![A fighter banking left over Tokyo Bay](img/flight.png)

`f` flies an aircraft over the [3D view](3d-view.md), with the camera
chasing it from behind and above. It starts where the map is centred,
500 m over the ground, heading where the camera faces, and enters 3D if needed. It flies the
[default](#settings), else the one flown last in this session, else the
airliner. `f` again stops it.

*Fly* in the `:` palette lists the aircraft: the airliner, the fighter,
the [drone](aircraft.md#drone), the [shuttle](aircraft.md#shuttle) and [your own](flight-api.md). Enter flies the one
chosen. In flight, choosing another switches to it in place; choosing
the one flying stops it.

## Keys

While a flight runs, the map's keys fly the plane, which always flies
forward. They follow your [rebinds](configuration.md#keys) of the map
actions; `K` / `J` are the flight's own:

| Keys | Map action | What it does in flight |
| --- | --- | --- |
| `h` / `l`, `Left` / `Right` | pan left / right | Turn left / right; each press banks more, up to the plane's most |
| `K` / `J` | | Nose up / down: climb / descend |
| `<` / `>` | turn | Look left / right round the plane |
| `(` / `)` | pitch up / down | Look up / down round the plane, from 80° down at it up to 5° above level |
| `v` | | Look behind the plane |
| `k` `Up` / `j` `Down` | pan up / down | Speed up / slow down, 40–1400 m/s: 10 m/s a press up to 250 m/s, 50 m/s a press above |
| `a` `+` / `z` `-` | zoom in / out | Camera closer / farther: cockpit, then the chase distances |
| `f` | | Stop |

Above 100 km `o` puts the shuttle [in orbit](aircraft.md#in-orbit) and
takes it out, and in orbit `h` / `l` and `K` / `J` push it instead of
turning and pitching.

A look key moves the camera 5° a tap; two seconds after the last it
swings back behind the plane, unless *Flight: look back* in `:` turned
that off. The wheel steps the camera like the zoom
keys, once a swipe; a drag swings it round the plane, or looks around
from the cockpit.

Keys that move the map (`b` / `w`, `C-u` / `C-d`, `gg`, `0`, `3`, `n`, a
jump to a search result or bookmark) stop the flight, at zoom 16 unless
they bring their own. Other keys leave it flying.

How each one handles, its speeds and its camera steps:
[The aircraft](aircraft.md).

## Things to know

- Without key releases, a held key keeps the plane turning or climbing
  until about a second after the repeats stop. With releases, a held
  look key turns the camera 90°/s (up and down 50°/s).
- There is no stall and no crash: the plane never flies lower than 15 m
  over the ground (over the sea where the terrain is not loaded), and
  pulls up there. Over [water](plugin-world.md#water) its lowest part,
  banked or not, may come to 1 m over it, where it skims level.
  Skimming at speed, it throws up white spray behind it and lays a band
  of foam on the water that breaks up and fades, wider the faster it
  flies. A drone that stops low throws none. In the last metres its
  shadow shows on what is below it.
- A plane meeting a wall slides along it and turns with it, or, met head
  on, climbs its face; it keeps 2.5 m over roofs. A bridge deck is a
  roof from above and stops it from below and at its side; under a
  high one it flies through, as before buildings are loaded.
  [Trees](plugin-world.md#trees) stop it too.
- Looking up or down turns the chase camera round the plane, the plane
  three quarters down the view; it stays 2 m over the ground or roofs.
  The view tilts only as far as keeps a close plane whole. A wall
  pushing it into the plane sends it to the cockpit.
- The cockpit is the pilot's eye: the look keys and the nose turn it,
  up past level too. It does not roll with the plane. Its line 15°
  down sits three quarters down the view; as it looks down for the
  earth high up, that comes to the middle.
- High up, the camera, in the cockpit too, looks down at least 10° past the horizon, so
  the earth stays in view. That starts about 25 km up; at 1000 km it
  looks 40° down, and at most 86°, where far out the earth shows under
  the aircraft. In orbit the chase camera looks
  higher to keep the target in view ([In orbit](aircraft.md#in-orbit)).
- Scripts and AI agents can fly more aircraft beside yours over the
  control socket: [Flown from outside](flight-outside.md).

## Dials

While a flight runs, round dials bottom right take the place of the info
window and the line bottom left: speed, height over the ground, the
attitude and the compass turned to where the aircraft flies. Where four
do not fit, the attitude goes first; below three, the line comes back.

The speed dial runs evenly from still to the aircraft's top speed, a
tick at each quarter; faster, its needle rests at the end and the
number reads on, in km/s from 100,000 km/h. The height dial is a log
scale up to 10,000 km; from 100 km up the height reads in km.

The camera's distance and the drone's speed and look show bottom left
for a few seconds when they change. Above 100 km the shuttle's
`free flight` or `in orbit` stays there, in orbit with the line about
the target.

The [minimap](3d-view.md#minimap) bottom left centres on the
aircraft, its heading up.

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
                    "plugin.tps.aircraft.shuttle",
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
| `aircraft` | the airliner, the fighter, the drone and the shuttle | Aircraft modules, in *Fly*'s order before those [other plugins bring](flight-api.md#a-plugins-own-aircraft); a list given replaces this one |
| `leave_out` | `{}` | Ids of aircraft other plugins bring, left out of *Fly* |
| `colors` | `{}` | One color by aircraft id for the whole aircraft, in place of its paint |
| `dials` | `true` | The [dials](#dials) while flying; false: the line bottom left |
| `look_back` | `true` | The look swings back behind the plane; false: it stays until `v` |
| `afterburner` | `true` | The flame behind the fighter and the shuttle; false: none |

`"glider"` above is an aircraft of your own: [Your own aircraft](flight-api.md).
