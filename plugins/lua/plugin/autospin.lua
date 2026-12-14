-- autospin — globe rotation. Toggle via the palette and the camera
-- drifts eastward at a constant 9°/s (~40 s per revolution), looping
-- at the antimeridian. The demo that says "this is a globe" without saying
-- it.
--
-- It moves the centre as a follower (`ttymap.map:follow`), so the host
-- ends it when anything else moves the centre: `h` / `j` / `k` / `l`, a
-- mouse drag, a flight. It then yields without an extra keystroke.
-- Zoom, turn and tilt don't move the centre, so they keep spinning.
--
-- Speed is wall-clock based: each tick advances SPEED * dt, so paint
-- pacing doesn't change it. dt is capped so a stall (suspend, slow
-- frame) resumes the spin instead of jumping to catch up.

local SPEED_DEG_PER_SEC  = 9
local MAX_DT             = 0.2   -- seconds; caps one step at SPEED * MAX_DT

local state = {
    follower    = nil,
    tick_handle = nil,
}

local function stop(reason)
    if state.tick_handle then
        state.tick_handle:remove()
        state.tick_handle = nil
    end
    if state.follower then
        state.follower:stop()
        state.follower = nil
    end
    ttymap.notify("Autospin: " .. (reason or "off"))
end

local function start()
    state.follower = ttymap.map:follow({
        on_cancel = function() stop("yielded to manual pan") end,
    })
    state.tick_handle = ttymap.api.frame.on_tick(function(_map, dt)
        local cam = ttymap.map:camera()
        local lon = cam.lon + SPEED_DEG_PER_SEC * math.min(dt, MAX_DT)
        if lon > 180 then lon = lon - 360 end
        state.follower:set({ lon = lon, lat = cam.lat })
    end)
    ttymap.notify("Autospin: on")
end

local function toggle()
    if state.follower then stop() else start() end
end

ttymap.register_palette_command({
    label = "Toggle autospin",
    invoke = toggle,
})
