-- tps — fly a plane over the 3D map, with the camera chasing it from
-- behind and above.
--
-- `f` (or "Toggle flight" in the palette) starts a flight where the map
-- is centred, 500 m over the ground, in 3D; "Toggle fighter flight" does
-- the same in a fighter. "Haneda approach demo"
-- replays an approach into Haneda RWY 34L instead. While one runs, the
-- map's own keys fly the plane (see `controls`) and `f` stops it. Keys
-- the flight does not take, such as `0`, `n` or `3`, move the map, which
-- hands the camera back and stops the flight.

local flight = require("plugin.tps.flight")
local models = require("plugin.tps.models")
local approach = require("plugin.tps.approach")
local cockpit_hud = require("plugin.tps.hud")

-- Degrees the camera looks down at the plane.
local LOOK_DOWN = 15
-- Seconds the camera takes to swing behind the plane after a turn.
local SWING = 0.5
local START_AGL = 500
-- Below this many dots across, the plane draws in five strokes.
local FAR_DOTS = 14

-- Each plane's flight model, drawings, and camera: the metres from the
-- camera to the plane, stepped by the zoom keys (zooming in past the
-- nearest enters the cockpit), where the eye sits in the cockpit,
-- metres ahead of and above the origin, and how far behind the origin the
-- tail ends: the chase camera aims as low as the tail in a climb, which
-- keeps it on screen when the camera is close.
local PLANES = {
    airliner = {
        flight = flight.AIRLINER, span = models.SPAN.airliner,
        near = models.airliner(), far = models.airliner_far(),
        chase = { 60, 120, 250, 500, 1000 }, nose = { 19, 2 }, tail = 0,
    },
    fighter = {
        flight = flight.FIGHTER, span = models.SPAN.fighter,
        near = models.fighter(), far = models.fighter_far(),
        chase = { 30, 60, 120, 250, 500, 1000 }, nose = { 8, 1.5 }, tail = 9,
    },
}

local state = nil
local keys = {}

local function unbind()
    for _, k in ipairs(keys) do k:remove() end
    keys = {}
end

local function stop(reason)
    if not state then return end
    local s = state
    state = nil
    unbind()
    s.tick:remove()
    if s.model then s.model:remove() end
    if s.follower:active() then s.follower:stop() end
    -- Let go of the plane's height, and come back within the map's zoom range.
    ttymap.map:set_camera({ alt = false, zoom = 16 })
    ttymap.notify("Flight: " .. (reason or "off"))
end

local function pose(s)
    if s.demo then return approach.at(s.t) end
    local p = s.plane
    return { lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.bank }
end

local function shape_for(map, plane, eye_m)
    local eye = map:eye()
    if not eye then return "near" end
    local f = map:area_width() / (2 * math.tan(math.rad(eye.fov / 2)))
    return plane.span * f / eye_m * 2 < FAR_DOTS and "far" or "near"
end

local function place(s, map, p)
    if s.cockpit then
        if s.model then s.model:remove(); s.model = nil end
        return
    end
    local want = shape_for(map, s.kind, s.kind.chase[s.chase])
    if s.model and want ~= s.shape then
        s.model:remove()
        s.model = nil
    end
    if not s.model then
        s.shape = want
        s.model = ttymap.map:add_model({
            segments = s.kind[want], color = "accent_alt", sea = true,
            lon = p.lon, lat = p.lat, alt = p.alt,
            heading = p.heading, pitch = p.pitch, roll = p.roll,
        })
    else
        s.model:set({ lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.roll })
    end
end

-- The 3D camera looks at a point it circles, at least 12° down. In the
-- cockpit that point lies `AHEAD` m along the heading, low enough that
-- the eye stands at the nose.
local AHEAD, MIN_LOOK_DOWN = 200, 12

local function cockpit(s, p)
    local look = math.max(MIN_LOOK_DOWN, MIN_LOOK_DOWN - p.pitch)
    local nose = s.kind.nose
    local lon, lat = flight.move(p.lon, p.lat, p.heading, nose[1] + AHEAD * math.cos(math.rad(look)))
    s.cam_heading, s.look = p.heading, look
    s.follower:set({
        lon = lon, lat = lat, alt = p.alt + nose[2] - AHEAD * math.sin(math.rad(look)),
        heading = p.heading, pitch = 90 - look,
        distance = AHEAD,
        mode = "3d",
    })
end

local function chase(s, p, dt)
    if s.cockpit then return cockpit(s, p) end
    if not s.cam_heading then s.cam_heading = p.heading end
    local k = 1 - math.exp(-math.min(dt, 0.2) / SWING)
    local d = (p.heading - s.cam_heading + 180) % 360 - 180
    s.cam_heading = (s.cam_heading + d * k) % 360
    s.follower:set({
        lon = p.lon, lat = p.lat, alt = p.alt - s.kind.tail * math.sin(math.rad(math.max(p.pitch, 0))),
        heading = s.cam_heading, pitch = 90 - LOOK_DOWN,
        distance = s.kind.chase[s.chase],
        mode = "3d",
    })
end

-- Metres above the sea of the ground marks stand on at a place: where
-- the frame has no terrain, the ground at the map center.
local function ground_at(map)
    local cam = map:camera()
    local center = map:elevation(cam.lon, cam.lat) or 0
    return function(lon, lat) return map:elevation(lon, lat) or center end
end

-- In the cockpit the numbers stand beside the aim mark, so the line
-- at the bottom leaves them out.
local function cockpit_hud_line(s, map, p, ground, dt)
    local speed
    if s.demo then
        -- The replay has no speed of its own: what it flew since the last tick.
        local was = s.last or p
        local north = math.rad(p.lat - was.lat) * 6378137
        local east = math.rad(p.lon - was.lon) * 6378137 * math.cos(math.rad(p.lat))
        speed = dt > 0 and math.sqrt(north ^ 2 + east ^ 2 + (p.alt - was.alt) ^ 2) / dt or 0
        s.last = p
        ground = map:elevation(p.lon, p.lat)
    else
        speed = s.plane.speed
    end
    local view = cockpit_hud.view(map)
    if view and s.look then
        local left = { string.format("%.0f km/h", speed * 3.6) }
        local right = { string.format("%.0f m", p.alt) }
        if ground then right[2] = string.format("%.0f agl", p.alt - math.max(ground, 0)) end
        local items = cockpit_hud.layout(p, s.look, view, left, right)
        local lon, lat = flight.move(p.lon, p.lat, p.heading, s.kind.nose[1])
        cockpit_hud.draw(map, items, { lon = lon, lat = lat, alt = p.alt + s.kind.nose[2] },
            p.heading, s.look, view.col, cockpit_hud.COLOR, ground_at(map))
    end
    return string.format("%shdg %03.0f  cockpit", s.demo and "Haneda 34L  " or "", p.heading)
end

local function hud(s, map, p, ground, dt)
    local line
    local view = string.format("cam %d m", s.kind.chase[s.chase])
    if s.cockpit then
        line = cockpit_hud_line(s, map, p, ground, dt)
    elseif s.demo then
        s.last = nil
        line = string.format("Haneda 34L  alt %4.0f m  hdg %03.0f  %s", p.alt, p.heading, view)
    else
        local agl = ground and string.format(" (%4.0f over ground)", p.alt - ground) or ""
        line = string.format("%3.0f km/h  alt %4.0f m%s  hdg %03.0f  %s",
            s.plane.speed * 3.6, p.alt, agl, p.heading, view)
    end
    map:text_anchored("bottom-left", 1, line, "accent")
end

local function tick(map, dt)
    local s = state
    if not s then return end
    local cam = map:camera()
    if not s.demo and not s.plane then
        -- Wait for the 3D frame to know the ground here, a few seconds at most.
        s.wait = s.wait + dt
        local ground = cam.mode == "3d" and map:elevation(s.lon, s.lat)
        if not ground and s.wait < 3 then
            s.follower:set({ lon = s.lon, lat = s.lat, mode = "3d" })
            return
        end
        s.ground = ground or 0
        s.plane = flight.new(s.kind.flight, s.lon, s.lat, s.ground + START_AGL, s.heading)
    end
    if s.demo then
        s.t = s.t + dt
        if s.t >= approach.DURATION then
            stop("landed")
            return
        end
    else
        local ground = map:elevation(s.plane.lon, s.plane.lat)
        if ground then s.ground = ground end
        if flight.step(s.plane, dt, s.ground) and not s.warned then
            s.warned = true
            ttymap.notify("Flight: terrain, pull up")
        elseif s.plane.alt > s.ground + 3 * flight.CLEARANCE then
            s.warned = false
        end
    end
    local p = pose(s)
    place(s, map, p)
    chase(s, p, dt)
    hud(s, map, p, not s.demo and s.ground or nil, dt)
end

local function bind(id, key, label, fn)
    keys[#keys + 1] = ttymap.register_keybind({ id = id, key = key, label = label, invoke = fn })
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
    local function take(id, label, actions, fn)
        local list = {}
        for _, action in ipairs(actions) do
            for _, key in ipairs(from_map[action] or {}) do list[#list + 1] = key end
        end
        if #list > 0 then bind(id, list, label, fn) end
    end
    local function press(what, sign)
        return function()
            if s.plane then flight.press(s.plane, what, sign) end
        end
    end
    if not s.demo then
        take("tps_left", "Flight: turn left", { "pan_left", "rotate_left" }, press("turn", -1))
        take("tps_right", "Flight: turn right", { "pan_right", "rotate_right" }, press("turn", 1))
        take("tps_climb", "Flight: nose up", { "pitch_up" }, press("climb", 1))
        take("tps_descend", "Flight: nose down", { "pitch_down" }, press("climb", -1))
        take("tps_faster", "Flight: speed up", { "pan_up" }, press("throttle", 1))
        take("tps_slower", "Flight: slow down", { "pan_down" }, press("throttle", -1))
    end
    take("tps_closer", "Flight: camera closer, then cockpit", { "zoom_in" }, function() step_camera(s, -1) end)
    take("tps_farther", "Flight: camera farther", { "zoom_out" }, function() step_camera(s, 1) end)
end

-- Fly the plane named `kind`, or replay the approach with `demo`.
local function start(kind, demo)
    if state then stop() end
    local cam = ttymap.map:camera()
    local s = {
        kind = PLANES[kind], demo = demo, t = 0, wait = 0, chase = 2, cockpit = false,
        lon = cam.lon, lat = cam.lat, heading = cam.heading,
    }
    s.follower = ttymap.map:follow({
        on_cancel = function() stop("yielded to the map") end,
    })
    state = s
    s.tick = ttymap.api.frame.on_tick(tick)
    controls(s)
    if demo then
        ttymap.notify("Flight: Haneda 34L approach (zoom keys move the camera, f stop)")
    else
        ttymap.notify("Flight: the map's keys fly the plane (? lists them), f stop")
    end
end

ttymap.register_palette_command({
    id = "tps",
    label = "Toggle flight",
    key = "f",
    invoke = function()
        if state then stop() else start("airliner") end
    end,
})

ttymap.register_palette_command({
    label = "Toggle fighter flight",
    invoke = function()
        if state then stop() else start("fighter") end
    end,
})

ttymap.register_palette_command({
    label = "Haneda approach demo",
    invoke = function() start("airliner", true) end,
})
