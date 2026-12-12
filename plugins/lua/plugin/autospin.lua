-- autospin — globe rotation. Toggle via the palette and the camera
-- drifts eastward at a constant 9°/s (~40 s per revolution), looping
-- at the antimeridian. The demo that says "this is a globe" without saying
-- it.
--
-- Detection of manual input mirrors `ttymap.animation`'s approach:
-- after each jump we remember the lon we dispatched and compare it
-- against the live centre next tick. If they diverge beyond a small
-- tolerance, the user moved the map and we yield — pressing `h` /
-- `j` / `k` / `l` / mouse-drag stops the spin without an extra
-- keystroke. Zoom changes don't affect lon, so `+` / `-` keep
-- spinning.
--
-- Speed is wall-clock based, not per tick, so paint pacing doesn't
-- change it. `on_tick` carries no dt and the only wall clock Lua has
-- is `os.time()` (whole seconds; `os.clock` is CPU time), so we count
-- the ticks in each full second and advance SPEED / rate per tick.
-- A gap of more than a second (pause, stall) keeps the last rate and
-- the camera just resumes, so it never jumps to catch up.

local SPEED_DEG_PER_SEC  = 9
local ASSUMED_RATE_HZ    = 60    -- paint pacing cap; used until measured
local MIN_RATE_HZ        = 5     -- caps a step at SPEED / MIN_RATE_HZ
local TOL_LON            = 0.001 -- looser than the tolerance in animation.lua
                                 -- (which guards two-axis float drift); we
                                 -- only watch lon, so we can be strict.

local state = {
    active       = false,
    tick_handle  = nil,
    expected_lon = nil,   -- last lon we dispatched; manual-pan detector
    sec          = nil,   -- os.time() second being counted
    sec_full     = false, -- true once `sec` began at a second boundary
    ticks        = 0,     -- ticks seen in `sec`
    rate         = ASSUMED_RATE_HZ,
}

local function step_deg()
    local now = os.time()
    if now ~= state.sec then
        if state.sec_full and now - state.sec == 1 then
            state.rate = state.ticks
        end
        state.sec_full = state.sec ~= nil
        state.sec = now
        state.ticks = 0
    end
    state.ticks = state.ticks + 1
    return SPEED_DEG_PER_SEC / math.max(state.rate, MIN_RATE_HZ)
end

local function stop(reason)
    state.active = false
    state.expected_lon = nil
    if state.tick_handle then
        state.tick_handle:remove()
        state.tick_handle = nil
    end
    ttymap.notify("Autospin: " .. (reason or "off"))
end

local function start()
    state.active = true
    state.expected_lon = nil
    state.sec = nil
    state.sec_full = false
    state.ticks = 0
    state.tick_handle = ttymap.api.frame.on_tick(function(_map)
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
        if state.expected_lon
            and math.abs(lon - state.expected_lon) > TOL_LON then
            stop("yielded to manual pan")
            return
        end
        local new_lon = lon + step_deg()
        if new_lon > 180 then new_lon = new_lon - 360 end
        ttymap.map:jump(new_lon, lat)
        state.expected_lon = new_lon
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
