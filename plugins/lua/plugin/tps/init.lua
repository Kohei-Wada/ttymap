-- tps — fly a plane over the 3D map, with the camera chasing it from
-- behind and above.
--
-- `f` (or "Toggle flight" in the palette) starts a flight where the map
-- is centred, 500 m over the ground, in 3D; "Toggle fighter flight" does
-- the same in a fighter, and either switches the plane in flight. "Haneda
-- approach demo" replays an approach into Haneda RWY 34L instead. While
-- one runs, the map's own keys fly the plane (see `controls`) and `f`
-- stops it. Keys the flight does not take, such as `0`, `n` or `3`, move
-- the map, which hands the camera back and stops the flight. The wheel
-- moves the camera as the zoom keys do, and a drag or the map's turn and
-- pitch keys look around the plane.

local flight = require("plugin.tps.flight")
local models = require("plugin.tps.models")
local approach = require("plugin.tps.approach")

-- Degrees the camera looks down at the plane.
local LOOK_DOWN = 15
-- Seconds the camera takes to swing behind the plane after a turn.
local SWING = 0.5
local START_AGL = 500
-- Seconds after the start in which finer terrain, loading in, moves the
-- plane with the ground it shows; climbing or descending ends it.
local SETTLE = 10
-- Below this many dots across, the plane draws in five strokes.
local FAR_DOTS = 14

-- Cells the chase camera keeps between the plane and the map's edges.
local MARGIN = 3
-- Seconds without a wheel notch that end a swipe; a swipe steps the camera once.
local WHEEL_GAP = 0.25
-- Seconds after the last drag before the look swings back behind the plane.
local LOOK_HOLD = 2
-- The map's turn and pitch keys swing the look round the plane and up or
-- down: `rate` degrees a second while held, LOOK_STEP degrees a press,
-- over the first LOOK_TAP seconds of a hold or eased over LOOK_EASE where
-- no releases come.
local LOOK_STEP, LOOK_TAP, LOOK_EASE = 5, 0.2, 0.1
local LOOK = { turn = { rate = 90 }, tilt = { rate = 50 } }
-- The map's pitch range: the chase camera looks 12 to 80 degrees down.
local function clamp_tilt(t) return math.max(LOOK_DOWN - 80, math.min(LOOK_DOWN - 12, t)) end

local function corners(segments)
    local pts = {}
    for _, s in ipairs(segments) do
        pts[#pts + 1] = { s[1], s[2], s[3] }
        pts[#pts + 1] = { s[4], s[5], s[6] }
    end
    return pts
end

-- Each plane's flight model, drawings, and camera: the metres from the
-- camera to the plane, stepped by the zoom keys (zooming in past the
-- nearest enters the cockpit; the second is where it starts), and where
-- the eye sits in the cockpit, metres ahead of and above the origin.
local PLANES = {
    airliner = {
        flight = flight.AIRLINER, span = models.SPAN.airliner,
        near = models.airliner(), far = models.airliner_far(),
        chase = { 60, 120, 250, 500, 1000 }, nose = { 19, 2 },
    },
    fighter = {
        flight = flight.FIGHTER, span = models.SPAN.fighter,
        near = models.fighter(), far = models.fighter_far(),
        chase = { 30, 60, 120, 250, 500 }, nose = { 8, 1.5 },
    },
}
for _, plane in pairs(PLANES) do plane.corners = corners(plane.near) end

-- Let go of the plane's height, and come back within the map's zoom range.
local RELEASE = { alt = false, zoom = 16 }

local state = nil
local keys = {}

local function unbind()
    for _, k in ipairs(keys) do k:remove() end
    keys = {}
end

-- `yielded` when another camera move ended the flight: the follower's
-- release has already set the camera, before that move.
local function stop(reason, yielded)
    if not state then return end
    local s = state
    state = nil
    unbind()
    s.tick:remove()
    if s.model then s.model:remove() end
    if s.follower:active() then s.follower:stop() end
    if not yielded then ttymap.map.set_camera(RELEASE) end
    ttymap.notify("Flight: " .. (reason or "off"))
end

local function pose(s)
    if s.demo then return approach.at(s.t) end
    local p = s.plane
    return { lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.bank }
end

local function shape_for(frame, plane, eye_m)
    local eye = frame:eye()
    if not eye then return "near" end
    local f = frame:area_width() / (2 * math.tan(math.rad(eye.fov / 2)))
    return plane.span * f / eye_m * 2 < FAR_DOTS and "far" or "near"
end

local function place(s, frame, p)
    if s.cockpit then
        if s.model then s.model:remove(); s.model = nil end
        return
    end
    local want = shape_for(frame, s.kind, s.kind.chase[s.chase])
    if s.model and want ~= s.shape then
        s.model:remove()
        s.model = nil
    end
    if not s.model then
        s.shape = want
        s.model = ttymap.map.add_model({
            segments = s.kind[want], color = "accent_alt", sea = true,
            lon = p.lon, lat = p.lat, alt = p.alt,
            heading = p.heading, pitch = p.pitch, roll = p.roll,
        })
    else
        s.model:set({ lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.roll })
    end
end

-- The 3D camera looks down at a point it circles. In the cockpit that
-- point lies `AHEAD` m along the heading, low enough that the eye stands
-- at the nose.
local AHEAD = 200

local function cockpit(s, frame, p)
    local eye = frame:eye()
    if not eye then return end
    local look = math.max(eye.min_look_down, eye.min_look_down - p.pitch - s.tilt)
    local heading = p.heading + s.turn
    local nose = s.kind.nose
    local lon, lat = flight.move(p.lon, p.lat, p.heading, nose[1])
    lon, lat = flight.move(lon, lat, heading, AHEAD * math.cos(math.rad(look)))
    s.cam_heading = p.heading
    s.follower:set({
        lon = lon, lat = lat, alt = p.alt + nose[2] - AHEAD * math.sin(math.rad(look)), sea = true,
        heading = heading, pitch = 90 - look,
        distance = AHEAD,
        mode = "3d",
    })
end

-- Metres above the plane's origin for the chase camera to aim at, nearest
-- 0 that keeps the turned plane `MARGIN` cells inside the map's top and
-- bottom (half way between when it cannot), `dist` m from the camera.
local function aim(frame, s, p, dist, heading, look_down)
    local eye = frame:eye()
    if not eye then return 0 end
    local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
    local rows = 4 * frame:area_height()
    local below = rows * (1 - eye.row) - 4 * MARGIN
    local above = rows * eye.row - 4 * MARGIN
    local sl, cl = math.sin(math.rad(look_down)), math.cos(math.rad(look_down))
    local sr, cr = math.sin(math.rad(p.roll)), math.cos(math.rad(p.roll))
    local sp, cp = math.sin(math.rad(p.pitch)), math.cos(math.rad(p.pitch))
    local d = math.rad(p.heading - heading)
    local sd, cd = math.sin(d), math.cos(d)
    local lo, hi = -math.huge, math.huge
    for _, c in ipairs(s.kind.corners) do
        local x = c[1] * cr + c[3] * sr
        local z = -c[1] * sr + c[3] * cr
        local y = c[2] * cp - z * sp
        z = c[2] * sp + z * cp
        y = -x * sd + y * cd
        -- The heights over the aim at which this point meets the bottom and top edges.
        local bottom = (-below * (dist + y * cl) - y * sl * f) / (cl * f - below * sl)
        local top = (above * (dist + y * cl) - y * sl * f) / (cl * f + above * sl)
        lo, hi = math.max(lo, z - top), math.min(hi, z - bottom)
    end
    if lo > hi then return (lo + hi) / 2 end
    return math.max(lo, math.min(0, hi))
end

local function chase(s, frame, p, dt)
    if s.cockpit then return cockpit(s, frame, p) end
    if not s.cam_heading then s.cam_heading = p.heading end
    local k = 1 - math.exp(-math.min(dt, 0.2) / SWING)
    local d = (p.heading - s.cam_heading + 180) % 360 - 180
    s.cam_heading = (s.cam_heading + d * k) % 360
    local dist = s.kind.chase[s.chase]
    local heading = (s.cam_heading + s.turn) % 360
    local look_down = LOOK_DOWN - s.tilt
    s.follower:set({
        lon = p.lon, lat = p.lat, alt = p.alt + aim(frame, s, p, dist, heading, look_down), sea = true,
        heading = heading, pitch = 90 - look_down,
        distance = dist,
        mode = "3d",
    })
end

local function hud(s, frame, p, ground)
    local line
    local view = s.cockpit and "cockpit" or string.format("cam %d m", s.kind.chase[s.chase])
    if s.demo then
        line = string.format("Haneda 34L  alt %4.0f m  hdg %03.0f  %s", p.alt, p.heading, view)
    else
        local agl = ground and string.format(" (%4.0f over ground)", p.alt - ground) or ""
        line = string.format("%3.0f km/h  alt %4.0f m%s  hdg %03.0f  %s",
            s.plane.speed * 3.6, p.alt, agl, p.heading, view)
    end
    frame:text_anchored("bottom-left", 1, line, "accent")
end

-- A look key of `axis` and `sign` (+1 right, up) went down where releases come.
local function look_down(l, sign)
    if l.down[sign] then return end
    l.down[sign] = true
    l.sign, l.age = sign, 0
end

-- The other key takes over if it is down; a tap finishes its step.
local function look_up(l, sign)
    if not l.down[sign] then return end
    l.down[sign] = nil
    if l.down[-sign] then l.sign, l.age = -sign, LOOK_TAP end
end

-- Degrees `l` moves the look in `dt` seconds.
local function looked(l, rate, dt)
    local by = 0
    if l.sign ~= 0 then
        local before = l.age
        l.age = l.age + dt
        local slow = math.max(0, math.min(l.age, LOOK_TAP) - before)
        local fast = next(l.down) and math.max(0, l.age - math.max(before, LOOK_TAP)) or 0
        by = l.sign * (slow * LOOK_STEP / LOOK_TAP + fast * rate)
        if l.age >= LOOK_TAP and not next(l.down) then l.sign = 0 end
    end
    if l.queued ~= 0 then
        local q = l.queued * (1 - math.exp(-math.min(dt, 0.2) / LOOK_EASE))
        if math.abs(l.queued - q) < 0.05 then q = l.queued end
        l.queued = l.queued - q
        by = by + q
    end
    return by
end

local function look(s, dt)
    local looking = false
    for axis, spec in pairs(LOOK) do
        local l = s.look[axis]
        local by = looked(l, spec.rate, dt)
        if by ~= 0 or next(l.down) then
            looking = true
            if axis == "turn" then
                s.turn = (s.turn + by + 180) % 360 - 180
            else
                s.tilt = clamp_tilt(s.tilt + by)
            end
        end
    end
    if looking then s.dragged = s.clock end
end

local function tick(frame, dt)
    local s = state
    if not s then return end
    local cam = frame:camera()
    if not s.demo and not s.plane then
        -- Wait for the 3D frame to know the ground here, a few seconds at most.
        s.wait = s.wait + dt
        local ground = cam.mode == "3d" and frame:elevation(s.lon, s.lat)
        if not ground and s.wait < 3 then
            s.follower:set({ lon = s.lon, lat = s.lat, mode = "3d" })
            return
        end
        s.ground = ground or 0
        s.plane = flight.new(s.kind.flight, s.lon, s.lat, s.ground + START_AGL, s.heading)
        s.settle = SETTLE
    end
    if s.demo then
        s.t = s.t + dt
        if s.t >= approach.DURATION then
            stop("landed")
            return
        end
    else
        if s.settle > 0 then
            -- Read where the last ground was read: a change there is finer terrain, not a slope.
            local finer = frame:elevation(s.lon, s.lat)
            if finer then s.plane.alt = s.plane.alt + finer - s.ground end
            s.settle = s.settle - dt
        end
        s.lon, s.lat = s.plane.lon, s.plane.lat
        local ground = frame:elevation(s.lon, s.lat)
        if ground then s.ground = ground end
        if flight.step(s.plane, dt, s.ground) and not s.warned then
            s.warned = true
            ttymap.notify("Flight: terrain, pull up")
        elseif s.plane.alt > s.ground + 3 * flight.CLEARANCE then
            s.warned = false
        end
    end
    s.clock = s.clock + dt
    look(s, dt)
    if s.clock - s.dragged > LOOK_HOLD then
        local k = math.exp(-math.min(dt, 0.2) / SWING)
        s.turn, s.tilt = s.turn * k, s.tilt * k
    end
    local p = pose(s)
    place(s, frame, p)
    chase(s, frame, p, dt)
    hud(s, frame, p, not s.demo and s.ground or nil)
end

local function bind(id, key, label, fn, on_release)
    keys[#keys + 1] = ttymap.register_keybind({
        id = id, key = key, label = label, invoke = fn, on_release = on_release,
    })
end

-- The keys of these built-in map actions, by action.
local function map_keys()
    local by_id = {}
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.builtin then by_id[row.id] = row.keys end
    end
    return by_id
end

-- The camera ladder: 0 is the cockpit, 1.. the chase distances.
local function step_camera(s, by)
    local at = math.max(0, math.min(#s.kind.chase, (s.cockpit and 0 or s.chase) + by))
    if (at == 0) ~= s.cockpit then s.cam_heading = nil end
    s.cockpit = at == 0
    if at > 0 then s.chase = at end
end

local function controls(s)
    local from_map = map_keys()
    local function take(id, label, actions, fn, on_release)
        local list = {}
        for _, action in ipairs(actions) do
            for _, key in ipairs(from_map[action] or {}) do list[#list + 1] = key end
        end
        if #list > 0 then bind(id, list, label, fn, on_release) end
    end
    local function press(what, sign)
        return function()
            if not s.plane then return end
            if what == "climb" then s.settle = 0 end
            flight.press(s.plane, what, sign)
            if ttymap.keymap.releases() then flight.hold(s.plane, what, sign, true) end
        end
    end
    local function let_go(what, sign)
        return function()
            if s.plane then flight.hold(s.plane, what, sign, false) end
        end
    end
    local function steer(id, label, actions, what, sign)
        take(id, label, actions, press(what, sign), let_go(what, sign))
    end
    local function look_key(id, label, actions, axis, sign)
        local l = s.look[axis]
        take(id, label, actions, function()
            if ttymap.keymap.releases() then
                look_down(l, sign)
            else
                l.queued = l.queued + sign * LOOK_STEP
            end
        end, function() look_up(l, sign) end)
    end
    look_key("tps_look_left", "Flight: look left", { "rotate_left" }, "turn", -1)
    look_key("tps_look_right", "Flight: look right", { "rotate_right" }, "turn", 1)
    look_key("tps_look_up", "Flight: look up", { "pitch_up" }, "tilt", 1)
    look_key("tps_look_down", "Flight: look down", { "pitch_down" }, "tilt", -1)
    if not s.demo then
        steer("tps_left", "Flight: turn left", { "pan_left" }, "turn", -1)
        steer("tps_right", "Flight: turn right", { "pan_right" }, "turn", 1)
        bind("tps_climb", { "K" }, "Flight: nose up", press("climb", 1), let_go("climb", 1))
        bind("tps_descend", { "J" }, "Flight: nose down", press("climb", -1), let_go("climb", -1))
        take("tps_faster", "Flight: speed up", { "pan_up" }, press("throttle", 1))
        take("tps_slower", "Flight: slow down", { "pan_down" }, press("throttle", -1))
    end
    take("tps_closer", "Flight: camera closer, then cockpit", { "zoom_in" }, function() step_camera(s, -1) end)
    take("tps_farther", "Flight: camera farther", { "zoom_out" }, function() step_camera(s, 1) end)
end

-- The wheel steps the camera ladder once a swipe; a drag looks around.
local function mouse(s, m)
    if m.wheel then
        if s.clock - s.wheeled > WHEEL_GAP then step_camera(s, -m.wheel) end
        s.wheeled = s.clock
        return
    end
    s.dragged = s.clock
    s.turn = (s.turn + m.turn + 180) % 360 - 180
    s.tilt = clamp_tilt(s.tilt + m.tilt)
end

-- Fly the plane named `kind`, or replay the approach with `demo`.
local function start(kind, demo)
    if state then stop() end
    local cam = ttymap.map.camera()
    local s = {
        kind = PLANES[kind], demo = demo, t = 0, wait = 0, chase = 2, cockpit = false,
        lon = cam.lon, lat = cam.lat, heading = cam.heading,
        clock = 0, turn = 0, tilt = 0, dragged = -math.huge, wheeled = -math.huge,
        look = {},
    }
    s.follower = ttymap.map.follow({
        on_cancel = function() stop("yielded to the map", true) end,
        on_mouse = function(m) mouse(s, m) end,
        release = RELEASE,
    })
    for axis in pairs(LOOK) do s.look[axis] = { sign = 0, age = 0, down = {}, queued = 0 } end
    state = s
    s.tick = ttymap.on_tick(tick)
    controls(s)
    if demo then
        ttymap.notify("Flight: Haneda 34L approach (zoom keys move the camera, < > ( ) look, f stop)")
    else
        ttymap.notify("Flight: the map's keys fly and look around, K J nose (? lists them), f stop")
    end
end

-- Fly on as `kind` from where the plane is.
local function switch(kind)
    local s = state
    s.kind = PLANES[kind]
    s.chase = 2
    if s.plane then flight.switch(s.plane, s.kind.flight) end
    if s.model then s.model:remove(); s.model = nil end
    ttymap.notify("Flight: " .. kind)
end

-- The palette: stop the plane named `kind` if it flies, switch to it if
-- the other one flies, or start it.
local function choose(kind)
    if state and not state.demo and state.kind ~= PLANES[kind] then
        switch(kind)
    elseif state then
        stop()
    else
        start(kind)
    end
end

ttymap.register_keybind({
    id = "tps",
    key = "f",
    label = "Toggle flight",
    invoke = function()
        if state then stop() else start("airliner") end
    end,
})

ttymap.register_palette_command({
    label = "Toggle flight",
    invoke = function() choose("airliner") end,
})

ttymap.register_palette_command({
    label = "Toggle fighter flight",
    invoke = function() choose("fighter") end,
})

ttymap.register_palette_command({
    label = "Haneda approach demo",
    invoke = function() start("airliner", true) end,
})
