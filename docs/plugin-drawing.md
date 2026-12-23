# Drawing each frame

`ttymap.on_tick(fn)` ([Keys, events and ticks](plugin-loops.md)) calls
`fn(frame, dt)` with a table of the frame on screen. Part of
[Writing plugins](plugin-api.md).

`frame` is the frame on screen, unlike `ttymap.map`, which is the
latest camera and the things kept on the map. **All drawing for
non-window plugins happens here.**

## Methods

| Method | What it does |
| --- | --- |
| `point`, `label`, `polyline`, `arc` | draw on the ground or above it ([below](#points-labels-and-lines-on-the-ground)); `arc` is the great-circle line between two coords |
| `text_anchored(anchor, rows_in, text, color, opts)` | text in a corner, upright, flat or 3D |
| `text_at(col, row, text, color, opts)` | text from a map cell, cut at the map's edge, e.g. over a name from `labels`; `{ reverse = true }` swaps its colours |
| `camera` | the camera the frame was drawn from ([The camera](plugin-camera.md)) |
| `area_width`, `area_height` | the map area's size in cells |
| `cursor`, `cursor_cell`, `project`, `unproject` | [screen and ground](#screen-and-ground) |
| `labels` | [the names on the map](#names-on-the-map) |
| `elevation`, `eye` | [the ground and the eye](#the-ground-and-the-eye) |
| `roof`, `wall` | [buildings](#buildings) |
| `place`, `street` | [the place's name and the street](#the-places-name) |
| `meters_per_cell` | the metres of ground one cell spans at the frame's center, nil where a camera put at its eye sees sky there |
| `inset`, `draw_inset` | [a small flat map](#a-small-flat-map) |
| `credits` | credit for data the frame draws besides the map tiles, today the 3D terrain's elevation, or nil; the bundled `attribution` plugin appends it |
| `anchored_width(anchor, rows_in)` | the width of the widest text drawn so far this frame on that row in from that corner, so other text there can yield to it |
| `anchored_rows(anchor)` | the rows in from that corner down to the farthest text there so far; windows on the right start below the `top-right` rows |

`text_anchored`'s anchor is a corner (`"top-left"`, `"top-right"`,
`"bottom-left"`, `"bottom-right"`) or `"bottom"`, centred on the bottom
row. It draws its text after every `on_tick` callback, over the marks
of all plugins, and under the windows; with `{ front = true }`, after all
windows. `{ width = cols }` fills the line with the
background up to `cols` columns, on the side away from the corner, so the
rows of a panel end in one straight edge instead of running into the map:

```lua
local lines = { "Balloon", "alt 2300 m", "wind 12 m/s" }
local w = 0
for _, l in ipairs(lines) do w = math.max(w, #l + 1) end
for i, l in ipairs(lines) do
    frame:text_anchored("bottom-left", i, l, "body", { width = w })
end
```

`frame:meters_per_cell()` is the metres of ground one cell spans
across the screen at the frame's center, for this frame: on the flat map
the scale everywhere at that latitude, in 3D the scale at the camera's
pivot (the ground farther away is smaller, nearer larger).

For a camera put with `eye = true` it is the scale of the ground at the
screen's center, and nil where the center shows sky. The bundled
`scalebar` draws its bar from it in both modes; the policy of what to
show stays in Lua.

## What drawing promises

Text drawn on `frame`, and points and labels on the flat map, are
cells of the map area's text grid: a character with its color and
background. ttymap keeps them and lays them over the map after the last
`on_tick` callback, under the windows, or over them with
`{ front = true }`.

Drawing does not write to the terminal at once, and `frame` has no call
that reads a cell back. Lines, and points and labels in 3D, go into the
map itself, in the next frame ([below](#points-labels-and-lines-on-the-ground)).

- Positions are whole cells, counted from the map area's top left.
- A wide character, such as a kanji, takes two cells; text is cut at
  the map's right edge between characters.
- Text on the flat map has the background color behind it; over a 3D
  frame it keeps the ground drawn under it.
- Colors are names or numbers, below. A name means the same on any
  screen; an xterm-256 number is a terminal's.

## Points, labels and lines on the ground

The world-space calls take an optional trailing `opts` table whose
`alt` is a height in meters above the ground; the flat map ignores it:

```lua
frame:point(lon, lat, glyph, color, { alt = 1000 })
frame:label(lon, lat, text, color, { alt = 1000 })
frame:polyline({ { lon, lat, alt }, { lon, lat } }, color, { alt = 50 })
frame:arc({ lon, lat, alt }, { lon, lat, alt }, color, { alt = 50 })
```

A polyline vertex or arc end without its own third element takes
`opts.alt`, else the ground; an arc climbs evenly from one end's height
to the other's.

On the flat map a line clears the other dots of each cell a fill
covers, such as the sea, so it stands out with a dark band round it.
With `{ halo = false }` it takes those dots in its color instead, as
lines always do in 3D; many short lines, such as moving trails, then
leave the map underneath.

Over a 3D frame (`frame:camera().mode == "3d"`) the same
calls are drawn through the 3D camera: on the ground or at `alt`, in
front of buildings, and dropped behind the camera or off screen. The
engine draws them into the next frame, so points and labels there have
the one-frame delay polylines always have.

On a turned flat map,
points, labels and lines go where the ground turned to; label text
stays upright. `text_anchored` draws as on the flat map, upright in
its corner, and `text_at` at its cell.

Colors are `"body"`, `"accent"` (the default),
`"accent_alt"`, `"muted"`, `"road"`, any window style (`"highlight"`, `"link"`, `"selected"`, `"muted_fg"`), any [`ttymap.opt.colors`](configuration.md#colors) name (`"water"`, `"label_city"`, …), an xterm-256 index or `"#rrggbb"`, drawn as `ttymap.opt.colors` draws it; window lines take the same names except the `ttymap.opt.colors` ones. An unknown name is an error.

## Screen and ground

Screen positions and the ground, flat or 3D, turned or not. A cell is
one character of the text grid, counted from the map area's top left:
`0, 0` is its top-left cell, `area_width() - 1, area_height() - 1` its
bottom-right one. `text_at`, `labels` and `text_anchored` count the
same way:

```lua
local col, row = frame:project(lon, lat, { alt = 1000 })  -- where `point` draws it
local lon, lat = frame:unproject(col, row)                 -- the ground under a cell
local lon, lat = frame:cursor()                            -- the ground under the mouse
local col, row = frame:cursor_cell()                       -- the mouse's cell
```

Each returns two nils when it has no answer: off the map area; in 3D
also behind the camera and for the sky. `project` takes the same
`opts.alt` as `point`, ignored on the flat map, and goes where the 3D
view draws the mark, on the terrain; past where the near ground ends it
returns nils, as marks are not drawn there.

With `{ sea = true }`, `alt` is above the sea and `project` answers as
far as a [mark](plugin-marks.md#marks) with `sea` is drawn.

Marks draw in front of
everything, so `project` answers for a point a ridge hides too; with
`{ occlude = true }` it returns nils where the terrain between the
camera and the point hides it (buildings left out). `unproject` and `cursor`
read the ground at the cell's center: the first terrain the line of
sight meets, buildings left out, out to the far mountains on the
horizon (with terrain off, only the near ground).

So a far cell
`unproject` answers for projects back to nils. To hit-test marks
against the mouse, compare `frame:project(...)` with `frame:cursor_cell()`,
which also works over the
sky where a plane at altitude may be drawn. They read the frame on
screen (how: [3D renderer](3d-renderer.md#screen-and-ground)).

## Names on the map

The names the map wrote into the frame, flat or 3D:

```lua
for _, l in ipairs(frame:labels()) do  -- { text, lon, lat, col, row, kind, color, street }
    -- l.text in ttymap.opt.render.language, l.lon / l.lat the place it names,
    -- l.col / l.row the map cell its first character is in
end
```

`kind` says what the name is, in a word, as the tiles tell it: a
place's class (`"country"`, `"city"`, `"town"`, `"village"`,
`"hamlet"`, `"suburb"`, `"quarter"`, `"neighbourhood"`, `"island"`),
a body of water's (`"lake"`, `"sea"`, …, else `"water"`),
`"station"`, `"airport"`, a shop's or other point's class with `_`
as a space (`"fast food"`, `"park"`), `"road"`, `"railway"` or
`"address"`. `color` is the color it is drawn in, your
[`ttymap.opt.colors`](configuration.md#colors) included: an xterm-256
index, or `"#rrggbb"` for a 24-bit one. A palette row takes both.

`street`, on a flat map's `"address"` only, is the nearest named road
in the same tile, within about 1/32 of the tile: a guess at the street
the house number is on, as the tiles carry only the number. It is nil
when no named road is that near, and in Japan, where an address names
its town and block rather than a street.

In the order the engine placed them. Names it left out because they
would overlap another are not in the list; names a window covers are.

## The ground and the eye

The ground and the camera of a 3D frame:

```lua
local m = frame:elevation(lon, lat)  -- metres above sea level, or nil
local eye = frame:eye()              -- { lon, lat, alt, fov, row, min_look_down }, or nil
```

`elevation` reads the terrain the frame was drawn on: the near tiles'
DEM, or past them the far terrain's as drawn, coarser the smaller it
shows, in whole metres. It returns nil
on the flat map, with terrain off, before that place's DEM tile has
loaded, and anywhere the frame has no terrain (far off screen).

`eye` is where the camera stands: `alt` in metres above sea level, including
the climb that keeps it over a ridge, so it can stand higher and
farther than `camera()`'s pitch alone puts it; `fov` is the degrees the
map area spans across, so something `size` metres wide `d` metres from
the eye is `size * frame:area_width() / (2 * d * math.tan(math.rad(eye.fov / 2)))`
cells across.

`row` is how far down the map area the point the camera
circles lies, from 0 at the top to 1 at the bottom: it drops from the
middle toward three quarters as the camera tilts toward the horizon.

`min_look_down` is the least angle, in degrees, the keys tilt the 3D
camera to look down, so a camera set with `pitch = 90 - look` stays
within their reach. Nil on the
flat map. For a camera set with `eye = true`, `lon`, `lat` and `alt` are
where it was put, `row` is 0.5 and `min_look_down` is -60: the keys tilt
it up to 60° above level. [`set_camera`](plugin-camera.md) tilts either
farther.

## Buildings

The buildings of a 3D frame, to fly round or stand on:

```lua
local top = frame:roof(lon, lat)  -- metres above sea, false, or nil
local d, top, facing = frame:wall(lon, lat, alt, heading, distance, { width = 30 })
```

Both read the buildings of the near tiles the frame was drawn with, each
solid from the ground up to its roof as drawn, standing on the same
ground; a courtyard is open. `roof` is the top of the highest building
drawn over the point, `false` over open ground, nil where the frame has
no buildings: the flat map, a tile not in yet, past the near tiles.

`wall` follows a level path from the point at `alt` metres above sea,
`distance` metres along `heading` (degrees clockwise from north), as a
disc `width` metres across (default 0): only buildings whose roof stands
above `alt` count.

It returns the metres along the path to where the
disc first touches one (0 when it starts in it or on it), that
building's roof in metres above sea, and the bearing its wall faces,
outward; `false` when the path is clear as far as buildings are loaded,
nil where none are loaded at its start.

Like the rest of `frame` they read the frame on screen, synchronously,
so they lag the latest camera by the frames in flight; they cost
nothing until called.

## The place's name

```lua
local name = frame:place(lon, lat)  -- "Nishi-Shinjuku, Shinjuku", or nil
local here = frame:place()          -- at the frame's center
```

The name of the place at a point, from the map tiles already loaded
around the frame's center, flat or 3D, in `ttymap.opt.render.language`.
It never asks a server. Points far from the center have only coarse
tiles to go on, or none.

Over wide water it is the water's name, such as `"Tokyo Bay"`. On land
it is the nearest neighbourhood, quarter or hamlet, and the town or
city it lies in. A numbered part of a quarter goes by the quarter's
name.

Each kind of name reaches so far, from 1 km for a neighbourhood to
20 km for a city: a town 30 km away is never given, and nil where no
name reaches. Of names alike in distance, one with a town border in
between comes last. Still, the nearest name is a guess, and at a
border it may name the neighbour.

So that the name holds still in flight, a name is kept until another
is clearly nearer, and a new answer is given once it has held for
0.6 s. Each line of code that calls `place` keeps this memory for each
point it follows: a point within 2 km of the one it asked about last.
A call costs about 10 to 60 µs.

```lua
local name, number = frame:street()  -- "Unter den Linden", "77"; nil, nil
```

The street at the frame's center, once it is drawn from z14 tiles: the
nearest road within 1/32 of a tile, by name or `ref` (`"A 100"`). Paths
count only as pedestrian streets; indoor ways not at all. `number` is
the nearest house number whose own nearest street it is; none in Japan.

## A small flat map

```lua
frame:inset({ lon = lon, lat = lat, zoom = 9, heading = 30, cols = 31, rows = 13 })
frame:draw_inset(1, 2)  -- true once a frame brings it
```

`inset` asks for a flat map `cols` by `rows` cells of the coast, rivers
and large roads, without names and with its water shaded. It is centred
on `lon, lat`, its top facing `heading` (0, north, by default). The
engine draws it with the next frame, so ask every tick; a frame has one.

`draw_inset(col, row)` paints the frame's inset with its top-left at
that map cell, cut at the map's edge, and returns false when the frame
has none. The 3D view's [minimap](3d-view.md#minimap) is one.
