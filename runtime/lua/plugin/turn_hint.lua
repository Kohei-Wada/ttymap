-- turn_hint — tell how to turn the camera the first time per run that
-- the map is drawn in 3D, then stop watching.

local handle
handle = ttymap.on_tick(function(frame)
    if frame:camera().mode ~= "3d" then return end
    handle:remove()
    ttymap.notify("Right-drag to turn the camera")
end)
