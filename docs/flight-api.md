# Your own aircraft

The [flight](flight.md) flies any aircraft a Lua module describes, and
other plugins can follow the one flying. The camera follows it with
`ttymap.map.follow` and the aircraft is a model from
`ttymap.map.add_model` ([The camera](plugin-camera.md)).

## An aircraft

An aircraft is a Lua module that returns a table; its name in the
`aircraft` [setting](flight.md#settings) adds it, as the airliner and the fighter are added. A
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
| `face_colors` | Optional: its paint, as `ttymap.map.add_model` takes `face_colors`; `color` then colors its lines and the `far` drawing |
| `shape` | Its drawing, as `ttymap.map.add_model` takes `segments` |
| `faces` | Optional: its surfaces, as `ttymap.map.add_model` takes `faces`; the `far` drawing stays lines |
| `far`, `span` | Optional: a drawing of a few strokes for when it is under 14 dots across, and the metres it spans |
| `chase` | Metres from the camera to it, stepped by the zoom keys and the wheel; `chase_start` is the step it starts at |
| `eye` | `{ ahead, up }`: metres from its origin to the nearest step, the cockpit |
| `level` | Optional: true makes the cockpit look level along its nose, the horizon in the middle of the view, for one that keeps to the ground; else it looks down to the earth |
| `exhaust` | Optional: `{ nozzles = { { x, y, z, radius } }, min_speed, max_speed }` draws an afterburner flame behind each nozzle, growing from `min_speed` to `max_speed` in m/s, unless the `afterburner` [setting](flight.md#settings) is false |
| `body` | For `plugin.tps.plane`: metres across its fuselage, kept 2 m off walls; 4 if nil |
| `handling` | For `plugin.tps.plane`: the most it banks and pitches and how much a press adds, the degrees a second it turns at full bank, the seconds its attitude and speed take to follow, the speed it starts at, its speeds in m/s (`speed_step` a press up to `cruise`, `fast_step` above; `max_speed` ends its [speed dial](flight.md#dials)), and its ceiling in metres above the sea. Optional: `start_agl`, the metres over the ground it starts at, 500 if nil. Optional: `hold_above`, metres over the ground; above them its nose stays where it was put, and its least speed rises 1 m/s for every 60 m over them. Optional: `orbit_above`, metres above the sea; above them `o` puts it [in orbit](aircraft.md#in-orbit) and takes it out. Optional: `speed_reach`, metres; out of orbit above `orbit_above` its top speed grows by `max_speed` for every `speed_reach` metres higher |

`plane.aircraft` fills in how a plane moves, and `plugin.tps.hover`'s
`aircraft` how a drone moves (`speeds` and `speed` in place of
`handling`; the fastest of its `speeds` ends its speed dial). The speed
dial of an aircraft with neither ends at 1,000 km/h. An aircraft that moves another way gives these itself:

| Field | Meaning |
| --- | --- |
| `start(at, old)` | Returns its state, `craft`, starting at `at` = `{ lon, lat, heading, ground }` (`ground`: metres above the sea), with `alt` too when switched to in flight, and whatever `fly` was given; `old` is the state of the aircraft switched from |
| `keys` | A list of `{ id, label, map = { actions } or key = { keys }, press = fn(craft), release = fn(craft) }`: keys bound while it flies, `map` taking the keys of those [map actions](configuration.md#keys). The map's turn and pitch actions look around unless it takes them |
| `step(craft, dt, ground_at, frame)` | Moves it `dt` seconds on; `ground_at(lon, lat)` gives the ground's height there, or nil, and `frame` is the tick's [frame](plugin-drawing.md); [`ttymap.world`](plugin-world.md) has the buildings. A string returned is notified; `craft.ended`, a reason, ends the flight |
| `pose(craft)` | `{ lon, lat, alt, heading, pitch, roll }`, `alt` in metres above the sea; `floor = true` in a step where the ground or the sea pushed it up, as low as it may fly, which over water [splashes](flight.md#things-to-know) |
| `hud(craft)` | The line shown bottom left; beside the [dials](flight.md#dials) unless it has a `note` |
| `note(craft)` | Optional: with the dials, a line shown bottom left for a few seconds each time it changes, in place of `hud`, and a second line kept there; `plane.aircraft` and the drone's `aircraft` give one when they give `hud` |
| `attitude` | Optional: false leaves out the attitude dial, for an aircraft whose pose neither banks nor pitches, as the drone |
| `height` | Optional: false leaves out the height dial, for one that keeps to the ground; the other dials close up |
| `flies` | Optional: false keeps it out of *Fly*, for one that keeps to the ground; `fly`, `aircraft_add`, the `default` [setting](flight.md#settings) and `f` after it was flown still take it |
| `title` | Optional: the word before what is notified while it moves: its `hint`, its `name` when switched to, what `step` returns and what ends it. `"Flight"` if nil |
| `hint` | Optional: notified when it starts |
| `look(craft)` | Optional: the heading and pitch (`0..150`, as `eye = true` takes it) its camera looks at; the camera then stands back along them with the aircraft in the middle of the view, or at `eye`, and keeps over the ground as the chase camera does. The map's turn and pitch actions do not look around |
| `drag(craft, turn, tilt)` | Optional: what a drag does, in place of looking around |
| `eye_name` | Optional: what the HUD calls the nearest step, `"cockpit"` if nil |

In orbit, a plane's line names the satellite picked in the satellite
plugin's panel: `require("plugin.satellite").target()` gives its
`{ name, tle }`, the TLE as `ttymap.sgp4` parses it, or nil until its
orbit is in.

## A plugin's own aircraft

A plugin brings its aircraft to the flight itself, so that its one line in
`ttymap.pack` is enough: `require("plugin.tps").bring(module)` adds
`module` after the user's `aircraft`. Each module is there once, and of
two with one id the first stays and the other is reported. `bring` keeps
only the name: the module loads when *Fly* lists it.

On a first start `ttymap.pack` fetches the plugins and loads each as it
arrives, so the flight may come after the plugin. The plugin looks on
each tick until `plugin.tps` is loaded, and stops at once when
`ttymap.pack` does not list `tps` as waiting, as when the flight is off:

```lua
-- lua/plugin/kites.lua in a plugin repository
local M = {}

-- Is the flight on but not loaded yet?
local function coming()
    for _, p in ipairs(require("ttymap.pack").list().packages) do
        for _, plugin in ipairs(p.plugins) do
            if plugin.name == "tps" and plugin.state == "waiting" and p.state ~= "failed" then return true end
        end
    end
    return false
end

function M.setup()
    local wait
    wait = ttymap.on_tick(function()
        local tps = package.loaded["plugin.tps"]
        if not tps and coming() then return end
        wait:remove()
        if tps then tps.bring("kites.aircraft.red_kite") end
    end)
end

return M
```

The user leaves out one of them with the `leave_out` [setting](flight.md#settings).

## For other plugins

Another plugin reads the aircraft that flies from `require("plugin.tps")`:

| Function | What it does |
| --- | --- |
| `current()` | The aircraft flying, as `on_step` last gave it, or nil while nothing flies or it waits for the ground to load |
| `on_step(fn)` | `fn(flight, frame)` each frame the aircraft moves, from the flight's own tick, after it moved and was drawn: `flight` is where it is in this frame, whichever `on_tick` runs first, and `frame` is that tick's [frame](plugin-drawing.md) |
| `on_change(fn)` | `fn(flight)` when a flight starts, on its first step, or switches aircraft; `fn(nil)` when it ends, however it ends |
| `fly(id, at)` | Flies the aircraft `id` from `at` = `{ lon, lat, alt, heading, speed, pitch, orbit }`: `alt` in metres above the sea, `speed` in m/s over the ground, `pitch` in degrees, `orbit` true to start a plane with `orbit_above` in orbit over that height; all but `lon` and `lat` optional. A plane leaves out what it is not given: it starts over the ground at its start speed, out of orbit. Raises for an unknown `id` |

`on_step` and `on_change` return a handle whose `:remove()` stops the calls. A function that
raises is dropped with an error notification, and the flight flies on.
`flight` is a new table each step:

| Field | Meaning |
| --- | --- |
| `id`, `name` | The aircraft's id (the last part of its module's name) and its row in *Fly* |
| `lon`, `lat`, `alt` | Where it is, `alt` in metres above the sea |
| `heading`, `pitch`, `roll` | Degrees, as `pose` gives them; `heading` in `0..360` |
| `speed` | Metres a second it moved along its path in this step; where it was put somewhere else, or the frame was a long pause, the speed of the step before |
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

## Over water

Something drawn beside the aircraft keeps a plane's height over
[water](flight.md#things-to-know) with
`require("plugin.tps.plane").over_water(lists)`. `lists` holds its
`segments` and `faces`, as `ttymap.map.add_model` takes them. It returns
`floor(ground, pitch, roll)`: the least metres above the sea for the
model's origin, posed `pitch` and `roll` degrees, over water `ground`
metres above the sea (the sea where `ground` is nil or under it).

```lua
local floor = require("plugin.tps.plane").over_water({ shape.segments, shape.faces })
local lift = floor(ttymap.world.elevation(lon, lat), pose.pitch, pose.roll)
if ttymap.world.water(lon, lat) then pose.alt = math.max(pose.alt, lift) end
```
