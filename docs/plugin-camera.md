# The camera

`ttymap.map.camera()` and the per-frame `frame:camera()` return a table
of the same shape. Part of [Writing plugins](plugin-api.md).

| Field     | Meaning |
|-----------|---------|
| `lon`, `lat` | map center |
| `zoom`    | zoom level |
| `heading` | degrees clockwise from north the top of the map faces, `0..360`: the flat map turns like the 3D camera, and both share one heading |
| `pitch`   | degrees the 3D camera is tilted away from straight down: `0` looks straight down, larger looks toward the horizon (the web-map convention, as in MapLibre). The keys keep it within `10..78`; `0` on the flat map |
| `alt`, `sea`, `eye` | where the 3D camera was put [off the ground](#off-the-ground), as `set_camera` takes them: `alt` is `false` for a camera circling the ground |
| `fov`, `roll` | the [field of view and the roll](#lens-roll-and-aim) in degrees: `45` and `0` unless set, `roll` in `-180..180` |
| `mode`    | `"2d"` or `"3d"`. The latest camera turns `"2d"` as soon as 3D starts easing out (heading and pitch follow the easing until it lands); the per-frame one says whether that frame was drawn in 3D |
| `driver`  | who moves the camera: `"user"`, `"flight"` or `"follow"` ([Who drives the camera](#who-drives-the-camera)). `ttymap.map.camera()` only |

`ttymap.map.camera()` is the latest camera, mirrored before each redraw
is requested; the per-frame `frame:camera()` is the camera the frame on
screen was drawn from, which lags while frames are in flight. Read the
first to base a move on the camera as it is, and draw with the second.

`ttymap.map.set_camera{ lon=, lat=, zoom=, heading=, pitch=, mode=,
alt=, sea=, eye=, distance=, fov=, roll=, look_at= }` changes any of these in one dispatch; omitted fields
keep their value, and an unknown field or a non-number is an error.

Center and zoom apply
at once (zoom is clamped to the map's range). Heading applies at once
too, on the flat map as in 3D; pitch only in 3D (clamped to `10..90`,
where `90` looks level), and the flat map ignores it. A `mode` change
eases in or out of 3D like the `3` key, toward the given heading and
pitch.

The table `camera()` returns, less its `driver`, sets the camera back
as it was. The keys and the mouse keep to their own range of pitch:
they tilt a pitch set past it back, not farther.

## Off the ground

More fields place the 3D camera off the ground, for a camera that
chases or rides something in the air; the flat map ignores them:

- `alt`: metres above the ground at the center of the point the camera
  circles, as for models and marks; with `sea = true`, metres above the
  sea. From 20 km up the ground's height counts less, and from 30 km
  `alt` is above the sea. `alt = false` goes back to the ground, and leaving 3D does too. It needs terrain on: without it the camera
  circles the ground. The ground is drawn as far, and in as much detail,
  as from a camera circling the ground with its eye as high.
- `eye = true` (with a number `alt`): `lon`, `lat` and `alt` place the
  camera itself instead of the point it circles, `alt` metres above the
  ground there (or above the sea with `sea = true`), down to half a
  metre. `heading` is where it looks and `pitch` how far from straight
  down: `0..180`, so `90` looks level and `180` straight up (the keys
  stop at `150`). It does not climb. Walls closer than its near plane (10 cm) are cut there; from
  inside a building only its edges show, since walls face out and a
  roof is not drawn from below. `alt = false` goes back to the camera
  circling the ground, and leaving 3D does too.
- `distance`: metres from the camera to the point it circles. It sets
  the zoom, up to zoom 22 (about 15 m at 200 columns) even past
  `ttymap.opt.map.max_zoom`; a zoom key then comes back within the
  map's range. It counts as a zoom for who drives the camera.

The camera still climbs to keep over the ground around it and to see
that point over a ridge, so it may stand higher than `alt` and
`distance` put it: laid down level (`pitch = 90`) on the ground, it
stands a tenth of its distance up. `camera()` reports `alt` as set, not
the climb, and no `distance`.

## Lens, roll and aim

These too are for the 3D camera, circling a point or put with `eye`:

- `fov`: degrees the map area spans across, `15..100`. The camera stays
  where it is, so a wider view shows more around the same point and a
  narrower one enlarges it, with no more detail than before.
  `frame:meters_per_cell()` and `frame:eye().fov` follow.
- `roll`: degrees the camera banks clockwise, its right side down, as a
  model's `roll`. The picture turns the other way about the point the
  camera circles (the middle of the map area for an eye), so the horizon
  rises on the right. Labels stay upright.
- `look_at = { lon=, lat=, alt= }` turns the camera to face that point,
  in place of `heading` and `pitch`: giving either with it is an error.
  An eye faces it from where it stands. A camera circling a point looks
  past that point toward it, no lower than level, so it suits a point
  below the one it circles. `alt` (0 when left out) counts as the
  camera's own does: above the sea with `sea = true`, else above the
  ground under the camera, not under the point. The flat map takes the
  heading alone.

`look_at` is worked out once, when set: set it each tick to keep facing
something that moves. `fov` and `roll` apply at once in 3D and ease with
a `mode` change; the flat map ignores them, and leaving 3D puts them
back to `45` and `0`.

To animate, use `ttymap.map.fly` (below).

## Who drives the camera

The host keeps one owner of the camera: the user (keys, mouse, and
one-off moves such as `set_camera`), a flight
(`ttymap.map.fly`), or a follower (`ttymap.map.follow`). One flight or
follower holds the camera at a time; a new one takes it over and the
old one is cancelled. A flight or follower is also cancelled when any
other move touches an axis it drives, the user's or Lua's:

| Axis    | Driven by a flight                     | Touched by                                                       |
| ------- | -------------------------------------- | ---------------------------------------------------------------- |
| center  | always                                 | pans (keys, drag), the wheel on the flat map, reset, `set_camera{lon/lat}` |
| zoom    | always                                 | zoom keys, the wheel, zoom to world, reset, `set_camera{zoom}`   |
| heading | when it turns (`heading` or `turn`)    | rotate keys, north up, the secondary drag, `set_camera{heading}` |
| pitch   | when it tilts (`pitch`, in 3D)         | pitch keys, the `3` key, the secondary drag, `set_camera{pitch/mode}` |

A follower drives the axes it has set. Moves on other axes leave it
alone: turning the map during a flight that only pans turns it.
`ttymap ctl state` says who drives (`driver`), and `wait` waits while a
flight or follower does.

## Flights

`ttymap.map.fly{ lon=, lat=, zoom=, heading=, pitch=, mode=, fov=, roll= }`
flies the camera there over
`opts.duration` seconds; omitted fields keep their value, and an
unknown field or a non-number is an error. On the way it
zooms out and back in, the farther the higher (no higher than zoom 2),
as Mapbox GL's `flyTo` does, so a long flight crosses continents at a
low zoom while a short hop barely leaves its zoom. Without
`opts.duration` the flight takes longer the farther it goes, from 0.5 s
to 6 s.

Heading (the short way round) glides too when the target gives it, and
in 3D pitch, `fov` and `roll`. `turn=` instead turns by that many degrees clockwise, any
amount (`turn = 360` is a full turn, `-90` a quarter turn left). A
`mode` other than the current one switches at the start and eases
on its own.

Optional `on_done` / `on_cancel`
callbacks run once it arrives / once it is cancelled, after
`ttymap.map.camera()` shows where it stopped. `fly` returns the flight:
`flight:stop()` stops it where the camera is, without `on_cancel`, and
`flight:active()` is false once it arrived, was stopped or was
cancelled. A plugin stops its own flight this way, not another's.

## Followers

`ttymap.map.follow({ on_cancel = fn }) -> follower` is for a camera that
follows something, set each tick. It takes the camera at once, so a flight
started before its first `set` cancels it. `follower:set{ ... }` takes
`set_camera`'s table and moves the camera at once, as
`set_camera` does, and takes those axes (`look_at` takes heading and
pitch). Once it is cancelled, `on_cancel` runs and
`set` does nothing, so a plugin that keeps calling it does not fight the
user.

`follow{ release = { ... } }`, a `set_camera` table, is where the
camera goes when something else ends the follower, before that move: a
move with its own zoom keeps it, `n` or `3` end at the release's (`tps`
comes back to zoom 16 this way). `follower:stop()` lets go without `on_cancel`; `follower:active()`
is false after either.

`follow{ on_mouse = fn }` takes the mouse while the follower holds the
camera: a drag (either button) and the wheel go to `fn` instead of moving
the map, so they do not end it.

`fn` gets `{ wheel = 1 }` (toward the map)
or `{ wheel = -1 }` for each notch, and `{ turn =, tilt = }` for each step
of a drag, in degrees as a right drag turns the 3D map: add `turn` to the
heading and `tilt` to the pitch to follow the hand. A trackpad sends many
notches in one swipe.

Moving and clicking still only move the cursor
(`frame:cursor()`). Without `on_mouse` a drag or the wheel ends the
follower as above. Smoothing is the plugin's: it knows how its
target moves (`tps` swings its heading toward the plane's a little
each tick).
