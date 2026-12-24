# 3D globe

How the 3D view draws the earth as a ball from far out, part of the
[3D renderer](3d-renderer.md). What it looks like to a user: [3D view](3d-view.md).

`view3d/globe.rs`. The flat ground, its tiles laid out round the map
center, bends away from a sphere seen from far enough out. High above
the sea, the earth is seen as a ball.

- An eye faces a point on the ground ahead; past half round the earth
  the shortest way back from there is not the way it came, so the
  ball's foot and facing are found from a step back along that way.
- Through a band of eye heights, 700 to 1500 km, the near ground ends at
  a depth that shrinks to nothing (`globe::near_end`). The ball draws
  everything past that depth, the seam. Fills are cut at the seam by
  depth and lines where they cross it, so a coast is drawn once. The mid
  and far bands are left out from the band's foot: their layout is the
  flat one.
- Tiles z3 to z7, split while wider than 90 dots on screen, at most 64.
  Coarser than z3, a ring round the far side turns inside out at the
  limb. The part of a ring the ball hides is pushed out to the limb, so
  a sea's fill closes there. A tile not yet in is drawn from a coarser
  one kept.
- Two points of the earth go round a whole circle on screen. Round the
  point right behind the ball from the eye, a hidden ring is pushed all
  round the limb. On a sphere larger than the earth, the point opposite
  where the ball touches lies all round the laid earth's edge. A sea
  that holds either point also takes that circle as a ring, filled
  even-odd. Without it, the sea's rings alone would fill the land.
- Each tile's points are kept as unit vectors from the earth's center,
  so a frame only turns them. Laying them on the sphere with
  trigonometry every frame took twice main's frame at 36000 km.
- An eye put with `eye = true` stands over the point the camera stands
  back to on flat ground. It faces along the great circle from there to
  the map center: north at the center is not north at the eye's foot.
- A camera circling a point bends its ground round its eye's foot. The
  sphere is made larger so the point stays in sight. Zoomed far out,
  the foot lies past the far side of the earth.
- Through the band that sphere comes to touch the point it circles and
  to take the earth's radius, as far as the point stays in sight
  (`Camera::bend`). The near ground and the ball share it, so they meet
  at the seam. On a sphere larger than the earth, the ball keeps the
  distances from where it touches.
- Past the band (zoom 3.5 to 1.5) a camera circling a point tips over
  to look straight down, so the whole earth stays in sight. It stands
  as far off at any latitude, so the ball keeps its size.
- The earth's disk is found per column of dots from the rays' quadratic
  with the sphere. The sky fills the rest, all of it as overhead when
  no row sees the horizon.
- Rivers but no roads: from these tiles, motorways alone fill Japan.
  The sea, near and on the ball, is a checkerboard of 4 dots in 8.
  Sparser, the shores of lakes and islands outweigh it and the land
  looks wetter than the sea.
  Rivers wait until the ball is 160 dots per earth radius on screen.
- North of the tiles (85.05°N) is sea, the Arctic Ocean. South of them
  is land, Antarctica: an ice color was tried, but the `bright` style's
  snow is the color of its water.
- Day and night (`sky::Daylight`): each cell is lit where the ray
  through its middle meets a sphere at sea level. That is the ball's,
  or short of the band one bent as the far ground is. The sun's height
  there darkens the cell's colors toward the night sky's. Terrain is
  left out. A cell a model shows in keeps its colors: the model is lit
  by the sun itself. In 256 colors each darkened color is looked up
  once and kept.
- Plugins' marks, lines and models, and the `Lens`, stand on the near
  ground short of the seam and on the ball past it, a model upright
  there. An eye places models from where it stands, in `f64`: near
  ones in ground metres round it, on the ball ones in space from it.
  Its metres from the map center far ahead, in `f32`, are too coarse
  for a model beside it. A line on the ball is laid
  in 0.1° steps. Names: the near ground's short of the seam, the ball's
  past it, placed together.
