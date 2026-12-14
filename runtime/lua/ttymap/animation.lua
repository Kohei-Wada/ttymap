-- ttymap.animation — timed camera animation library.
--
-- Glides the camera to a target over a duration in seconds by
-- dispatching a fresh `ttymap.map:set_camera{}` every frame from
-- `on_tick`. Each per-tick dispatch is the instant composite, so there
-- are no intermediate frames at half-applied state.
--
-- Usage:
--   local anim = require "ttymap.animation"
--   anim.fly_to{ lon = lon, lat = lat }                 -- pan only, default duration
--   anim.fly_to{ lon = lon, lat = lat, zoom = 12 }      -- with zoom change
--   anim.fly_to({ lon = lon, lat = lat }, { duration = 1 })  -- fixed duration (seconds)
--   anim.fly_to(target, {                               -- with completion hooks
--       on_done   = function() ... end,                 --   fired when animation reaches target
--       on_cancel = function() ... end,                 --   fired when animation gets pre-empted
--   })
--
-- The target has the shape of `ttymap.map:camera()`; omitted fields
-- keep their value, so a camera table read earlier flies back to it.
-- The path zooms out on the way and back in, the farther the higher
-- (van Wijk & Nuij's smooth zooming and panning, as in Mapbox GL's
-- `flyTo`), so a long flight crosses continents at a low zoom and a
-- short hop barely leaves its zoom. Without `duration` the flight
-- takes longer the farther it goes, from half a second to six.
-- `heading` glides too, the short way round, and in 3D `pitch`.
-- `turn` instead turns by that many degrees clockwise, any amount:
-- `turn = 360` makes a full turn. A `mode` other than the current one
-- switches 2D / 3D at the start (that switch eases on its own, toward
-- the target's heading and pitch).
--
-- Cancellation: a single animation is in flight at a time. A new
-- `fly_to` call replaces the previous one (smoothly — the new `from`
-- is whatever camera the map happens to have). Manual user
-- input (h/j/k/l pan, +/- zoom, mouse drag; turning when the target
-- has a heading) interrupts the
-- animation: detected by comparing the live camera against the value
-- we dispatched last frame. If they diverge beyond tolerance, someone
-- else moved the map, so we yield. The `on_cancel` callback (if any)
-- fires once on pre-emption — by manual input *or* by a fresh
-- `fly_to` call replacing the in-flight animation. `on_done` fires
-- only on natural completion.

local M = {}

-- Tolerances for "did the user touch it" detection. Loose enough to
-- absorb the float round-trip through `geo::normalize` + Mercator
-- clamps, tight enough that a single keystroke pan (one cell) trips
-- it.
local TOL_LL   = 0.0005
local TOL_ZOOM = 0.001
local TOL_DEG  = 0.01
-- Web Mercator's latitude limit; the host clamps the centre there.
local MAX_LAT  = 85.0511

-- Seconds. Progress is read off `ttymap.api.frame.now()`, so the
-- length depends neither on the frame rate nor on when in a frame
-- the animation starts.
local DEFAULT_DURATION = 0.5
local MAX_DURATION = 6
-- Mapbox GL's `flyTo` defaults: `curve` (how high the path climbs)
-- and `speed` (path length per second).
local RHO   = 1.42
local SPEED = 1.2
-- The path never climbs above this zoom (`flyTo`'s `minZoom`): the
-- host clamps zoom to a minimum that grows with the window's width,
-- and a clamped frame would read as a hand on the camera. Zoom 2 is
-- above it on windows up to 512 columns.
local MIN_ZOOM = 2

local now = ttymap.api.frame.now

local active = nil  -- { from, to, turn, duration, start, expected, ... }

local function ease_in_out_cubic(t)
    if t < 0.5 then
        return 4 * t * t * t
    end
    local p = -2 * t + 2
    return 1 - p * p * p / 2
end

local function lerp(a, b, t)
    return a + (b - a) * t
end

local function cosh(x) return (math.exp(x) + math.exp(-x)) / 2 end
local function sinh(x) return (math.exp(x) - math.exp(-x)) / 2 end
local function tanh(x) return sinh(x) / cosh(x) end
local function asinh(x)
    local a = math.log(math.abs(x) + math.sqrt(x * x + 1))
    return x < 0 and -a or a
end

-- Web Mercator, the world 1 wide: x east from the antimeridian, y
-- south from the top.
local function mercator(lon, lat)
    local phi = math.rad(lat)
    return (lon + 180) / 360, 0.5 - math.log(math.tan(math.pi / 4 + phi / 2)) / (2 * math.pi)
end

local function unmercator(x, y)
    local lon = (x % 1) * 360 - 180
    return lon, math.deg(math.atan(sinh(math.pi * (1 - 2 * y))))
end

-- The van Wijk & Nuij path from `from` to `to`, as Mapbox GL's `flyTo`
-- builds it, with the view one tile wide at the start zoom. Returns
-- its length `S` and `at(s)` -> zoom, share of the way along the line
-- between the centres, for `s` in 0..S. The ground runs east the short
-- way round, so Tokyo -> New York crosses the Pacific.
local function flight(from, to)
    local x0, y0 = mercator(from.lon, from.lat)
    local x1, y1 = mercator(to.lon, to.lat)
    local dx = (x1 - x0 + 0.5) % 1 - 0.5
    local dy = y1 - y0
    local w0, w1 = 1, 2 ^ (from.zoom - to.zoom)
    local u1 = math.sqrt(dx * dx + dy * dy) * 2 ^ from.zoom
    local rho = RHO
    if u1 > 0 then
        local w_max = 2 ^ (from.zoom - math.min(MIN_ZOOM, from.zoom, to.zoom))
        rho = math.min(RHO, math.sqrt(w_max / u1 * 2))
    end
    local rho2 = rho * rho
    local path = { x0 = x0, y0 = y0, dx = dx, dy = dy }

    local function r(i)
        local b = (w1 * w1 - w0 * w0 + (i == 0 and 1 or -1) * rho2 * rho2 * u1 * u1)
            / (2 * (i == 0 and w0 or w1) * rho2 * u1)
        return -asinh(b)
    end

    if u1 < 1e-6 then
        if math.abs(w0 - w1) < 1e-6 then
            path.S = 0
            return path
        end
        local k = w1 < w0 and -1 or 1
        path.S = math.abs(math.log(w1 / w0)) / rho
        path.at = function(s) return from.zoom - k * rho * s / math.log(2), 0 end
        return path
    end
    local r0 = r(0)
    path.S = (r(1) - r0) / rho
    path.at = function(s)
        local w = cosh(r0) / cosh(r0 + rho * s)
        local u = w0 * (cosh(r0) * tanh(r0 + rho * s) - sinh(r0)) / rho2 / u1
        return from.zoom - math.log(w, 2), u
    end
    return path
end

-- Shortest-arc heading interpolation, in 0..360.
local function lerp_heading(a, b, t)
    local d = (b - a + 180) % 360 - 180
    return (a + d * t) % 360
end

-- Distance between two angles in degrees, the short way round.
local function angle_diff(a, b)
    return math.abs((a - b + 180) % 360 - 180)
end

-- Helper: clear `active` and fire its `on_cancel` callback (if any).
-- Used by both manual-input pre-emption and by a fresh `fly_to` that
-- replaces an in-flight animation. Defensive against the callback
-- itself triggering side effects that re-read `active`.
local function cancel_active()
    if not active then return end
    local cb = active.on_cancel
    active = nil
    if cb then cb() end
end

function M.fly_to(target, opts)
    opts = opts or {}
    -- A fresh fly_to over an in-flight animation is a pre-emption —
    -- the previous target won't be reached, so its `on_cancel` fires
    -- (mirrors manual-input pre-emption semantics).
    cancel_active()
    local from = ttymap.map:camera()
    local heading = target.heading
    if target.turn then
        heading = (from.heading + target.turn) % 360
    end
    local to = {
        lon = target.lon or from.lon,
        lat = math.max(-MAX_LAT, math.min(MAX_LAT, target.lat or from.lat)),
        zoom = target.zoom or from.zoom,
        heading = heading,
        pitch = target.pitch,
        turn = target.turn,
    }
    -- Heading (and pitch in 3D) glide only when asked for and staying
    -- in one mode; a mode switch eases them itself.
    local mode = target.mode or from.mode
    local turn = mode == from.mode
        and (heading ~= nil or (mode == "3d" and target.pitch ~= nil))
    if mode ~= from.mode then
        ttymap.map:set_camera{
            mode = mode,
            heading = heading,
            pitch = target.pitch,
        }
    end
    local path = flight(from, to)
    active = {
        from      = from,
        to        = to,
        path      = path,
        turn      = turn,
        duration  = opts.duration
            or math.min(MAX_DURATION, math.max(DEFAULT_DURATION, path.S / SPEED)),
        start     = now(),
        expected  = nil,
        on_done   = opts.on_done,
        on_cancel = opts.on_cancel,
    }
end

-- Whether the live camera moved away from what we dispatched. Pitch is
-- not compared: the host clamps it, so a target outside its range would
-- look like a hand on the camera.
local function diverged(cam, want)
    return angle_diff(cam.lon, want.lon) > TOL_LL
        or math.abs(cam.lat - want.lat) > TOL_LL
        or math.abs(cam.zoom - want.zoom) > TOL_ZOOM
        or (want.heading and angle_diff(cam.heading, want.heading) > TOL_DEG)
end

local function step()
    -- Cancel if the map state diverged from what we dispatched last
    -- frame. Skipped on the first tick (expected == nil) since we
    -- haven't dispatched anything yet.
    if active.expected and diverged(ttymap.map:camera(), active.expected) then
        cancel_active()
        return
    end

    local elapsed = now() - active.start
    local t = active.duration > 0 and math.min(elapsed / active.duration, 1) or 1
    local et = ease_in_out_cubic(t)
    local from, to, path = active.from, active.to, active.path
    local cam
    if t >= 1 then
        cam = { lon = to.lon, lat = to.lat, zoom = to.zoom }
    elseif path.S == 0 then
        cam = { lon = from.lon, lat = from.lat, zoom = from.zoom }
    else
        local zoom, u = path.at(et * path.S)
        local lon, lat = unmercator(path.x0 + path.dx * u, path.y0 + path.dy * u)
        cam = { lon = lon, lat = lat, zoom = zoom }
    end
    if active.turn then
        if to.turn then
            cam.heading = (from.heading + to.turn * et) % 360
        elseif to.heading then
            cam.heading = lerp_heading(from.heading, to.heading, et)
        end
        if to.pitch and from.mode == "3d" then cam.pitch = lerp(from.pitch, to.pitch, et) end
    end

    ttymap.map:set_camera(cam)
    active.expected = cam

    if t >= 1 then
        local cb = active.on_done
        active = nil
        if cb then cb() end
    end
end

-- A step that throws ends the flight, so it can't throw every frame.
ttymap.api.frame.on_tick(function()
    if not active then return end
    local ok, err = pcall(step)
    if not ok then
        cancel_active()
        error(err, 0)
    end
end)

return M
