-- autospin — globe rotation. Toggle via the palette and the camera
-- drifts eastward at a constant 9°/s (~40 s per revolution), looping
-- at the antimeridian. The demo that says "this is a globe" without saying
-- it.
--
-- Detection of manual input mirrors `ttymap.animation`'s approach:
-- after each jump we remember the centre we dispatched and compare it
-- against the live centre next tick. If they diverge, the user moved
-- the map and we yield — pressing `h` / `j` / `k` / `l` / mouse-drag
-- stops the spin without an extra keystroke. Zoom, turn and tilt
-- don't move the centre, so they keep spinning.
--
-- Speed is wall-clock based: each tick advances SPEED * dt, so paint
-- pacing doesn't change it. dt is capped so a stall (suspend, slow
-- frame) resumes the spin instead of jumping to catch up.

local SPEED_DEG_PER_SEC  = 9
local MAX_DT             = 0.2   -- seconds; caps one step at SPEED * MAX_DT
local TOL                = 1e-9  -- the host keeps a jumped-to centre exactly;
                                 -- a pan at street zoom moves it ~1e-4.

local state = {
    active       = false,
    tick_handle  = nil,
    expected     = nil,   -- last centre we dispatched; manual-pan detector
}

local function stop(reason)
    state.active = false
    state.expected = nil
    if state.tick_handle then
        state.tick_handle:remove()
        state.tick_handle = nil
    end
    ttymap.notify("Autospin: " .. (reason or "off"))
end

local function start()
    state.active = true
    state.expected = nil
    state.tick_handle = ttymap.api.frame.on_tick(function(_map, dt)
        if not state.active then return end
        -- IMPORTANT: read via the global `ttymap.map:camera()`, not the
        -- per-frame `map:camera()`. The per-frame value comes from the
        -- MapFrame currently being painted, which lags behind the most
        -- recent `:jump` by however long the render queue is — so our
        -- own jumps would trip the detector on the next tick. The
        -- global cell is updated synchronously on dispatch, matching
        -- the pattern in `ttymap.animation`.
        local cam = ttymap.map:camera()
        local lon, lat = cam.lon, cam.lat
        local want = state.expected
        if want and (math.abs(lon - want.lon) > TOL or math.abs(lat - want.lat) > TOL) then
            stop("yielded to manual pan")
            return
        end
        local new_lon = lon + SPEED_DEG_PER_SEC * math.min(dt, MAX_DT)
        if new_lon > 180 then new_lon = new_lon - 360 end
        ttymap.map:jump(new_lon, lat)
        state.expected = { lon = new_lon, lat = lat }
    end)
    ttymap.notify("Autospin: on")
end

local function toggle()
    if state.active then stop() else start() end
end

ttymap.register_palette_command({
    label = "Toggle autospin",
    invoke = toggle,
})
