-- ttymap.animation — camera flights for plugins.
--
--   local anim = require "ttymap.animation"
--   anim.fly_to{ lon = lon, lat = lat }                 -- pan, default duration
--   anim.fly_to{ lon = lon, lat = lat, zoom = 12 }      -- with zoom change
--   anim.fly_to({ lon = lon, lat = lat }, { duration = 1 })  -- seconds
--   anim.fly_to(target, {
--       on_done   = function() ... end,                 -- it arrived
--       on_cancel = function() ... end,                 -- it didn't
--   })
--
-- `fly_to` is `ttymap.map:fly`: the host flies the camera. The target
-- has the shape of `ttymap.map:camera()`; omitted fields keep their
-- value, so a camera table read earlier flies back to it. The path
-- zooms out on the way and back in, the farther the higher, so a long
-- flight crosses continents at a low zoom and a short hop barely
-- leaves its zoom. Without `duration` the flight takes longer the
-- farther it goes, from half a second to six. `heading` glides too,
-- the short way round, and in 3D `pitch`. `turn` instead turns by
-- that many degrees clockwise, any amount: `turn = 360` makes a full
-- turn. A `mode` other than the current one switches 2D / 3D at the
-- start (that switch eases on its own, toward the target's heading
-- and pitch).
--
-- One flight flies at a time: a new one, or a follower
-- (`ttymap.map:follow`), takes over and the old one's `on_cancel` runs.
-- So does any other move of an axis the flight drives: the centre and
-- zoom, and the heading or pitch when it glides them. A pan or a zoom
-- by hand cancels it; turning the map during a flight that doesn't
-- turn just turns it.

local M = {}

function M.fly_to(target, opts)
    ttymap.map:fly(target, opts)
end

return M
