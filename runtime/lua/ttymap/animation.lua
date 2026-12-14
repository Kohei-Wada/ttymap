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
--   anim.fly_to({ lon = lon, lat = lat }, { duration = 1 })  -- override duration (seconds)
--   anim.fly_to(target, {                               -- with completion hooks
--       on_done   = function() ... end,                 --   fired when animation reaches target
--       on_cancel = function() ... end,                 --   fired when animation gets pre-empted
--   })
--
-- The target has the shape of `ttymap.map:camera()`; omitted fields
-- keep their value, so a camera table read earlier flies back to it.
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

-- Shortest-arc lon interpolation — same fix ping_simulation.lua uses
-- so e.g. Tokyo→NY traces over the Pacific (146°) instead of via
-- Eurasia (213°).
local function lerp_lon(a, b, t)
    local d = b - a
    if d > 180 then
        d = d - 360
    elseif d < -180 then
        d = d + 360
    end
    local lon = a + d * t
    if lon > 180 then
        lon = lon - 360
    elseif lon < -180 then
        lon = lon + 360
    end
    return lon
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
    active = {
        from      = from,
        to        = to,
        turn      = turn,
        duration  = opts.duration or DEFAULT_DURATION,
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
    local from, to = active.from, active.to
    local cam = {
        lon  = lerp_lon(from.lon, to.lon, et),
        lat  = lerp(from.lat, to.lat, et),
        zoom = lerp(from.zoom, to.zoom, et),
    }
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
