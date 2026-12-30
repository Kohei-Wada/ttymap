# Asking about the world

`ttymap.world` answers from the ground, buildings, trees, bridge decks, tunnels,
water, waterways and place names the latest frame loaded, at any time: in a tick, a key, a timer or a
[control socket](plugin-host.md#the-control-socket) handler. Part of
[Writing plugins](plugin-api.md).

```lua
local m = ttymap.world.elevation(lon, lat)  -- metres above sea level, or nil
local top = ttymap.world.roof(lon, lat)     -- metres above sea, false, or nil
local on = ttymap.world.deck(lon, lat, alt) -- metres above sea, false, or nil
local floor = ttymap.world.tunnel(lon, lat, alt) -- metres above sea, false, or nil
local wet = ttymap.world.water(lon, lat)     -- true, false, or nil
local width, surface, bearing = ttymap.world.waterway(lon, lat) -- or false, or nil
local d, top, facing = ttymap.world.wall(lon, lat, alt, heading, distance, { width = 30 })
local name = ttymap.world.place(lon, lat)   -- "Nishi-Shinjuku, Shinjuku", or nil
```

## What is loaded

The answers come from the frame on screen, and only from what it
loaded, about its view; the next frame replaces it. So nil means not
loaded, not nothing there:

- Before the first frame, every answer is nil.
- The flat map loads no terrain and no buildings: `elevation`, `roof`
  and `wall` are nil on it. `water` and `place` answer on both.
- Past what the 3D frame drew, and before a tile is in, they are nil too.

The per-frame `frame:elevation`, `frame:roof`, `frame:wall` and
`frame:place` ask the same of their own frame (decks have no `frame:` form): in a tick, the same
answers. `frame:place()` without a point asks at the frame's center.

## The ground

`elevation` reads the terrain the frame was drawn on: the near tiles'
DEM, or past them the far terrain's as drawn, coarser the smaller it
shows, in whole metres. It returns nil
on the flat map, with terrain off, before that place's DEM tile has
loaded, and anywhere the frame has no terrain (far off screen).

## Buildings

The buildings of a 3D frame, to fly round or stand on. Both read the
buildings of the near tiles the frame was drawn with, each
solid from the ground up to its roof as drawn, standing on the same
ground; a courtyard is open. `roof` is the top of the highest building
drawn over the point, `false` over open ground, nil where the frame has
no buildings: the flat map, a tile not in yet, past the near tiles.

`wall` follows a level path from the point at `alt` metres above sea,
`distance` metres along `heading` (degrees clockwise from north), as a
disc `width` metres across (default 0): only buildings whose roof stands
above `alt` count.

A deck counts where its slab reaches `alt` (see below). A building a
deck runs through, a bridge's tower or anchorage, does not count on the
deck, up to 5 m over it. [Trees](#trees) count too.

It returns the metres along the path to where the
disc first touches one (0 when it starts in it or on it), that
building's or tree's top in metres above sea, and the bearing its wall
faces, outward; `false` when the path is clear as far as buildings are loaded,
nil where none are loaded at its start.

They answer synchronously, so they lag the latest camera by the frames
in flight; they cost nothing until called.

## Trees

`wall` meets the trees the frame drew: those near its eye, thinning out
from 150 m to 400 m from it, and none on ground without terrain. Up to
5 m over the ground, a tree's own or that under the path, only its trunk
counts, 0.6 m across, so a car or a walker passes between the trees of a
wood. Higher up its cone counts as drawn, and over its top nothing.

A tree the disc starts in counts only on the way further in: things get
out of it any other way. With `trees = false`, `wall` leaves the trees
out, as for a camera, which would jump about in a wood.

`roof` knows no trees: what comes straight down on a treetop sinks into
it, and leaves it outward, up or down.

## Bridge decks

Bridges and viaducts stand in the air, at the height the
[3D view](3d-view.md) draws them: things pass over and under them. Each
deck is a slab 2 m deep under its top, as wide as its road is drawn,
coming down or up its ramps to the ground or the road it meets with no
step. A railway, drawn as a line, has no deck.

A ramp that ends on another raised road's line, where the tile drops
that road's vertex, joins it there; one that passes under a road does
not. Where a ramp runs less than 4.5 m under the road it joins, that
road's deck over it does not count: neither `deck` nor `wall` answers
it there.

`deck` gives the top of the highest deck drawn over the point that
stands no higher than `alt` metres above sea (any height without it),
`false` where there is none, nil where the frame has no buildings, as
`roof`.

Several decks may cross at a point: asked from just above where it
stands, a car or an aircraft gets the deck under it and not one
overhead. A model, or a mark with `sea = true`, stands on a deck at
`alt` its top.

## Tunnels

A road tunnel is a bore as wide as its road is drawn and 5 m high.
Its floor runs straight from the ground at one mouth to the ground at
the other, followed across the tiles loaded; level from the one mouth
loaded, if only one is.

Where the ground over it is low, the floor sinks to
keep its roof at least 1 m under the ground from 100 m in, less nearer
a mouth, so a street over a city tunnel stays out of it.

`tunnel` gives the floor of the bore at the point that holds `alt`,
between its floor and its roof, `false` where none does, nil where the
frame has no buildings, as `roof`. Something on the ground at a mouth
is at the floor there, so a car drives in; over the hill or the street
above, `alt` is over the roof, and it is `false`.

`wall` from a point in a bore at `alt` meets only the bore's sides, not
buildings over it, and nothing where the path goes out by a mouth; `top`
is the roof.

## Water

`water` tells whether the map's water covers the point: sea, a lake, a
river drawn as an area. It reads the same tiles as `place`, the finest
one the point falls on, in cells about 40 m across at street zooms and
coarser on coarser tiles: true over water, false over land, nil where
no tile is loaded.

## Waterways

A river, canal or stream mapped as a line is drawn in 3D as a band of
water, as wide as its class is guessed: a river 20 m, a canal 12 m, a
stream 4 m. A ditch, a drain and a waterway in a culvert count as none.

`waterway` answers for that band, exactly, not in cells: its width in
metres, the metres above sea of its surface at the point, and the
bearing its line runs, downstream as mapped.

The band lies level across with its middle line and follows the ground
under it down a valley. Where a line runs into a water area, the band is
not drawn, but `waterway` still answers along all of the line, so the
two answers meet with no gap.

It returns `false` where no band covers the point, nil where the frame
has no buildings, as `roof`. Where bands meet, it answers for the one
whose middle line is nearest.

## The place's name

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
