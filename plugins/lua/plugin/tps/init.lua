-- tps — fly a plane over the 3D map, with the camera chasing it from
-- behind and above.
--
-- `f` (or "Toggle flight" in the palette) starts a flight where the map
-- is centred, 500 m over the ground, in 3D. "Haneda approach demo"
-- replays an approach into Haneda RWY 34L instead. While one runs:
--   Left / Right   bank and turn        Up / Down   climb / descend
--   w / s          throttle             v           chase distance
--   p              chase / cockpit      f           stop
-- Panning, zooming, turning or tilting the map hands the camera back
-- and stops the flight.

local flight = require("plugin.tps.flight")
local models = require("plugin.tps.models")
local approach = require("plugin.tps.approach")

-- Metres from the camera to the plane, cycled by `v`.
local CHASE = { 60, 120, 250, 500, 1000 }
-- Degrees the camera looks down at the plane.
local LOOK_DOWN = 15
-- Seconds the camera takes to swing behind the plane after a turn.
local SWING = 0.5
local START_AGL = 500
-- Below this many dots across, the plane draws in five strokes.
local FAR_DOTS = 14

local SHAPES = { near = models.airliner(), far = models.airliner_far() }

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

local function shape_for(map, eye_m)
    local eye = map:eye()
    if not eye then return "near" end
    local f = map:area_width() / (2 * math.tan(math.rad(eye.fov / 2)))
    return models.SPAN * f / eye_m * 2 < FAR_DOTS and "far" or "near"
end

local function place(s, map, p)
    if s.cockpit then
        if s.model then s.model:remove(); s.model = nil end
        return
    end
    local chase = CHASE[s.chase]
    local want = shape_for(map, chase)
    if s.model and want ~= s.shape then
        s.model:remove()
        s.model = nil
    end
    if not s.model then
        s.shape = want
        s.model = ttymap.map:add_model({
            segments = SHAPES[want], color = "accent_alt", sea = true,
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
local AHEAD, MIN_LOOK_DOWN, NOSE = 200, 12, { 19, 2 }

local function cockpit(s, p)
    local look = math.max(MIN_LOOK_DOWN, MIN_LOOK_DOWN - p.pitch)
    local lon, lat = flight.move(p.lon, p.lat, p.heading, NOSE[1] + AHEAD * math.cos(math.rad(look)))
    s.cam_heading = p.heading
    s.follower:set({
        lon = lon, lat = lat, alt = p.alt + NOSE[2] - AHEAD * math.sin(math.rad(look)),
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
        lon = p.lon, lat = p.lat, alt = p.alt,
        heading = s.cam_heading, pitch = 90 - LOOK_DOWN,
        distance = CHASE[s.chase],
        mode = "3d",
    })
end

local function hud(s, map, p, ground)
    local line
    local view = s.cockpit and "cockpit" or string.format("cam %d m", CHASE[s.chase])
    if s.demo then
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
        s.plane = flight.new(s.lon, s.lat, s.ground + START_AGL, s.heading)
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
    hud(s, map, p, not s.demo and s.ground or nil)
end

local function bind(id, key, label, fn)
    keys[#keys + 1] = ttymap.register_keybind({ id = id, key = key, label = label, invoke = fn })
end

local function controls(s)
    local function press(what, sign)
        return function()
            if s.plane then flight.press(s.plane, what, sign) end
        end
    end
    if not s.demo then
        bind("tps_left", "Left", "Flight: bank left", press("turn", -1))
        bind("tps_right", "Right", "Flight: bank right", press("turn", 1))
        bind("tps_climb", "Up", "Flight: climb", press("climb", 1))
        bind("tps_descend", "Down", "Flight: descend", press("climb", -1))
        bind("tps_faster", "w", "Flight: throttle up", press("throttle", 1))
        bind("tps_slower", "s", "Flight: throttle down", press("throttle", -1))
    end
    bind("tps_chase", "v", "Flight: chase distance", function()
        s.chase = s.chase % #CHASE + 1
    end)
    bind("tps_cockpit", "p", "Flight: chase / cockpit", function()
        s.cockpit = not s.cockpit
        s.cam_heading = nil
    end)
end

local function start(demo)
    if state then stop() end
    local cam = ttymap.map:camera()
    local s = {
        demo = demo, t = 0, wait = 0, chase = 2,
        lon = cam.lon, lat = cam.lat, heading = cam.heading,
    }
    s.follower = ttymap.map:follow({
        on_cancel = function() stop("yielded to the map") end,
    })
    state = s
    s.tick = ttymap.api.frame.on_tick(tick)
    controls(s)
    if demo then
        ttymap.notify("Flight: Haneda 34L approach (v chase distance, p cockpit, f stop)")
    else
        ttymap.notify("Flight: arrows steer, w/s throttle, v chase distance, p cockpit, f stop")
    end
end

ttymap.register_palette_command({
    id = "tps",
    label = "Toggle flight",
    key = "f",
    invoke = function()
        if state then stop() else start(false) end
    end,
})

ttymap.register_palette_command({
    label = "Haneda approach demo",
    invoke = function() start(true) end,
})
