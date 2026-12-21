# 3D globe

How the 3D view draws the earth as a ball from far out, part of the
[3D renderer](3d-renderer.md). What it looks like to a user: [3D view](3d-view.md).

`view3d/globe.rs`. The flat ground, its tiles laid out round the map
center, bends away from a sphere seen from far enough out, so an eye
high above the sea sees the earth as a ball. Only an eye put with
`eye = true`: a camera circling a point bends its ground round its
eye's foot, which, zoomed far out, lies past the far side of the earth.

- Through a band of eye heights, 700 to 1500 km, the near ground ends at
  a depth that shrinks to nothing (`globe::near_end`), and the ball draws
  everything past that depth, the seam. Fills are cut at the seam by
  depth and lines where they cross it, so a coast is drawn once. The mid
  and far bands are left out from the band's foot: their layout is the
  flat one.
- Tiles z3 to z7, split while wider than 90 dots on screen, at most 64.
  Coarser than z3, a ring round the far side turns inside out at the
  limb. The part of a ring the ball hides is pushed out to the limb, so
  a sea's fill closes there. A tile not yet in is drawn from a coarser
  one kept.
- Each tile's points are kept as unit vectors from the earth's center,
  so a frame only turns them; laying them on the sphere with
  trigonometry every frame took twice main's frame at 36000 km.
- The eye stands over the point the camera stands back to on flat
  ground, facing along the great circle from there to the map center:
  north at the center is not north at the eye's foot.
- The earth's disk is found per column of dots from the rays' quadratic
  with the sphere; the sky fills the rest.
- North of the tiles (85.05°N) is sea, the Arctic Ocean. South of them
  is land, Antarctica: an ice color was tried, but the `bright` style's
  snow is the color of its water.
- Plugins' marks and lines, and the `Lens`, stand on the near ground
  short of the seam and on the ball past it; a line on the ball is laid
  in 0.1° steps. Names: the near ground's short of the seam, the ball's
  past it, placed together.
