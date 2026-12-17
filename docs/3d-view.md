# 3D view

How the 3D view works and why it is built this way. Shipped in #495 (renderer
and `snap --3d`), #496 (interaction), #497 (colors, tall towers, small
terminals) and #501 (mouse turn and tilt). The Lua camera API that reads and
sets it came in #506; plugin drawing in 3D (#514) and screen positions to
the ground and back (#494) followed.

## Intent

A bird's-eye 3D view of the map: the camera tilts, turns around the map
center, and buildings stand up at their real heights. It is the base for later
plugin work (aircraft at their altitude, quake depths, building shadows from
the sun, camera tours), so the view came first and plugin drawing in 3D later.

It must look like ttymap: braille dots only, like the flat map, never blocks
of background color.

## Camera

`View3d { heading, pitch }` in degrees. Heading is clockwise from north.
Pitch is how far the camera is tilted from straight down: `0` looks straight
down, larger looks toward the horizon. This is the web-map convention
(MapLibre), and it is what Lua (`ttymap.map.camera()`), the keys and
`ttymap snap --3d HEADING,PITCH` use. In 3D, pitch stays within `10..78`, and
the first time the view enters 3D it eases to pitch `55`.

The engine keeps its own convention inside (`ttymap-engine/src/map/camera.rs`:
`90` looks straight down, kept within `12..80`) and converts at the Lua and CLI
boundary.

## Behavior

- **Enter and leave** (`3`, action `toggle_3d`): entering eases the camera
  from straight down to the last pitch used, heading kept. Leaving eases back
  to straight down, heading kept, then the flat map takes over: the flat map
  turns too, and the two share one heading, so leaving keeps the direction
  the user chose. `n` (`north_up`) turns either back to north.
- **Turn** (`<` `>`, `rotate_left` / `rotate_right`): 5 degrees a press.
  **Pitch** (`(` `)`, `pitch_up` toward the horizon / `pitch_down` toward
  straight down): 3 degrees a press. Holding a key keeps the camera moving
  smoothly; every change eases. Turning works on the flat map too; pitch
  does nothing there.
- **Mouse**: a left drag pans along the ground relative to the heading. A
  right drag, or Ctrl + left drag for terminals that keep the right button,
  turns (horizontal motion) and pitches (vertical motion): a drag across the
  screen width is a full turn, down the full height is 90 degrees of pitch.
  On the flat map a right drag turns it. Clicking on the map does nothing.
- **Zoom** changes the camera's distance. Below z14 tiles carry no building
  heights, so buildings are flat; zoomed out further, 3D shows tilted ground
  only.
- **Near range floor** (#569): zoomed far in, the near range (buildings,
  ways, near ground) still ends no closer than 2 km. Ground between where
  it would have ended and 2 km keeps the far ground's dots and fog, and
  each road class reaches the same share of the near range as without the
  floor (`Camera::stretch`).
- **Over terrain**: the camera circles the ground at the center, not a
  point under a summit (#584); the eye climbs to stay above the ground
  around it (#565) and until the line to the center clears any ridge
  (#566), then comes back down. The center then draws smaller, and the
  scale bar follows; the pitch Lua and `snap` report is the one set.
- **A raised pivot** (`alt`): how far the ground is drawn, and at which
  tile zoom, goes by the eye's height over the ground, not by the
  distance to the point the camera circles. With that point `rise`
  metres over the ground at the center, the camera draws as a camera at
  the same pitch circling the ground with its eye as high, standing
  `distance + rise / sin(pitch)` back: its near range, haze, road ends,
  label reach, building fade, slope quieting and zoom (tile zoom, road
  and label classes). Before, a chase camera 120 m behind a plane 2000 m
  up kept the 2 km near range of a camera 120 m away; the ground in sight
  starts some 5 km out, so only the far terrain showed. The frame's
  `Relief` carries the rise, so a `Lens` rebuilds the same camera.
- **An eye** (`alt` with `eye = true`): a plugin places the camera
  itself, down to half a metre over the ground, looking from straight
  down to 60° above level (engine pitch `90..-60`). The camera is the
  orbit one with its pivot a fixed distance ahead along the view
  (`max(300 m, height / sin(pitch))`, the pitch taken as at least 12
  for that), raised or sunk so the eye stands where it was put
  (`Camera::zp`), so the orbit view's formulas and numbers stay as they
  were. The ground is drawn as far as for a camera circling it from that
  pivot, its zoom set by that distance; it does not climb. The near
  plane is 10 cm: a wall, road, terrain cell or mark that crosses it is
  cut there, not dropped, and tiles and buildings are culled against the
  whole view, so a building overhead or the ground behind the eye is
  neither drawn nor kept for nothing. Inside a building only its edges
  show: walls face out and the roof is not drawn from below.
- **Walls on the ground**: a building part that starts on the ground
  (no `render_min_height`) reaches down to the terrain along each wall,
  as the roads follow it, and its roof stays level at the ground at its
  middle plus its height. Before, the whole building stood on the
  ground at its middle, so on a slope, and on the DEM's bumps in city
  centres (tens of metres between a building's corners in Shinjuku),
  the walls on the low side hung over the roads. Each wall reads the
  ground where it crosses a cell of the grid or the diagonal that
  splits it, as the near roads do, and between those the ground is the
  flat triangle the terrain is drawn with, so walls and roads lie on
  the drawn ground (`Grid::at` reads those triangles, not a bilinear
  surface that sagged up to 25 m from them on steep cells). The ground under a tile's buildings is read once
  per tile and grid, and a building follows it only where that shows,
  half a dot or more. A part that starts higher, a tower on its podium
  or a skywalk, stays up.
- **Tall towers**: at the default pitch and zoom 15, with the center 1 km
  south of the Tokyo Skytree (634 m) and heading north, the whole tower fits on
  a 200x60 screen.
- **Labels**: place and station names stand at their projected spot, nearer
  ones first, never overlapping each other or a model
  ([plugin-api.md](plugin-api.md#models)).
- **Plugins**: per-frame `frame:point`, `label`, `polyline` and `arc` draw
  through the 3D camera with no change to the plugin: on the ground (the
  terrain when it is drawn), or `alt` meters above it when the call passes
  `{ alt = … }` (see
  [plugin-api.md](plugin-api.md#drawing-each-frame)). They are drawn in front of
  buildings and labels, and dropped behind the camera, past the far end of
  the ground or off screen. `text_anchored` draws as on the flat map. A
  plugin can tell from `frame:camera().mode == "3d"`. The scale bar shows
  the scale at the pivot, the screen's center (`frame:meters_per_cell()`;
  it changes with depth). Windows and notifications are unchanged.
- **Kept marks**: `ttymap.map.add_marks` keeps points and labels that
  every frame draws, sent to the engine only when they change
  ([plugin-api.md](plugin-api.md#marks)).
- **Models**: `ttymap.map.add_model` places a wireframe once, which every
  3D frame draws until it is removed, hidden behind nearer terrain and
  buildings ([plugin-api.md](plugin-api.md#models)).
- **Screen and ground**: `frame:project(lon, lat, { alt = … })` gives the
  cell a point at `alt` draws at, and `frame:cursor()` /
  `frame:unproject(col, row)` the ground under a cell, with the camera and
  terrain the frame was drawn with (see [Screen and ground](#screen-and-ground)).
  info shows the ground under the mouse, and the aircraft plugin picks the
  plane drawn under it, up in the sky too.
- **Small terminals**: no panic or hang at any size down to 20x5, at any
  zoom, heading or pitch.

All key names are ordinary actions bound in `runtime/init.lua`, so users
rebind them with `ttymap.keymap.set`; they appear in help and the command
palette like other map actions.

## Look

Three ways to draw faces were built in a spike and compared live:

- **A, outline**: building edges only; faces only hide what is behind them.
  Clean, but tall buildings don't stand out from low ones.
- **B, outline + dots** (shipped): A plus a sparse ordered-dither dot pattern
  on faces, by height class. Tall buildings (over 90 m) get walls and roofs in
  `building_tall`, mid-rise ones in grays derived from `building`, low-rise
  ones only the roofs of near, large buildings. Low-rise areas stay quiet and
  tall buildings stand out.
- **C, colored faces** (background colors): rejected; the look of ttymap is
  braille.

Near low buildings (B leaves their walls empty) get **dots fixed to the
wall**, so a street reads as walls the eye walks along, like the towers'
dots, without claiming windows the tiles do not have:

- A grid of 1 m, 0.5 m and 0.25 m, nested: each finer spacing comes in
  between the coarser dots as it opens to 4 to 6 screen dots (6 to 9 on a
  wall turned from the light, which also gets darker dots), so the screen
  density stays about even. The ground floor of a building on the ground
  is a spacing finer, so it reads apart.
- Closer still, as a floor (3.5 m, then 3 m) spans 8 to 14 screen rows,
  each floor gets a dotted line, the first in a louder color; from 4 to
  10 rows a floor the roof's edge turns louder (less on `bright`, where
  it went heavy).
- Each dot is kept by a hash of its place on the wall, so dots neither pop
  nor swim as the eye moves. Dots fade out on walls 100 to 160 m away and
  as the eye rises 20 to 45 m over the roof, back to B.
- Dots stand on the wall's foot as its fill draws it, so where the wall
  follows a bump in the ground between its corners none hang below it.
- A dot is depth-tested a little nearer than its wall and as no face's
  own, so a nearer wall of the same building (a courtyard, a concave
  corner) hides it. With the eye inside a building there are none.

Colors come from the active palette, including the user's `ttymap.opt.colors`:
roads, rails, water and parks use the names they use on the flat map
(`road_*`, `water`, `river`, `park`, `wood`); buildings use `building` and
`building_tall` (see [configuration.md](configuration.md)). Both styles,
`dark` and `bright`, apply.

## Sky

The 3D view paints a sky above the ground, as the cells' background
color (#642; on by default,
`ttymap.opt.render.sky`, see [configuration.md](configuration.md#sky)).

- **The sun**: its height and bearing come from the map's center and the
  time, by the U.S. Naval Observatory's approximate solar coordinates
  (well within 0.5°), with no network. The time is the clock taken to the minute, a
  fixed time of day (mean solar time at the center, today), or for `snap
  --time` a fixed moment. While the view stands still the render thread
  draws the frame again when a minute turns, if the sky's colors at the
  horizon and the top have changed with it: every minute around sunset,
  not at all by day or at night.
- **Colors**: four looks, morning, noon, evening and night, each of
  four palette colors (`SkyColors`: high up, near the horizon, the glow
  over it and the band on it). Night turns to morning or evening while
  the sun climbs from -12° to -4°, and those to noon from +2° to +20°;
  the sign of the sun's hour angle tells morning from evening, blended
  over its middle so that noon and midnight have no jump where the sun
  stays low (in a day the colors move by at most 6 of 255 a minute, at
  Tromsø too). Each cell
  row takes the color for how far up the sky it looks, from the horizon
  (0) to the top of the screen (1), however high or low the camera
  looks, so a sliver of sky over a far view still runs from the horizon's
  color to the zenith's. The band fades out within the lowest 25%.
  With 24-bit colors and blocks, a cell all sky with nothing else in it
  is an upper half block (`▀`) in the color of its upper half on that of
  its lower half, so the gradient steps twice a row (#642); cells with
  dots or the skyline keep the row's one color. A dither of whole
  cells was tried and showed a checkered grain. Standing still or flying
  at 250 m/s the bytes a frame stayed within 0.2%; when the whole sky
  is drawn again (tilting the view) they nearly double, as the cursor is
  moved to the cell after each block element, whose width a terminal may
  take as two.
  The horizon is where the ground ends: under the eye's level by the
  eye's height over that distance and by the earth curving away, about
  1.3° seen from 2000 m. Without 24-bit colors the sky is one xterm
  color, fixed for each look (`dark`: 24 morning, 25 noon, 60 evening,
  17 night; `bright`: 195, 153, 224, 146) and switched halfway through
  each blend: a gradient in the cube's few dark blues broke into two
  stripes, and the xterm color nearest a blend turned the dusk into a
  magenta (#5f005f).
- **The bright style** has light looks of its own,
  pale as on a paper map: noon pale blue, morning pale blue over a cream
  horizon, evening lilac over peach, night a cool gray-blue darker than
  the others. Over any background the palette's looks are drawn, so a
  user's own light or dark `background` gets the style's sky. Of three
  sets tried (these, a deeper and a near-white one), the deeper one told
  the four apart best but dropped a motorway to 1.0:1 and a model's red
  to 1.4 high in the night sky; the near-white one barely read as a sky
  at noon. The bright style's lines are weak on white already (motorway
  3.8, streets 3.5, building edges 2.1), and a light sky costs most high
  up rather than at the horizon, where the dark style's band costs it:
  the model's red (`accent_alt`) holds 3.0 or more by day (3.0 at the
  top at noon and in the evening, 3.4–4.3 near the horizon) and 2.3 at
  the night's top; a motorway 2.1–3.1 by day and 1.6–2.3 at night; black
  text 8.9 or more.
- **The bright style's ground and buildings**: cream ground (#faf6ec)
  and darker cream faces (#ebe4d4) under gray edges (245), with a
  gray-blue haze (#98a4b4), so buildings stand as masses as they do on
  the dark style's black. A cell takes the face's background when four
  or more of its eight dots are building, so the step falls where the
  edge crosses the cell's middle; one or two dots flipped about as many
  cells in a slow turn, six more. Labels on a face keep the face behind them. Tall
  buildings' dots go paler (`building_tall` toward the face) so the
  towers do not turn blue. Without 24-bit colors these are picked by
  hand: ground 231, faces 254, edges 245, haze 103. Roads and parks
  rarely lie over a face (buildings hide what is behind them), so the
  faces were not made lighter for them. Lit and dark walls in two shades
  were left out: a cell would need its walls' side, and each change of
  shade is one more background change to send.
- **Which dots are sky**: those with no line, plugin drawing or building
  face on them and no ground behind (terrain), or above where flat ground
  ends. The haze color over the end of flat ground counts as sky.
- **The skyline**: a cell part sky and part ground takes the sky as its
  background and a block element in the background color in front: a
  lower eighth block (`▁`..`▇`) where both its dot columns are sky above
  ground, else the quadrants (`▘`..`▟`) the ground fills. The height of
  an eighth block is the terrain's top edge in each column, kept by the
  rasterizer to a fraction of a dot; without terrain, the sky dots of the
  cell's two columns and one on each side, weighted 1:3:3:1. Roads,
  shores and buildings' edges (`hard` dots), models and plugin lines keep
  their braille cells, and labels, written after the cells, stand in
  front. A building's top cell then shows the sky behind its roof line
  rather than lose the line under a block: of the three ways tried (that,
  the block in the line's color, and no sky in the cell), it read best
  as a roof, and in a slow turn over Shinjuku its skyline reversed less
  often (2.6 against 4.7 a frame) by steps of whole dots. The terrain's
  outline dots on the skyline become the edge between the two colors.
  `ttymap.opt.render.blocks = false` keeps braille on the skyline, for a
  terminal that takes block elements from a font with gaps between them.
- **Spike** (#642, three rounds): flat, gradient and dark skies, with the
  haze matching the sky or not, over the dark and bright styles and next
  to today's look. The bright style first kept its look: the dark
  style's sky under its dark lines lost too much contrast. The first gradient reached the light
  blue and orange of a real sky and dropped roads and white text to
  1.1–1.5:1 against it near the horizon. By day the shipped colors keep
  them at 6.3:1 or more (WCAG, 24 bits: motorway 6.3, white text 8.7,
  the plugins' cyan 6.9 against the noon's low sky then). The sunset band goes
  half way back toward the first gradient's orange, for a mountain
  against the sunset: right on the horizon a motorway stands at 2.9:1,
  cyan 3.1, the yellow `accent` 3.7 and white 3.9; 5% of the way up at
  4.2, 4.6, 5.4 and 5.8; 10% up at 5.7 or more. In braille alone the
  skyline stepped a whole cell at a time; the block elements step an
  eighth, and in a slow turn its small up and down jitter fell from 5.4
  to 2.5 reversals a frame (200x50, Fuji at dusk, 0.05° a frame) once
  eighth blocks took the terrain's true edge. Sunrise and sunset first shared
  their colors; the four looks came after flying at every hour. Their
  horizons hold a motorway at 2.9:1 or more (morning 3.0, noon 3.6,
  evening 2.9, night 6.1; 3.3 or more 5% up): the morning's band was
  picked as #d8a888 and darkened to #a27357 for it. Labels and windows
  stand on the map's background, not on the sky.

## Terrain

The ground stands at its real elevation (on by default; `ttymap.opt.render.terrain
= false` turns it off, see [configuration.md](configuration.md#terrain)). A spike
compared contour lines, depth profiles and slope shading live; slope shading
shipped:

- Each tile's ground is a 32×32 grid raised from AWS Terrain Tiles (Terrarium
  PNG, read at the tile's zoom − 3, so one cell is one DEM pixel), rasterized at
  braille-dot resolution into a terrain depth buffer. Buildings, roads, rivers
  and labels stand on it and hide behind ridges; water lies level at its shore's
  mean height; parks and woods keep their dots, read from a land-cover mask per
  tile. Protected areas (the tiles' `park` layer: national parks, nature
  reserves) get none: they span whole canyons and ranges, and their dots hid
  the slopes.
- **The lower of two reads.** The DEM is a surface model with two kinds of
  false bumps. Coarse Terrarium tiles ring along shores: at Ukishima in
  Kawasaki the z11 tile holds 227 m next to −103 m where the ground is about
  5 m, and a street across it climbed 100 m. Finer tiles ring elsewhere or not
  at all, but stand clusters of tall buildings up as hills (Odaiba: about 50 m
  at z11, 85 m at z13). So the near tiles' ground (the tiles at the view's
  zoom, which carry roads and buildings) is also read two zooms finer, each
  corner the mean of the 4×4 pixels of its cell (averaged before the sea floor
  is cut away, so a shore's ringing cancels), and each corner takes the lower
  of the two. Over eleven views (Ukishima, Haneda, Odaiba, the Shuto
  Expressway, the Tama, the Aqua-Line, Hakone, Kobe, Shinjuku) the highest
  ground under a road dropped or stayed within a few metres, and mountains
  kept their peaks. Far tiles keep the one read.
- **Bare ground.** Outside the US and parts of Europe the DEM under a
  city is SRTM, a surface model that sees buildings: a cluster of towers is
  a hill, and roads climb over it with the buildings drawn on top of their
  own height. Against GSI's bare-ground DEM (`dem5a`), each grid corner of a
  z14 tile was 3–11 m too high on average across eight cities (Shinjuku
  7.2, Marunouchi 10.7, Umeda 9.8) and up to 49 m at towers. On z14 tiles,
  the only ones with building heights (`map/terrain/bare.rs`):
  - *Ground* is a morphological opening of the corners (the highest of the
    lowest points of 13×13-cell squares, about 800 m at 35°), read 13
    cells past the tile so neighbours agree on their edges.
  - *How far down*: a corner is lowered to that ground by at most half the
    tallest building within three cells, smoothed over its 3×3 corners and
    never below the opening. A hill with houses on it keeps its height
    (Nagasaki, Kobe, Kamakura: their error dropped or held); a tower block
    lets the bump under it go.
  - *Only on SRTM*: its heights are whole metres; 3DEP, lidar and EU-DEM
    are not, and they are bare earth or smooth already. The share is the
    fraction of whole-metre pixels over 17×17 cells, from none under 30% to
    all at 60%. San Francisco, New York, London and Paris are read bit for
    bit as before (without the check, Nob Hill lost 38 m), Lisbon by under
    a metre.
  - Ground with no building within reach is read as before, bit for bit.
  - The tallest building per cell is read from the tile's `building` layer
    (outer rings' boxes, `render_height`, `hide_3d` skipped) and kept for
    256 tiles; a grid needs the 3×3 tiles around it. While they load it is
    drawn as read and not kept, then replaced: waiting on the disk for
    them stalled frames up to 34 ms while moving, and holding the grid
    back left holes in the far ground.
  - Measured (eight cities: Shinjuku, Asakusa, Marunouchi, Umeda, Nagoya,
    Minato Mirai, Tenjin, Sapporo): mean absolute error 7.1 → 3.2 m, the worst
    corner 49 → 27 m; the drone's ground at Shinjuku's west exit 56 → 40 m
    (GSI 39.5), at Asakusa's Nakamise 10.8 → 4.6 m (3.8). Hills (Kobe,
    Nagasaki, Atami, Onomichi, Kamakura, Hakone, the Arakawa dike): mean
    absolute error 6.0 → 5.3 m; single corners on a ridge or a dike drop up
    to 11 m (Nagasaki 9.5, its worst corner −18 → −26 m; Atami 11.5; the
    dike 9.8).
  - Not on far tiles (z13 and coarser carry no heights): there the city
    stays 7–11 m high, so where the near or mid tiles meet them the ground
    steps by about that. Cost: a z14 grid takes 1.2 ms instead of 0.3 ms
    once, plus 0.2 ms per new tile for its buildings; flying through
    Shinjuku at 500x140 the frames took the same time.
- Slopes turned away from a north-west light get sparse dots, colored by
  elevation from `terrain_low` up to `terrain_snow` at 3500 m. Lit snow gets dots
  too, fewer the more it faces the light: all of them where it is lit as little
  as shaded ground with dots, about half on flat snow, none on slopes facing the
  light, so a snowy massif such as the Himalaya or the Andes keeps its ridges
  and valleys.
  Near slopes steeper than 15 degrees that get no dots this way, because they
  face the light, get the far ground's land dots instead (`terrain_low` in half
  the braille cells, thinned like the slope dots). Flying low up Mt. Fuji's
  north slope, the slope rose steeper than the camera looked down, filled the
  view inside the near range, faced the light and went black. 15 degrees is
  how far the flight camera looks down; flat near ground stays blank.
  Big ridges, where the depth jumps by 15% over 16 dots or more, get a
  `terrain_ridge` outline. Colors come from the palette.
- **Quiet in cities.** The dots and outlines are kept by a factor from the relief
  in sight (highest minus lowest ground on the visible tiles), the camera's
  distance and how many ways (roads, rails, rivers) the visible tiles hold on
  average. Close up (camera under 6 km, where buildings stand) the dots start
  at 900 m of relief and are all there at 1800 m; from 20 km out, at 250 m and
  800 m. In countryside they start at 300 m and are all there at 600 m at any
  distance; this share fades out between 40 and 160 ways per tile, so a city
  keeps only the first rule. The factor drops whole braille cells in an ordered
  pattern; under 0.5 no ridge is outlined. Measured (relief, camera, ways per
  tile → factor): Kumano z14 in Kii (910 m, 5.4 km, 14) and Shingu z14 (670 m,
  5.4 km, 23) → 1, Hakone z14 (1100 m, 5.3 km, 30) → 1, Kobe z14 (800 m,
  5.3 km, 130) → 0.15, San Francisco z14 (270 m, 5.1 km, 355) and Shinjuku z14
  (70 m, 5.2 km, 364) → 0; Fuji, the Matterhorn and the Grand Canyon → 1.
- **Far terrain.** Past the near tiles the ground goes on to the sea's
  horizon at the eye's height (below), and at least 150 km from the
  camera for the mountains beyond it, terrain only: roads, buildings and
  labels keep their range and tile cap. A quadtree splits a tile while it
  is nearer than three of its
  widths or holds a near tile, so far tiles get coarser with distance (one
  zoom less each time the distance doubles, at most 8 below the near tiles,
  none below z3) and each draws at about the same size; at most 96 a frame,
  nearest first. Each is the same 32×32 grid read at its own zoom − 3, so a
  far tile needs few DEM tiles. It drops with the earth's curve (radius with
  refraction k = 0.13) from where the near ground ends, and hangs a one-cell
  skirt from its edges so the cracks toward finer or coarser neighbours stay
  shut. It hides what lies behind it like near terrain. Its dots keep 80% of
  the braille cells where it starts, fading to 25% at the horizon, whatever
  the city's quiet factor; its outline needs a 6% depth jump, measured
  upward against the slope of the ground below (on a plain near the horizon
  every row up is much farther), and must span 200 m of elevation, so a
  plain's or the sea's horizon and the cut edge (past 85% of the way) get
  none. Measured on thor (release, 200x60, turning at pitch 76):
  Tokyo z12 mean 7.3 → 8.5 ms, Zermatt z12 3.5 → 6.7 ms, central Tokyo z16
  4.3 → 8.7 ms (96 far tiles); a still view fetches 5–17 DEM tiles cold
  instead of 2–4, none warm.
- **Horizon and haze** (#523). Without them a near-horizontal view of the sea
  or a plain stopped at the near tiles and went blank, so water and flat land
  could not be told from the sky. Built after how web maps and game engines
  draw the far view (MapLibre and Mapbox fog, Cesium's fog, Godot's depth
  fog), cut down to what braille cells can show: which dots are on and one
  color per cell.
  - *Far ground*: the flat far terrain gets sparse dots of water (`water`) or
    land (`terrain_low`), read from vector tiles two zooms coarser than each
    far terrain tile, at most 24 a frame, asked for without holding up the
    frame (their arrival redraws). Land keeps half as many braille cells as
    water, so the sea reads stronger. Slope dots and ridges stay on top and
    hide what lies behind them. Where a tile's water is not in yet, its
    ground stays blank.
  - *Fog*: from where the near tiles end to the horizon, linear in inverse
    depth (it thickens fast past the seam, as the screen shows depth). Under
    it the far ground keeps from all its braille cells down to 30%, and
    every far color is mixed up to 70% toward `sky`. A smoothstep in metres
    (as in Godot) was tried first and barely showed before the far shore.
  - *Horizon*: the sea's horizon lies `sqrt(2·R·h)` away, `h` the camera's
    height over the sea and `R` the earth's radius bent by refraction, as for
    far terrain (k = 0.13); it ends the fog. The top of the ground in each
    column, where it is past 60% of that distance, gets a line colored by
    the water or land there, and one sparse
    row of `sky` dots above it. A two-band sky gradient was tried and read as
    a second stripe, so it was cut to one.
  - Distant buildings are not drawn as impostors from low-zoom tiles: those
    carry no building heights. The mid band draws the tall ones from z14
    tiles a little past the near ones.
  - *Out to the horizon* (#601). The far terrain stopped at 150 km, short
    of the sea's horizon from an eye over about 1.5 km. At pitch 78 and
    zoom 11 the ground's top lay 2–9 dots below the horizon (Kanto, the
    sea off Chiba, the Alps), and at zoom 10 no far terrain was drawn at
    all. It now reaches the sea's horizon from the eye's height (505 km
    from 17 km up at zoom 10): in those views and at zoom 12–13 the top
    of the ground lies within a cell of the horizon in every column.
    Below about 1.5 km nothing changes. Measured on thor (release,
    200x60, turning at pitch 78, mean ms, two runs, main → this): Kanto
    z11 10.4 / 9.5 → 12.1 / 10.6, Alps z11 8.8 / 6.3 → 7.7 / 7.5,
    Kanto z12.5 9.8 / 7.9 → 8.6 / 8.4, Fuji z13 9.8 / 6.1 → 6.4 / 6.4.
    A still view fetches up to 6 more DEM tiles and 15 more vector tiles
    cold (Kanto z10: 28 / 29 → 31 / 44); Kanto z12.5 none, Fuji z13 2
    DEM tiles.
  - The rows above the horizon are the sky ([Sky](#sky)). In the tps
    chase view over Shinjuku at 500 m the horizon lies on row 14 of 60,
    and the ground reaches it.
  - With terrain off none of this is drawn, like far terrain.
  - Measured on thor (release, 200x60, turning at pitch 78, mean / p95 ms,
    main → this): New York z15.9 7.6 / 10.6 → 8.3 / 12.5, Kobe z15
    12.7 / 17.9 → 10.3 / 12.2, Shinjuku z14 26.9 / 32.0 → 27.5 / 35.4,
    Fuji z13 8.6 / 9.3 → 9.0 / 10.5. A still view fetches 13–17 more vector
    tiles cold (z8–z12), none warm.
- **Far roads** (#523). Roads stopped where the buildings do, so a long
  arterial or an expressway ended in mid-air. Past that, motorways, trunk
  and primary roads (no ramps, no tunnels) carry on toward the horizon, read
  from the same low-zoom tiles as the far ground's water, so no tile is
  fetched for them. Those tiles carry motorway, trunk and primary from z8 and
  secondary from z9; minor roads, buildings and labels keep their range.
  - *Hand-off*: near and far tiles split the ground between them, so each
    road is drawn once. On a near tile the major roads go on to its edge
    (instead of stopping at their usual depth); on a far tile only the part
    of each road that lies on it is drawn, lifted by its terrain and
    dropped with the earth's curve like the ground, so it meets the near
    road at the tile's edge and hides behind far mountains.
  - *Fog*: one dot wide, paled toward `sky` like the far ground. Near the
    horizon the roads crowd into each row and pile up into level stripes,
    so they stop with the fog: trunk and primary at 0.3 of its thickness,
    motorways at 0.6, each thinning out over the last 30% of its reach.
    Ending them all at 0.8 drew a band of stripes along the horizon.
  - Lines on the terrain test their depth at the center of each dot, where
    the terrain's is taken. Taken where the line was sampled, a road
    running up the screen dropped out near the seam, half a row being a
    step in depth there.
  - With terrain off none of this is drawn, like the far ground.
  - Measured on thor (release, 200x60, turning, mean / p95 ms, main → this):
    Tokyo (Hatagaya) z14.5 24.3 / 30.9 → 25.0 / 33.2, Kanto z12.5
    7.2 / 8.8 → 8.2 / 9.8, Kobe z14 12.7 / 14.0 → 13.2 / 14.6, New York z15
    9.0 / 11.2 → 9.2 / 11.4, Fuji z13 8.8 / 9.7 → 9.2 / 10.1. Far tiles
    whose nearest point is past a road's end skip it. No more vector tiles
    are fetched, cold or warm.
- **Mid band** (#523). Past the near tiles secondary roads and buildings
  stopped at once. The far tiles that start within 1.6 near ranges of depth
  and are at most two zooms coarser than the near tiles are mid tiles: at
  most 24 a frame, nearest first, from the same quadtree walk, so they never
  overlap the near tiles or each other. The level of detail makes them z,
  z−1 and z−2 tiles there. Each reads its own
  vector tile, asked for without holding up the frame, and only when its
  ground, or a 650 m skyline on it, is in view at the relief its grid has
  (the walk allows for 4.5 km of relief, which would fetch tiles nothing on
  them can show).
  - *Roads*: on terrain, tertiary and secondary roads no longer stop at
    their depth (1.8 and 2.3 camera distances): from there they thin out
    and pale toward `sky` in a fog of their own, like the far roads, and
    stop at 0.3 (tertiary) and 0.45 (secondary) of its thickness. Looking
    along the ground tertiary roads are gone about where the near range
    ends (at 0.4 they piled up into stripes past it on the Kanto plain),
    and secondary ones reach on into the mid band. On a mid tile only the
    part of each road on it is drawn, as on far tiles; major roads come
    from the far roads.
  - *Buildings*: only from z14 mid tiles (coarser ones carry no heights),
    only those over 35 m (lower ones show no edge past the near range and
    would only hide the roads behind them), with edges and dither as half
    faded, paled toward `sky` by the fog, thinned out in a fixed scatter
    over the last half of their reach and gone at fog 0.4. At most 400 a
    frame; the measured views draw up to 92 (Shinjuku z15).
  - Labels stay on the near tiles.
  - Terrain governs it, like the far band: it lies on far terrain and fades
    with its fog; without terrain the ground ends where the near tiles do.
- **The near range's tail** (#523). Looking along the ground, a band
  in the middle of the screen still stayed empty: the near range's last
  45% or so (at pitch 78, from 1.4 to 2.57 camera distances), between
  where its streets end and the seam. Two things emptied it, both
  measured per screen row in New York (z15.5, heading 115) and
  Philadelphia (z16.7, heading 0) at 260x60:
  - Low buildings lose their edges at 1.5 camera distances, so past
    there they showed nothing, yet their faces still hid what lay
    behind them: 60–85% of the road dots in the band. A building past
    `FADE_FROM` that shows nothing is now left out, as the mid band
    leaves out its low ones.
  - The far ground's dots started at the seam, so the ground between
    the streets' end and the seam stayed blank. They now start where
    the streets end, unfogged until the seam. At the default pitch this
    dots the city ground past the streets too.
  - Measured on thor (release, 260x60, a full turn at pitch 78, mean /
    p95 ms averaged over four turns, main → this): New York z15.5
    13.7 / 19.2 → 12.6 / 17.7, z15 18.8 / 29.0 → 17.2 / 27.9,
    Philadelphia z16.7 8.5 / 11.2 → 7.2 / 8.5, z16 9.9 / 11.7 →
    8.9 / 10.8. Fewer buildings are drawn, so frames got faster.
- The camera turns around the elevation near the center averaged over about a
  tile (Gaussian), so a pan glides over bumps instead of bobbing.
- Tiles whose elevation is not in yet lie flat at that height until it arrives.
  DEM tiles are cached on disk under `terrarium/` inside the tile cache budget.
  The grids built from them are kept in memory up to 8 MiB, about 1500
  tiles, so a full turn builds each one once.

### Terrain data and attribution

Elevation is [AWS Terrain Tiles](https://registry.opendata.aws/terrain-tiles/),
made by Mapzen. While terrain is drawn, the attribution line adds
"Terrain © Mapzen, USGS and others" (the frame's `credits`, appended by the
`attribution` plugin). The sources it stands for, as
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

## Design

- 3D reads the OpenMapTiles schema only (`building` with `render_height` and
  `render_min_height`); the mapscii source was dropped first (#493).
- `Viewport` carries `view3d: Option<View3d>`. The engine stays stateless:
  everything a frame needs is in the viewport, and `MapFrame` carries the
  `View3d` it was drawn with, so the app and Lua know not to project markers
  onto it with the flat projection.
- Plugin marks are projected in the engine (`view3d/marks.rs`), not in the
  app: over a 3D frame `MapApi` sends points and labels with the polylines
  in `Overlays`, and the 3D view draws them after everything else. Lines
  are clipped at the near plane, the far end and the screen sides, then
  cut into pieces so they can follow the ground. The ground's height comes
  from the frame's `Relief` (below): the terrain's grids of the near
  tiles, relative to the pivot, flat where a grid has not arrived (like
  the ground drawn there) and everywhere with terrain off.
- The camera's state and easing live in `MapState`
  (`ttymap-engine/src/map/camera.rs`), and so do flights (`flight.rs`) and
  who drives the camera (`state.rs`); while it is easing or flying the app
  loop paints at the pacer's rate without waiting for an event.
- The renderer is `ttymap-engine/src/map/render/view3d/`, split by
  responsibility: scene extraction per tile (`scene.rs`), camera,
  projection and the tiles in sight (`camera.rs`), the dot layers and
  depth test (`layers.rs`), packing those dots into braille cells
  (`pack.rs`), faces, dither and colors (`look.rs`), dots on near low
  walls (`walls.rs`), the
  terrain mesh (`terrain.rs`), land cover (`cover.rs`), the earth's curve
  and fog (`fog.rs`), and a frame's stages: ground (`ground.rs`), roads
  (`roads.rs`), buildings (`buildings.rs`), labels (`labels.rs`) and
  plugin marks (`marks.rs`); `mod.rs` gathers the tiles band by band and
  runs the stages. A tile's elevation grid is read from the DEM in
  `map/terrain/grid.rs`, lowered under buildings in `map/terrain/bare.rs`. Each tile's
  geometry is extracted once into a scene; a frame projects the scenes
  through a perspective camera into a depth-tested face layer and a line
  layer, both at braille-dot resolution, ground first, then buildings far to
  near. No GPU or general 3D library: the terminal is the output, and the
  spike drew a frame in about 5 ms.
- 3D requests only the tiles in sight, at most 40 near and 24 mid vector
  tiles a frame (far terrain asks for DEM tiles, at most 96 grids, and the
  far ground for at most 24 low-zoom vector tiles), and never prefetches; tiles not loaded yet are missing until they arrive. The flat
  map is not slowed down by any of this.

## Screen and ground

Plugins hit-test their marks and read the ground under the mouse in both
views with one API (#494); the policy (what counts as a hit) stays in Lua.

- **The frame carries what it was drawn on.** Lua runs in the app, the
  terrain lives in the engine process, and the screen must be read
  against the frame on it, not the camera in flight. So a 3D `MapFrame`
  carries a `Relief` (`view3d/lens.rs`): its size in dots, where its near
  ground ends, the pivot, the terrain grids of its near tiles and those
  of the far tiles drawn past them. The same `Relief` holds up
  the plugin marks as they are drawn, so a mark is found exactly where
  it is drawn. A `Lens` built from the frame rebuilds its camera and
  maps both ways.
- **Ground to screen** (`project`): a point `alt` metres above the
  terrain goes where `point` draws it; nil behind the camera, past where
  the near ground ends (marks are not drawn there either) and off screen.
- **Screen to ground** (`cursor`, `unproject`): the ray through the
  cell's center is marched over the near ground in 256 steps of depth,
  then the first crossing is narrowed down by bisection, so a ridge hides
  the ground behind it. Buildings are left out: the ground under a roof
  is where a mark on it stands. Past where the near ground ends the ray
  goes on over the terrain as drawn there, out to the horizon: the near
  tiles that reach past it, then the far tiles, each at the zoom it is
  drawn at and dropped with the earth's curve, so the ground found is
  the mountain the user sees. Its steps grow with depth (1/64 of it,
  about a far grid cell), and it starts where the ray comes down to the
  highest ground in the frame. nil for the sky, where no far tile is
  drawn yet, and with terrain off past where the near ground ends. A
  cell's center maps back into the cell.
- **`project` stays near.** Marks are not drawn past where the near
  ground ends, so `project` still answers nil there: a cell `unproject`
  places on the far terrain projects back to nil, which tells a plugin
  that a mark there would not show.
- **Hidden marks** (`project` with `occlude`): the line from the eye
  to the point is sampled in 128 steps over the near grids; the point
  is hidden where the ground stands over 1 m above that line. Far
  terrain does not hide: a point `project` answers for is in the near
  range, and so is the line to it.
- **Elevation and the eye** (`elevation`, `eye`): read from the same
  `Relief` and rebuilt camera, so `eye().alt` includes the climb over a
  ridge (`Relief.lift`, #566) and nothing is sent or computed per frame
  for them.
- **Far grids go in whole metres**, as two bytes each: half the size of
  the drawn `f32` heights. Over the pipe the ground found moves under
  10 m in all but about 1% of cells; where a ray grazes a ridge it may
  pass it and meet the ground behind (12 of 8382 cells moved over
  100 m, Tokyo at zoom 17 looking west).
- **Cost**, measured on thor (release, 200x60, terrain on): screen to
  ground 2–6 µs a call over the near ground, as before; over the far
  terrain or the sky low over it up to 19 µs (the ray crosses up to
  150 km in those views), and 6 µs for sky the ray climbs into. Ground
  to screen under 0.1 µs. The far grids add up to 96 × 2.2 KB to a frame
  over the
  engine pipe: from Kawaguchiko toward Fuji (zoom 14) 216 → 369 KB,
  encode plus decode 0.15 → 0.27–0.30 ms; Tokyo at zoom 17, 85 → 284 KB,
  0.12 → 0.28–0.30 ms. The app hands the frame on by reference.

## Testing

- The `shinjuku-*` and `tokyo-*` golden frames are drawn with terrain off,
  so the 3D view without terrain is held to them; `tokyo-250-12` (toward
  the horizon) was drawn before far terrain and still matches. The
  `terrain-*` ones (#547) are drawn on synthetic hills with a far peak and
  cover the near, mid and far bands, the fog and the ridge outlines.
- Unit tests for the camera (projection of known points, near-plane clipping,
  heading and pitch clamping, the pitch conversion), the easing, scene
  extraction from a fixture tile, the depth test, the lens (screen to
  ground and back at several headings, pitches and zooms, on flat ground
  and over a ridge; a golden frame's marks found where they are drawn,
  flat and on terrain), and the terrain (Terrarium
  decoding, the grid, the bare ground under towers but not under a hill with
  houses or on bare-earth or building-free ground, neighbours' edges, the
  pivot, the quiet factor, the colors; far tiles by
  distance, the horizon, the earth's curve, the fade and the far outline; the
  sea's horizon from the camera's height, the fog, the far ground's water
  read from coarser tiles, its dots and the horizon line; the far roads'
  classes, their cut to each tile, fog and depth test; the mid tiles, what
  a tile shows at its relief, the mid roads' thinning), and plugin
  marks (projection, altitude, near-plane and side clipping, standing on
  the terrain).
- Golden 3D frames (`view3d/golden_tests.rs`) from fixture tiles, with and
  without plugin marks, among them
  an OpenFreeMap z14 tile of Shinjuku (attribution in
  `ttymap-engine/tests/fixtures/`), so a change in the look shows up in
  review. Regenerate with `UPDATE_GOLDEN=1`.
- The `sky-*` golden frames draw the sky at a fixed moment: over the
  synthetic hills at sunset in 24 bits with block elements in both
  styles, and over Tokyo by day in 256 colors without them. Unit tests
  cover the sun, the times, the colors and the one xterm color (the
  bright style's own four), when a minute changes the sky, a sky over a
  light background and none below the horizon, and the
  skyline's blocks (eighths, quadrants, roads and models keeping their
  dots).
- `ttymap snap --3d HEADING,PITCH` draws a 3D still for checks by hand and
  for docs; `--time` fixes the sky's moment.
