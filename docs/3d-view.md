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
  straight over valleys, ramping to the roads they meet; tunnels,
  dashes from a dark mouth.
- **Parks and woods** in a green dot pattern half as dense as the sea's,
  under roads and paths. On a shaded slope the slope's dots show instead.
- **Terrain**: the ground at its elevation, slopes shaded by dots,
  mountains out to the horizon, and the main roads running into the
  haze. In cities the dots thin out unless the mountains are big ([Terrain](configuration.md#terrain)).
- **Sky**: colored by the sun at the map's center and the time of day,
  with the stars out at night and in space
  ([Sky](configuration.md#sky)).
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

Colors come from the style and your `ttymap.opt.colors`
([Colors](configuration.md#colors)).

## Minimap

A small flat map sits bottom left: water, rivers and large roads,
without names, the camera's heading up and an N on its frame. The
camera's eye (●) is at its centre, or, while one [flies](flight.md),
the aircraft (▲). It stands in for the flat map's compass. `M`, or
*Toggle minimap* in the `:` palette, shows and hides it, in 3D only; an
[option](configuration.md#options-reference) starts it hidden. It needs
a map 35 columns wide and 21 rows tall.

## Things to know

- Tiles in view are fetched as you look and show when they arrive;
  nothing is fetched ahead. Elevation comes from AWS Terrain Tiles;
  `ttymap.opt.render.terrain = false` draws flat ground and fetches none
  ([Terrain](configuration.md#terrain)).
- The sky's gradient needs 24-bit colors; without them each time of day
  is one color. If your terminal draws the skyline's block elements with
  gaps, set `ttymap.opt.render.blocks = false`
  ([Sky](configuration.md#sky)).
- In cities the elevation data counts buildings as ground. ttymap lowers
  the ground under towers, but only on the near tiles, so where they
  meet coarser ones the ground can step by about 10 m.
- A `layer` is no height: Akashi Kaikyō stands 12 m up, not 65.
- National parks and nature reserves get no green dots: they span whole
  ranges, and the dots would hide the slopes.
- `ttymap snap --3d HEADING,PITCH` writes a still of the 3D view, and
  `--time` fixes the sky ([Headless snapshot](scripting.md#headless-snapshot)).

How it is drawn: [3D renderer](3d-renderer.md), and from far out [3D globe](3d-globe.md).

## Terrain data and attribution

Elevation is [AWS Terrain Tiles](https://registry.opendata.aws/terrain-tiles/),
made by Mapzen. While terrain is drawn, the attribution line adds
"Terrain © Mapzen, USGS and others". The sources it stands for, as
[tilezen/joerd](https://github.com/tilezen/joerd/blob/master/docs/attribution.md)
requires them:

- Mapzen
- ArcticDEM terrain data DEM(s) were created from DigitalGlobe, Inc., imagery and
  funded under National Science Foundation awards 1043681, 1559691, and 1542736;
- Australia terrain data © Commonwealth of Australia (Geoscience Australia) 2017;
- Austria terrain data © offene Daten Österreichs – Digitales Geländemodell (DGM)
  Österreich;
- Canada terrain data contains information licensed under the Open Government
  Licence – Canada;
- Europe terrain data produced using Copernicus data and information funded by the
  European Union - EU-DEM layers;
- Global ETOPO1 terrain data U.S. National Oceanic and Atmospheric Administration
- Mexico terrain data source: INEGI, Continental relief, 2016;
- New Zealand terrain data Copyright 2011 Crown copyright (c) Land Information New
  Zealand and the New Zealand Government (All rights reserved);
- Norway terrain data © Kartverket;
- United Kingdom terrain data © Environment Agency copyright and/or database right
  2015. All rights reserved;
- United States 3DEP (formerly NED) and global GMTED2010 and SRTM terrain data
  courtesy of the U.S. Geological Survey.
