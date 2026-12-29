# 3D renderer

How the 3D view is drawn, and the reasons the code can't show. What it
looks like to a user: [3D view](3d-view.md).

## Shape

- Braille dots only, as on the flat map. Faces are outlines with an
  ordered dither by height class; colored faces (background colors) were
  rejected. Background colors are for the sky and the skyline, and for
  the ground and building faces (a cell takes a face's background when
  four of its eight dots are building), so buildings stand as masses on
  navy in the `dark` style and on cream in the `bright` one.
- No GPU or 3D library: each tile's geometry is extracted once into a
  scene (`view3d/scene.rs`); a frame projects the scenes through a
  perspective camera into a depth-tested face layer and a line layer at
  dot resolution, ground first, then buildings far to near, then packs
  the dots into cells (`pack.rs`). `view3d/mod.rs` runs the stages.
- The engine draws from the `Viewport` (`view3d: Option<View3d>`); only
  a held camera's lift outlives a frame, and the map while frames read
  an equal `Still`; models and plugin lines are drawn over it. An input
  to the map missing from `Still` shows a stale map.

## Bands

The ground is split by depth so each piece is drawn once.

- **Near tiles** (at the view's zoom, at most 40): roads, buildings,
  labels. Their range ends no closer than 2 km, however far in you zoom
  (`Camera::stretch` keeps each road class's share of it).
- **Mid tiles** (at most two zooms coarser, starting within 1.6 near
  ranges, at most 24): secondary and tertiary roads fading out, and
  buildings over 35 m from z14 tiles only. Fetched only when their
  ground, or a 650 m skyline on it, can be in view.
- **Far tiles**: terrain only, from a quadtree that splits a tile while
  it is nearer than three widths, so each draws at about the same size
  (at most 96, none below z3). They reach the sea's horizon from the
  eye, `sqrt(2·R·h)` with the earth's radius bent by refraction
  (k = 0.13), and at least 150 km. Each hangs a one-cell skirt so cracks
  between zooms stay shut. Major roads and water come from vector tiles
  two zooms coarser (at most 24), so no tile is fetched for them alone.
- Nothing is prefetched; a tile's arrival redraws.
- What decides draw distance and tile zoom is the eye's height over the
  ground, not the distance to the pivot: a camera raised `rise` metres
  draws as one standing `distance + rise / sin(pitch)` back. A plugin
  camera placed with `eye = true` keeps the orbit camera's formulas, its
  pivot a fixed distance ahead (`Camera::zp`).

## Terrain

- Each tile's ground is a 32×32 grid from Terrarium PNGs read at the
  tile's zoom − 3 (one cell, one DEM pixel), rasterized into a terrain
  depth buffer. Water areas color the terrain inside them; all but
  rivers also lie level at their shore's mean height where that stands
  above the ground.
- **The lower of two reads.** Coarse DEM tiles ring along shores
  (hundreds of metres up and down where the ground is flat); finer ones
  stand building clusters up as hills. Near tiles are also read two
  zooms finer, each corner the mean of its 4×4 pixels taken before the
  sea floor is cut, and each corner keeps the lower read.
- **Bare ground** (`terrain/bare.rs`). SRTM, the DEM under most cities,
  sees buildings. On z14 tiles (the only ones with heights) a corner is
  lowered toward a morphological opening of the ground by at most half
  the tallest building within three cells, so a hill with houses keeps
  its height. Only where the DEM is SRTM, told by whole-metre heights:
  3DEP, lidar and EU-DEM are bare already. While the neighbouring tiles'
  buildings load, the grid is drawn as read and replaced: waiting for them stalled frames.
- **Quiet in cities.** Slope dots and ridge outlines are scaled by the
  relief in sight, the camera's distance and the ways per tile, so a
  city keeps only big mountains' dots. Protected areas get no land-cover
  dots: they span whole ranges and hid the slopes.
- Slopes over 15° that face the light get the far ground's land dots:
  15° is how far the flight camera looks down, and such a slope filling
  the view went black.
- The pivot is the ground averaged over about a tile, and the eye climbs
  to clear a ridge (`Relief.lift`). A pan holds the pivot instead
  (`Viewport.hold`): lifted where the ground asks, it comes back toward
  the camera at rest with distance moved (`KeptUp`).
- Whatever stands on the ground reads the triangles drawn
  (`TileGround`): a far tile's coarser mesh too, whose cells `Relief`
  carries for the `Lens`.

## Fog, roads and the horizon

- Fog runs from the end of the near tiles to the horizon, linear in
  inverse depth. A smoothstep in metres barely showed before the far
  shore.
- Roads stop with the fog (trunk and primary at 0.3 of it, motorways at
  0.6, tertiary 0.3 and secondary 0.45 in the mid band): ending them
  later piles them into level stripes along the horizon.
- A near way's segment past its class's end over any ground of its tile
  is not cut to the grid.
- Raised ways stand on the straight line between their ground at the
  tile's edge where higher, so tiles agree. Each tile draws its own
  stretch. Deck edges take a slot before buildings' so threads agree.
- Buildings that cannot show are dropped a cell at a time
  (`scene::Cells`, 8×8 a tile) before projecting: out of sight, or too
  low and far to show (`look::gone`).
- A building past `FADE_FROM` that shows no edge is left out: its faces
  hid most road dots in the near range's tail.
- Lines on terrain test depth at each dot's center, where the terrain's
  depth is taken; testing where the line was sampled dropped roads near
  the seam.
- The horizon line gets one row of `sky` dots above it; two rows read as
  a second stripe.

## Sky

- The sun's position comes from the U.S. Naval Observatory's
  approximate solar coordinates, with no network. Four looks blend by
  the sun's height (−12° to −4° night to morning or evening, +2° to +20°
  to noon), the hour angle telling morning from evening. The sky is
  drawn for the world's time each `Draw` carries (`ttymap.clock()`), to
  the minute. The app wakes to send a still 3D view again when that
  clock's minute turns.
- With 24-bit colors a cell all sky is an upper half block in two
  colors, so the gradient steps twice a row; a dither of whole cells
  showed a checkered grain. The cursor is moved to the cell after each
  block element, since a terminal may take one as two cells wide.
  Without 24-bit colors each look is one
  xterm color, switched halfway through a blend: a gradient in the
  cube's few blues broke into stripes.
- The skyline: a cell part sky takes the sky as background and a block
  element in the ground's color, eighths from the terrain's true edge,
  else quadrants. A building's top cell keeps its braille roof line on
  the sky: of the three ways tried it read best and jittered least.
- Stars (`data/stars.tsv`, made by `scripts/gen-stars.py`) are
  precessed to the date, one matrix a frame. They fill only cells all
  sky after packing, so the ground, models and labels hide them.
- Colors keep a motorway at 2.9:1 or more at the horizon in every look.

## Walls up close

Dots on near low walls (`view3d/walls.rs`) are kept by a hash of their
place on the wall, so they neither pop nor swim as the eye moves. A dot
is depth-tested a little nearer than its wall and as no face's own, so a
nearer wall of the same building hides it.

## Screen and ground

Lua runs in the app, the terrain in the engine, and the screen must be
read against the frame on it, not the camera in flight. So a 3D
`MapFrame` carries its `View3d` and a `Relief` (`view3d/relief.rs`): its
size, where the near ground ends, the pivot, and the near and far grids
(each sent once and kept by the app).

A `Lens` built from it rebuilds the camera and maps both ways; marks are
projected in the engine (`view3d/marks.rs`) against the same `Relief`,
so a mark is found where it is drawn. A `World` (`view3d/world.rs`)
answers ground, roofs, decks and walls without the camera, for `ttymap.world`.

- Screen to ground leaves buildings out: the ground under a roof is
  where a mark on it stands.
- `project` answers nil past the near ground, because marks are not
  drawn there.
- Far grids cross the pipe in whole metres.

## Testing

- Golden frames (`view3d/golden_tests.rs`, `UPDATE_GOLDEN=1` to
  regenerate): `shinjuku-*` and `tokyo-*` with terrain off from an
  OpenFreeMap fixture tile, `terrain-*` on synthetic hills covering the
  bands, fog and ridges, `sky-*` at a fixed moment in both styles.
