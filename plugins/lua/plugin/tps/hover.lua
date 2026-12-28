-- plugin.tps.hover — how a drone moves: it hovers, and goes forward, back
-- and sideways relative to where it faces, turns, and climbs straight up
-- and down, each on its own or together, keeping its height over the
-- ground. A press moves it at once and letting go stops it at once.
--
-- Where the terminal sends key releases, a press moves at TAP_RATE of
-- full speed for TAP seconds, the whole of a tap, then at full speed while
-- held; let go, it stops in STOP seconds. Elsewhere a press moves at once
-- and the motion lasts while the terminal's repeats keep coming, then
-- stops: the first press waits out the terminal's repeat delay, learned
-- from the repeats seen.
--
-- `M.aircraft(spec)` makes an aircraft for the `tps` plugin from a
-- drone's drawing, camera and `speeds`: a list of
-- `{ name, h = m/s, v = m/s, turn = deg/s }`, the one at `speed` first.

local held = require("ttymap.held")
local plane = require("plugin.tps.plane")

local M = {}

-- Metres over the ground it keeps between, and starts at.
M.MIN_AGL, M.MAX_AGL, M.START_AGL = 1.5, 300, 150
-- Its camera's pitch: 0 looks straight down, 90 level, 150 sixty degrees up;
-- where it starts, and the degrees a press tilts it without releases.
local PITCH_MIN, PITCH_MAX, PITCH_START, TILT_STEP = 0, 150, 66, 4
-- Seconds from still to full speed and back without releases.
local RAMP_UP, RAMP_DOWN = 0.06, 0.08
local TAP, TAP_RATE, STOP, TILT_RATE = 0.2, 0.5, 0.04, 50
-- A tapped turn without releases is a small step: aiming matters more
-- than an unbroken start.
local TURN_TAP = 0.1

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end
local function ease(x, to, dt, tau) return x + (to - x) * (1 - math.exp(-dt / tau)) end

local AXES = { "fwd", "side", "up", "turn" }
local HELD = { "fwd", "side", "up", "turn", "tilt" }

local function new_held()
    local h = {}
    for _, axis in ipairs(HELD) do
        h[axis] = { sign = 0, v = 0, age = 0 }
    end
    return h
end

-- A turn is not carried on after another key's repeats, so it aims.
local function still(c)
    c.keys = held.new({ tap = { turn = TURN_TAP }, carry = { turn = 0 } })
    c.vel = { fwd = 0, side = 0, up = 0, turn = 0 }
    c.held = new_held()
end

-- With releases, a new press starts a tap.
local function key_down(a, sign)
    a.sign, a.age, a.held = sign, 0, true
end

-- A key was let go: a tap runs out its step, a hold stops, and `other`,
-- the direction still down, takes over.
local function key_up(a, sign, other)
    if a.sign ~= sign then return end
    if other ~= 0 then
        a.sign, a.age, a.held = other, TAP, true
    elseif a.age < TAP then
        a.held = false
    else
        a.sign = 0
    end
end

-- How far `a` moves in `dt`, in seconds at full speed.
local function drive(a, dt)
    if a.sign ~= 0 then
        local before = a.age
        a.age = a.age + dt
        if a.held and a.age > TAP then
            local slow = math.max(0, TAP - before)
            a.v = a.sign
            return a.sign * (slow * TAP_RATE + dt - slow)
        end
        local moved = math.max(0, math.min(a.age, TAP) - before) * TAP_RATE * a.sign
        if a.age >= TAP and not a.held then
            a.sign, a.v = 0, 0
        else
            a.v = a.sign * TAP_RATE
        end
        return moved
    end
    if a.v == 0 then return 0 end
    local v0 = a.v
    a.v = v0 > 0 and math.max(0, v0 - dt / STOP) or math.min(0, v0 + dt / STOP)
    local t = math.min(dt, math.abs(v0) * STOP)
    return (v0 + a.v) / 2 * t
end

local function press(axis, sign)
    return function(c)
        if ttymap.keymap.releases() then
            if c.keys:down(axis, sign) then key_down(c.held[axis], sign) end
        elseif axis == "tilt" then
            c.pitch = clamp(c.pitch + sign * TILT_STEP, PITCH_MIN, PITCH_MAX)
        else
            c.keys:press(axis, sign, ttymap.now())
        end
    end
end

local function let_go(axis, sign)
    return function(c)
        if c.keys:up(axis, sign) then key_up(c.held[axis], sign, c.keys:value(axis, ttymap.now())) end
    end
end

local function axis_key(id, label, where, axis, sign)
    local k = { id = id, label = label, press = press(axis, sign), release = let_go(axis, sign) }
    if where.map then
        k.map = where.map
    else
        k.key = where.key
    end
    return k
end

-- The map's pan keys move it, its turn keys turn it, its pitch keys tilt
-- its camera; K and J climb and descend.
M.KEYS = {
    axis_key("drone_fwd", "Drone: forward", { map = { "pan_up" } }, "fwd", 1),
    axis_key("drone_back", "Drone: back", { map = { "pan_down" } }, "fwd", -1),
    axis_key("drone_left", "Drone: sideways left", { map = { "pan_left" } }, "side", -1),
    axis_key("drone_right", "Drone: sideways right", { map = { "pan_right" } }, "side", 1),
    axis_key("drone_turn_left", "Drone: turn left", { map = { "rotate_left" } }, "turn", -1),
    axis_key("drone_turn_right", "Drone: turn right", { map = { "rotate_right" } }, "turn", 1),
    axis_key("drone_up", "Drone: up", { key = { "K" } }, "up", 1),
    axis_key("drone_down", "Drone: down", { key = { "J" } }, "up", -1),
    axis_key("drone_look_up", "Drone: look up", { map = { "pitch_up" } }, "tilt", 1),
    axis_key("drone_look_down", "Drone: look down", { map = { "pitch_down" } }, "tilt", -1),
    {
        id = "drone_speed",
        label = "Drone: speed walk / town / fast",
        key = { "e" },
        press = function(c)
            c.speed = c.speed % #c.speeds + 1
            ttymap.notify("Drone: " .. c.speeds[c.speed].name)
        end,
    },
    { id = "drone_stop", label = "Drone: stop", key = { " " }, press = still },
}

local function start(spec, at)
    local c = {
        lon = at.lon,
        lat = at.lat,
        heading = at.heading,
        ground = at.ground,
        agl = at.alt and clamp(at.alt - at.ground, M.MIN_AGL, M.MAX_AGL) or M.START_AGL,
        pitch = PITCH_START,
        speeds = spec.speeds,
        speed = spec.speed or 1,
    }
    still(c)
    return c
end

-- Metres it keeps from a wall: half its width and a little; and under a deck.
local WALL_R, DECK_GAP = 1.5, 0.5

local function step(c, dt, ground_at)
    local alt0 = c.ground + c.agl
    local ground = ground_at(c.lon, c.lat)
    if ground then c.ground = ease(c.ground, ground, dt, 0.3) end
    local t = ttymap.now()
    local sp = c.speeds[c.speed]
    local step_dt = math.min(dt, 0.1)
    local repeats = not ttymap.keymap.releases()
    for _, axis in ipairs(AXES) do
        local target = repeats and c.keys:value(axis, t) or 0
        local v = c.vel[axis]
        local rate = (target ~= 0 and v * target >= 0) and 1 / RAMP_UP or 1 / RAMP_DOWN
        if v < target then
            v = math.min(target, v + rate * step_dt)
        elseif v > target then
            v = math.max(target, v - rate * step_dt)
        end
        c.vel[axis] = v
    end
    local go = {}
    for _, axis in ipairs(HELD) do
        go[axis] = drive(c.held[axis], step_dt)
    end
    c.heading = (c.heading + (c.vel.turn * step_dt + go.turn) * sp.turn) % 360
    local fwd = (c.vel.fwd * step_dt + go.fwd) * sp.h
    local side = (c.vel.side * step_dt + go.side) * sp.h
    plane.glide(
        c,
        c.ground + c.agl,
        c.heading + math.deg(math.atan(side, fwd)),
        math.sqrt(fwd * fwd + side * side),
        2 * WALL_R
    )
    -- A roof is ground to stand on; one over it lifts it out.
    local roof = ttymap.world.roof(c.lon, c.lat)
    local low = roof and roof - c.ground + M.MIN_AGL or M.MIN_AGL
    c.agl = clamp(c.agl + (c.vel.up * step_dt + go.up) * sp.v, low, math.max(low, M.MAX_AGL))
    -- So is a deck, and one over it holds it down.
    c.agl = plane.decks(c.lon, c.lat, alt0, c.ground + c.agl, M.MIN_AGL, DECK_GAP) - c.ground
    c.pitch = clamp(c.pitch + go.tilt * TILT_RATE, PITCH_MIN, PITCH_MAX)
end

local function pose(c)
    return { lon = c.lon, lat = c.lat, alt = c.ground + c.agl, heading = c.heading, pitch = 0, roll = 0 }
end

local function hud(c)
    local sp = c.speeds[c.speed]
    return string.format("%s %2.0f km/h  %3.0f m over ground  look %+.0f", sp.name, sp.h * 3.6, c.agl, c.pitch - 90)
end

-- What the dials leave out: its speed and where it looks.
local function note(c) return string.format("%s  look %+.0f", c.speeds[c.speed].name, c.pitch - 90) end

-- `spec` with what a drone does filled in: how it starts, its keys, how
-- it moves, its pose, where its camera looks, its HUD line and note.
function M.aircraft(spec)
    spec.start = spec.start or function(at) return start(spec, at) end
    spec.keys = spec.keys or M.KEYS
    spec.step = spec.step or step
    spec.pose = spec.pose or pose
    spec.look = spec.look or function(c) return c.heading, c.pitch end
    spec.drag = spec.drag
        or function(c, turn, tilt)
            c.heading = (c.heading + turn) % 360
            c.pitch = clamp(c.pitch + tilt, PITCH_MIN, PITCH_MAX)
        end
    if not spec.hud then
        spec.hud, spec.note = hud, spec.note or note
    end
    -- Its pose neither banks nor pitches.
    if spec.pose == pose and spec.attitude == nil then spec.attitude = false end
    spec.hint = spec.hint
        or "the map's keys move, turn and look, K J up and down, e speed, space stops (? lists them), f stop"
    return spec
end

return M
