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
local R = 6378137.0

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end
local function ease(x, to, dt, tau) return x + (to - x) * (1 - math.exp(-dt / tau)) end

local function move(lon, lat, bearing, m)
    local b = math.rad(bearing)
    return lon + math.deg(m * math.sin(b) / (R * math.cos(math.rad(lat)))),
        lat + math.deg(m * math.cos(b) / R)
end

-- Without releases: how long a press keeps an axis going before the next
-- one, learned across drones. The first press waits out the terminal's
-- repeat delay; later ones its rate, or the longest gap seen between
-- repeats (ssh bunches them).
local learn = { delay = 0.55, interval = 0.035, jitter = 0 }
local function first_hold() return learn.delay + 0.1 end
local function repeat_hold(jitter)
    return math.min(0.3, math.max(0.1, 3 * learn.interval, 1.3 * math.max(jitter or 0, learn.jitter)))
end

local AXES = { "fwd", "side", "up", "turn" }
local HELD = { "fwd", "side", "up", "turn", "tilt" }

local function new_input()
    return { fwd = {}, side = {}, up = {}, turn = { tap = TURN_TAP } }
end

local function new_held()
    local h = {}
    for _, axis in ipairs(HELD) do h[axis] = { sign = 0, v = 0, age = 0, down = {} } end
    return h
end

local function still(c)
    c.input = new_input()
    c.vel = { fwd = 0, side = 0, up = 0, turn = 0 }
    c.held = new_held()
end

-- The terminal repeats only the last key held, so an axis whose key was
-- held when another key came is carried while that other key's stream
-- goes on.
local function slot_live(slot, t)
    if not slot.last then return false end
    local limit = slot.count == 1 and (slot.tap or first_hold()) or repeat_hold(slot.jitter)
    return t - slot.last < limit
end

local function on_hold(input, axis, sign, t)
    local slot = input[axis]
    -- A gap inside a run of repeats that outlived the hold was a stall on
    -- the way: remember it so the next one is ridden through.
    if slot.sign == sign and slot.last and slot.count >= 2 and not slot_live(slot, t) and t - slot.last < 0.6 then
        learn.jitter = math.max(learn.jitter, t - slot.last)
        slot.last = t - 0.001
    end
    if slot.sign == sign and slot_live(slot, t) then
        local gap = t - slot.last
        if slot.count == 1 and gap > 0.15 then
            learn.delay = learn.delay * 0.5 + gap * 0.5
        elseif slot.count >= 2 then
            if gap < 0.15 then
                learn.interval = learn.interval * 0.8 + gap * 0.2
                learn.jitter = learn.jitter * 0.995
            end
            slot.jitter = math.max(slot.jitter or 0, gap)
        end
        slot.count = slot.count + 1
    else
        slot.count, slot.jitter = 1, nil
    end
    slot.sign, slot.last, slot.carried = sign, t, false
    for _, other in ipairs(AXES) do
        local o = input[other]
        if other ~= axis and (slot_live(o, t) or o.carried) then o.carried = true end
    end
    input.stream = slot
end

local function hold_value(input, axis, t)
    local slot = input[axis]
    if slot_live(slot, t) then return slot.sign end
    if slot.carried and input.stream and slot_live(input.stream, t) then return slot.sign end
    slot.carried = false
    return 0
end

-- With releases, a key of `axis` went down: a new press starts a tap, a
-- repeat changes nothing.
local function key_down(a, sign)
    if a.down[sign] then return end
    a.down[sign] = true
    a.sign, a.age, a.held = sign, 0, true
end

-- A key was let go: a tap runs out its step, a hold stops, and the other
-- direction takes over if its key is still down.
local function key_up(a, sign)
    if not a.down[sign] then return end
    a.down[sign] = nil
    if a.sign ~= sign then return end
    if a.down[-sign] then
        a.sign, a.age, a.held = -sign, TAP, true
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
        if a.age >= TAP and not a.held then a.sign, a.v = 0, 0 else a.v = a.sign * TAP_RATE end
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
            key_down(c.held[axis], sign)
        elseif axis == "tilt" then
            c.pitch = clamp(c.pitch + sign * TILT_STEP, PITCH_MIN, PITCH_MAX)
        else
            on_hold(c.input, axis, sign, ttymap.now())
        end
    end
end

local function let_go(axis, sign)
    return function(c) key_up(c.held[axis], sign) end
end

local function axis_key(id, label, where, axis, sign)
    local k = { id = id, label = label, press = press(axis, sign), release = let_go(axis, sign) }
    if where.map then k.map = where.map else k.key = where.key end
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
    { id = "drone_speed", label = "Drone: speed walk / town / fast", key = { "e" },
      press = function(c)
          c.speed = c.speed % #c.speeds + 1
          ttymap.notify("Drone: " .. c.speeds[c.speed].name)
      end },
    { id = "drone_stop", label = "Drone: stop", key = { " " }, press = still },
}

local function start(spec, at)
    local c = {
        lon = at.lon, lat = at.lat, heading = at.heading, ground = at.ground,
        agl = at.alt and clamp(at.alt - at.ground, M.MIN_AGL, M.MAX_AGL) or M.START_AGL,
        pitch = PITCH_START,
        speeds = spec.speeds, speed = spec.speed or 1,
    }
    still(c)
    return c
end

-- Metres it keeps from a wall: half its width and a little.
local WALL_R = 1.5

-- Move `m` metres along `bearing`, up to the first wall in the way and
-- on along it.
local function glide(c, frame, bearing, m)
    for _ = 1, 2 do
        if m < 1e-3 then return end
        local d, _, facing = frame:wall(c.lon, c.lat, c.ground + c.agl, bearing, m, { width = 2 * WALL_R })
        local off = d and math.rad(bearing - facing)
        if not d or d < 0.01 and math.cos(off) >= 0 then
            c.lon, c.lat = move(c.lon, c.lat, bearing, m)
            return
        end
        local run = math.max(0, d - 0.01)
        c.lon, c.lat = move(c.lon, c.lat, bearing, run)
        m = (m - run) * math.abs(math.sin(off))
        bearing = facing + (math.sin(off) >= 0 and 90 or -90)
    end
end

local function step(c, dt, ground_at, frame)
    local ground = ground_at(c.lon, c.lat)
    if ground then c.ground = ease(c.ground, ground, dt, 0.3) end
    local t = ttymap.now()
    local sp = c.speeds[c.speed]
    local step_dt = math.min(dt, 0.1)
    for _, axis in ipairs(AXES) do
        local target = hold_value(c.input, axis, t)
        local v = c.vel[axis]
        local rate = (target ~= 0 and v * target >= 0) and 1 / RAMP_UP or 1 / RAMP_DOWN
        if v < target then v = math.min(target, v + rate * step_dt)
        elseif v > target then v = math.max(target, v - rate * step_dt) end
        c.vel[axis] = v
    end
    local go = {}
    for _, axis in ipairs(HELD) do go[axis] = drive(c.held[axis], step_dt) end
    c.heading = (c.heading + (c.vel.turn * step_dt + go.turn) * sp.turn) % 360
    local fwd = (c.vel.fwd * step_dt + go.fwd) * sp.h
    local side = (c.vel.side * step_dt + go.side) * sp.h
    if frame and frame.wall then
        glide(c, frame, c.heading + math.deg(math.atan(side, fwd)), math.sqrt(fwd * fwd + side * side))
    else
        c.lon, c.lat = move(c.lon, c.lat, c.heading, fwd)
        c.lon, c.lat = move(c.lon, c.lat, c.heading + 90, side)
    end
    -- A roof is ground to stand on; one over it lifts it out.
    local roof = frame and frame.roof and frame:roof(c.lon, c.lat)
    local low = roof and roof - c.ground + M.MIN_AGL or M.MIN_AGL
    c.agl = clamp(c.agl + (c.vel.up * step_dt + go.up) * sp.v, low, math.max(low, M.MAX_AGL))
    c.pitch = clamp(c.pitch + go.tilt * TILT_RATE, PITCH_MIN, PITCH_MAX)
end

local function pose(c)
    return { lon = c.lon, lat = c.lat, alt = c.ground + c.agl, heading = c.heading, pitch = 0, roll = 0 }
end

local function hud(c)
    local sp = c.speeds[c.speed]
    return string.format("%s %2.0f km/h  %3.0f m over ground  look %+.0f",
        sp.name, sp.h * 3.6, c.agl, c.pitch - 90)
end

-- `spec` with what a drone does filled in: how it starts, its keys, how
-- it moves, its pose, where its camera looks and its HUD line.
function M.aircraft(spec)
    spec.start = spec.start or function(at) return start(spec, at) end
    spec.keys = spec.keys or M.KEYS
    spec.step = spec.step or step
    spec.pose = spec.pose or pose
    spec.look = spec.look or function(c) return c.heading, c.pitch end
    spec.drag = spec.drag or function(c, turn, tilt)
        c.heading = (c.heading + turn) % 360
        c.pitch = clamp(c.pitch + tilt, PITCH_MIN, PITCH_MAX)
    end
    spec.hud = spec.hud or hud
    spec.hint = spec.hint
        or "the map's keys move, turn and look, K J up and down, e speed, space stops (? lists them), f stop"
    return spec
end

return M
