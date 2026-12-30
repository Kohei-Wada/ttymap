# Marks and models

Things the map keeps and draws in every frame, with no Lua work per
frame. Part of [Writing plugins](plugin-api.md).

## Labels, layers and the sky

`ttymap.map.set_labels_visible(bool)` shows or hides every map label, and
`ttymap.map.set_layer_visible(name, bool)` every feature of one tile layer.
`ttymap.map.set_sky(value)` sets the 3D view's sky for the session and
takes what [`ttymap.opt.render.sky`](configuration.md#sky) takes: `true`
(follow the time), `false` (none), `"HH:MM"` (that solar time) or
`"morning"`, `"noon"`, `"evening"`, `"night"` (that look, the same at any
place and season); another value is an error. `ttymap.map.sky()` gives
back the sky now in the same form, the option's until `set_sky` is called.

## Weather

`ttymap.map.set_weather{...}` gives the 3D view a weather and returns a
handle; `handle:remove()` brings back the clear sky (idempotent).

```lua
local weather = ttymap.map.set_weather{ cloud = 1, rain = 2.5, visibility = 9000 }
weather:remove()
```

| Field | Meaning |
|-------|---------|
| `cloud` | share of the sky under clouds, 0 to 1; 0 when nil |
| `visibility` | how far one sees, in metres: fog under about 1000, clear air from 20000 up or when nil |
| `rain` | millimetres an hour: 1 is light, 10 heavy |
| `snow` | the same, as the water in the snow |
| `thunder` | `true` for lightning now and then |

An unknown field or an amount out of its range is an error. The view
turns from one weather to the next over a few seconds. There is one
weather: a second `set_weather` takes it over, from any plugin, and the
first handle's `:remove()` then does nothing.

It shows only in 3D, not with the [sky](configuration.md#sky) off, and
fades out as the eye climbs from 6 to 12 km. Without 24-bit colors the
sky turns gray but has no clouds, and the ground stays clear.

While rain, snow or lightning shows, a still view is drawn 15 times a
second.

## Marks

`ttymap.map.add_marks{...}` keeps a set of points and labels that the
host draws in every frame, flat and 3D, with no Lua work per frame. It
returns a handle: `handle:set{...}` replaces the whole set,
`handle:remove()` drops it (idempotent; `set` on a removed handle does
nothing).

A plugin whose data changes now and then (a feed that refreshes
every few seconds) builds the set when it changes instead of calling
`frame:point` every frame; in 3D the set crosses to the engine only when
it changes.

```lua
local planes = ttymap.map.add_marks{
  { lon = 8.57, lat = 50.03, glyph = "↗", color = "accent", alt = 3000 },
  { lon = 8.68, lat = 50.11, glyph = "●", label = "Frankfurt" },
}
planes:set{ { lon = 8.60, lat = 50.05, glyph = "→" } }
planes:remove()
```

| Field | Meaning |
|-------|---------|
| `lon`, `lat` | required; where the point stands |
| `glyph` | drawn as `frame:point` draws it: the first character, on the point |
| `label` | drawn as `frame:label` draws it: the cell right of the point onward |
| `color` | a color as `frame:point` takes it, default `"accent"`; names follow the theme |
| `alt` | metres above the ground, used by the 3D view; default 0 |
| `sea` | `alt` is above the sea, as a model's; the 3D view then draws the mark past where the near ground ends, as far as the screen reaches, lowered by the earth's curve as the far ground is; default false |

Each mark needs a `glyph`, a `label` or both. An unknown field or a
non-number is an error.

Sets draw under whatever `frame:point` and `frame:label` draw in that frame,
and in the order they were added, so a plugin can keep every marker in a
set and draw a highlighted one on top per frame. A set is one handle,
not a handle per mark, because the data it suits arrives in batches: a
refresh is one call and one message however many marks it holds.

## Models

`ttymap.map.add_model{...}` places a wireframe, or a solid, in the world once; the
3D view draws it in every frame until it is removed, with nothing sent
again per frame. It returns a handle: `handle:set{...}` moves it,
`handle:remove()` drops it (idempotent; `set` on a removed handle does
nothing).

```lua
local plane = ttymap.map.add_model{
  segments = { { 0, -20, 2, 0, 19, 2 }, { -17, -7, 2, 17, -7, 2 } },
  scale = 1, color = "accent",
  lon = 138.73, lat = 35.36, alt = 4500, sea = true,
  heading = 90, pitch = 0, roll = 0,
}
plane:set{ lon = 138.74, heading = 95 }
plane:remove()
```

| Field | Meaning |
|-------|---------|
| `segments` | required, empty for a model of faces alone; `{ x1, y1, z1, x2, y2, z2 }` lines in the model's own frame: x right, y ahead, z up, origin where it stands |
| `faces` | optional; flat polygons in the same frame, `{ x1, y1, z1, x2, y2, z2, x3, y3, z3, ... }`, three corners or more in order |
| `face_colors` | optional; a color for each of `faces` in their order, as `color` takes it; a face without one takes `color` |
| `unlit` | optional; `true` fills the faces in their colors as they are, not darker the more they turn from the light: for what looks the same from every side, such as spray or foam; default `false` |
| `shadow` | optional; `true` darkens what lies straight below it, the ground, a roof, a deck or the water, in the outline of its faces (or of its lines if it has none) as it is turned; default `false` |
| `scale` | metres per model unit, default 1 |
| `color` | the lines' color, and the faces' without `face_colors`: a color as `frame:point` takes it, default `"accent"`; names follow the theme |
| `lon`, `lat` | required on `add_model`; where the origin stands |
| `alt` | metres above the ground, or above the sea with `sea = true`, then lowered past the near ground by the earth's curve as the far ground is; default 0 |
| `heading`, `pitch`, `roll` | degrees: clockwise from north, nose up, right wing down; default 0 |

`set` takes the pose fields (`lon`, `lat`, `alt`, `sea`, `heading`,
`pitch`, `roll`); omitted ones keep their value. Segments, faces, scale, the shadow
and colors are fixed: remove the model and add another to change them. An
unknown field or a non-number is an error.

Models draw only in 3D, hidden behind nearer terrain and buildings and
under plugin lines and marks. One a few dots across draws as one dot
where it stands.

A shadow is no color of its own: the cells under it keep theirs,
darker, so it follows the style. It fades as the model rises and is
gone a hundred times the model's size up; it is hidden where the
ground under it is, and not drawn from far out or in a road tunnel.

Faces hide what is behind them, every model's lines included. Each is
filled in its color, darker as it turns from a light high in
the north-west. Seen from over 30 km up, the light is the sun, as
for the [ground](3d-view.md). The map is cleared in the cells they
touch and, but for the sea's dots, within two dots of them.

With `ttymap.opt.render.blocks`, the cells on the outline show the shape
in sextants, and lines beside the faces join it; without, the fill shows
behind the edges. Lines the faces do not hide stay bright.

The map's labels keep clear of the cells a model shows
on, as of each other: one in the way is left out, and comes back once it
has been clear for a few seconds, so a rocking wing does not make it
blink. A model hidden behind a building or ridge holds no labels back.
Plugin marks and per-frame labels are drawn over models.

Changes ride the next redraw, throttled like overlays
(`ttymap.opt.runtime.overlay_redraw_ms`), or every frame while an
[`animate`](plugin-loops.md) tick is registered; a camera move redraws at once
(a flight's or a tick's after the paint while an `animate` tick is
registered) and carries
every change made before it, so a model moved in the same tick as the
camera shows in the same frame.
