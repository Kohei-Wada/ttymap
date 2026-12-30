# 3D view

![Mt. Fuji by day in the 3D view, seen from Fujikawaguchiko across Lake Kawaguchi](img/3d-view.png)

Press `3` and the map leans back into a landscape: buildings stand at
their real heights, the ground at its elevation, and a sky lies over
the horizon. It is drawn in braille dots, like the flat map.

## Moving the camera

The camera circles the map's center.

- `3` enters or leaves the 3D view. Entering tilts the camera to the
  pitch you last used (55° the first time); leaving lays the map flat
  again and keeps the heading, since the flat map turns too.
- `<` and `>` turn it 5° a press, `(` and `)` tilt it 3° toward the
  horizon or toward straight down. Hold a key to keep moving. `n` turns
  back to north.
- A left drag pans along the ground. A right drag, or Ctrl + left drag
  in a terminal that keeps the right button, turns (sideways) and tilts
  (up and down): a drag across the whole map is a full turn, down its
  whole height 90°.
- Pitch is the angle from straight down: 0 looks straight down, and the
  keys and the mouse keep it between 10 and 78.
- Over mountains the camera climbs to stay above the ground and to keep
  the center in sight, so the center can look smaller than its zoom.
- While you pan, the camera glides over hills instead of following
  each one. It rises ahead of ground that comes too near and comes back
  down only as the map moves on. When you stop, it stays where it is:
  the center becomes the ground in the middle of the view, and the zoom
  and pitch are worked out again for it, so they can read differently,
  even past the zoom limit (zooming in then waits until you zoom out).
  The next pan brings them back to those you chose.

All keys are actions you can rebind ([Keys](usage.md#keys)).

## What it draws

- **Buildings** at their heights, as outlines with a dot pattern on
  their faces: towers over 90 m in `building_tall`, mid-rise ones in
  grays, low ones quiet. Close to a street the walls get fine dots, and
  closer still a line at each floor. Map tiles carry building heights
  from zoom 14 on, so zoomed further out buildings lie flat, and further
  still the 3D view shows tilted ground only.
- **Roads** near the camera as bands as wide as the road, lightly
  dotted between two kerb lines; farther off, where a band would be
  under four dots wide, as one line. Bridges stand 6 m a `layer` up,
  straight over valleys, ramping to the roads they meet; some 25 large
  ones stand at their real height. Tunnels are dashes from a dark mouth,
  lamplit inside.
- **Rivers** mapped only as a line, as water of a guessed width.
- **Parks and woods** in a green dot pattern half as dense as the sea's,
  under roads and paths; on a shaded slope, the slope's dots. Trees stand
  in nearby woods on terrain.
- **Terrain**: the ground at its elevation, slopes shaded by dots,
  mountains out to the horizon, and the main roads running into the
  haze. In cities the dots thin out unless the mountains are big ([Terrain](configuration.md#terrain)).
- **Sky**: colored by the sun at the map's center and the time of day,
  with the stars out at night and in space
  ([Sky](configuration.md#sky)).
- **Weather**, when a plugin sets one: a gray sky, clouds, fog,
  rain, snow and lightning
  ([Weather](plugin-marks.md#weather)).
- **Day and night** from over 30 km up: the ground's night side
  darkens by the sun at each place, all the way from 100 km. On the
  ball the line between day and night is where the `terminator`
  plugin draws it. The sky, names and marks keep their colors. Lower down the ground is drawn as by day, and the
  sky alone shows the time.
- **The earth as a ball** from high up, zoomed far out or with a camera
  put high with `eye = true` ([The camera](plugin-camera.md)). From
  700 km up the far ground gives way to a sphere with its seas, rivers,
  countries' borders and names. By 1500 km it is all there is, round
  against space. Zoomed out further the camera tips over to look
  straight down at the whole earth; zooming in tips it back.
- **Names** of places and stations at their spot, nearer ones first,
  never overlapping.
- **Plugins** draw in 3D with no change: points, lines and labels on the
  ground or at a height, kept marks and wireframe models
  ([Drawing each frame](plugin-drawing.md)). The bundled
  flight (`f`) flies a model over it ([Flight](flight.md)).

## Minimap

A small flat map sits bottom left: water, rivers and large roads,
without names, the camera's heading up and an N on its frame. The
camera's eye (●) is at its centre, or, while one [flies](flight.md),
the aircraft (▲). `M`, or
*Toggle minimap* in the `:` palette, shows and hides it, in 3D only; an
[option](configuration.md#options-reference) starts it hidden. It needs
a map 35 columns wide and 21 rows tall.

## Things to know

- Tiles in view are fetched as you look and show when they arrive;
  nothing is fetched ahead. Elevation comes from Mapterhorn;
  `ttymap.opt.render.terrain = false` draws flat ground and fetches none
  ([Terrain](configuration.md#terrain)).
- The sky's gradient needs 24-bit colors; without them each time of day
  is one color. If your terminal draws the skyline's block elements with
  gaps, set `ttymap.opt.render.blocks = false`
  ([Sky](configuration.md#sky)).
- Where Mapterhorn has only the global 30 m model (most of Africa, South
  America and Asia), it counts buildings as ground, and city centres
  stand a few metres too high.
- National parks and nature reserves get no green dots: they span whole
  ranges, and the dots would hide the slopes.
- `ttymap snap --3d HEADING,PITCH` writes a still of the 3D view, and
  `--time` fixes the sky ([Headless snapshot](scripting.md#headless-snapshot)).

How it is drawn: [3D renderer](3d-renderer.md), and from far out [3D globe](3d-globe.md).

## Terrain data and attribution

Elevation is [Mapterhorn](https://mapterhorn.com)'s terrain tiles, made
from open elevation data: national bare-ground models where a country
publishes one, and Copernicus GLO-30 elsewhere. It has no sea floor.
While terrain is drawn, the attribution line adds "Terrain © Mapterhorn
and its sources". The sources and their licenses are listed at
<https://mapterhorn.com/attribution>.

Saved areas and caches of ttymaps that took AWS Terrain Tiles keep them;
they are read where Mapterhorn can't be reached, and updating a saved
area saves Mapterhorn's.
