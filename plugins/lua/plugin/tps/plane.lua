-- plugin.tps.plane — how a plane moves, shared by the airliner and the
-- fighter: arcade flight, always forward, banking to turn. Speed, heading
-- and altitude, steered by key presses. No stall, no wind. A turn or
-- climb holds while presses keep coming and the plane levels out on its
-- own once they stop; where the terminal sends key releases, it holds
-- while the key is down and levels out once it is let go.
--
-- `M.aircraft(spec)` makes an aircraft for the `tps` plugin from a
-- plane's drawing, camera and `handling`: the most it banks and pitches
-- and how much a press adds, the degrees a second it turns at full bank,
-- the seconds its attitude and speed take to follow, the speed it starts
-- at, its speeds (`speed_step` a press up to `cruise`, `fast_step`
-- above) and the most metres above the sea it climbs to.

local M = {}

-- Lowest height over the ground; below it the plane is pushed up and
-- pulls up.
M.CLEARANCE = 15
M.PULL_UP = 10
-- Over its ceiling (after a switch) a plane sinks this fast, at least
-- SINK_MIN m/s.
local SINK_TAU, SINK_MIN = 4, 50
-- Seconds a press holds before the plane starts to level out, and the
-- least a key let go holds.
M.HOLD = 1.0
M.TAP = 0.3
local LEVEL_TAU = 1.0
local MAX_DT = 0.2
local R = 6378137.0

-- A plane with `handling` at `speed`, its start speed if nil.
function M.new(plane, lon, lat, alt, heading, speed)
    speed = speed or plane.start_speed
    return {
        moves = M,
        plane = plane,
        lon = lon, lat = lat, alt = alt, heading = heading % 360,
        speed = speed, target_speed = speed,
        bank = 0, pitch = 0,
        bank_in = 0, pitch_in = 0,
        bank_age = math.huge, pitch_age = math.huge,
        down = { turn = {}, climb = {} },
    }
end

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end

-- Fly on as `plane`: where `p` is, as fast, its attitude easing into the
-- new limits.
function M.switch(p, plane)
    p.plane = plane
    p.bank_in = clamp(p.bank_in, -plane.max_bank, plane.max_bank)
    p.pitch_in = clamp(p.pitch_in, -plane.max_pitch, plane.max_pitch)
end

-- One key press: `what` is "turn" (+1 right), "climb" (+1 up) or
-- "throttle" (+1 faster).
function M.press(p, what, sign)
    local plane = p.plane
    if what == "turn" then
        p.bank_in = clamp(p.bank_in + sign * plane.bank_step, -plane.max_bank, plane.max_bank)
        p.bank_age = 0
    elseif what == "climb" then
        p.pitch_in = clamp(p.pitch_in + sign * plane.pitch_step, -plane.max_pitch, plane.max_pitch)
        p.pitch_age = 0
    elseif what == "throttle" then
        local cruise = plane.cruise
        local fast = sign > 0 and p.target_speed >= cruise or sign < 0 and p.target_speed > cruise
        local step = fast and plane.fast_step or plane.speed_step
        p.target_speed = clamp(p.target_speed + sign * step, plane.min_speed, plane.max_speed)
    end
end

-- A key that turns or climbs (`what`, `sign` as for `press`) went down
-- (`down` true) or was let go. While one is down the attitude holds; once
-- none is, the plane levels out, after M.TAP from the press for a tap.
function M.hold(p, what, sign, down)
    local keys = p.down[what]
    if not keys then return end
    if down then
        keys[sign] = keys[sign] or 0
        return
    end
    local held = keys[sign]
    if not held then return end
    keys[sign] = nil
    if next(keys) then return end
    local age = what == "turn" and "bank_age" or "pitch_age"
    p[age] = M.HOLD - math.max(0, M.TAP - held)
end

-- Move `metres` along `bearing` degrees from `lon, lat`.
function M.move(lon, lat, bearing, metres)
    local b = math.rad(bearing)
    local dlat = metres * math.cos(b) / R
    local dlon = metres * math.sin(b) / (R * math.cos(math.rad(lat)))
    return lon + math.deg(dlon), lat + math.deg(dlat)
end

local function ease(x, to, dt, tau) return x + (to - x) * (1 - math.exp(-dt / tau)) end

-- Fly `dt` seconds over `ground` (metres above the sea under the plane,
-- nil when unknown: the sea). Returns true when the ground pushed it up.
function M.step(p, dt, ground)
    dt = math.min(dt, MAX_DT)
    p.bank_age, p.pitch_age = p.bank_age + dt, p.pitch_age + dt
    for what, keys in pairs(p.down) do
        if next(keys) then
            for sign, t in pairs(keys) do keys[sign] = t + dt end
            if what == "turn" then p.bank_age = 0 else p.pitch_age = 0 end
        end
    end
    if p.bank_age > M.HOLD then p.bank_in = ease(p.bank_in, 0, dt, LEVEL_TAU) end
    if p.pitch_age > M.HOLD then p.pitch_in = ease(p.pitch_in, 0, dt, LEVEL_TAU) end
    local plane = p.plane
    p.bank = ease(p.bank, p.aim_bank or p.bank_in, dt, plane.attitude_tau)
    p.pitch = ease(p.pitch, p.aim_pitch or p.pitch_in, dt, plane.attitude_tau)
    p.speed = ease(p.speed, p.target_speed, dt, plane.speed_tau)

    local rate = plane.turn_rate * math.tan(math.rad(p.bank)) / math.tan(math.rad(plane.max_bank))
    p.heading = (p.heading + rate * dt) % 360
    local pr = math.rad(p.pitch)
    p.lon, p.lat = M.move(p.lon, p.lat, p.heading, p.speed * math.cos(pr) * dt)
    if p.lon > 180 then p.lon = p.lon - 360 elseif p.lon < -180 then p.lon = p.lon + 360 end
    local alt = p.alt + p.speed * math.sin(pr) * dt
    if p.alt > plane.ceiling then
        local sink = math.max(SINK_MIN, (p.alt - plane.ceiling) / SINK_TAU)
        p.alt = math.max(plane.ceiling, math.min(alt, p.alt - sink * dt))
    else
        p.alt = math.min(alt, plane.ceiling)
    end

    local floor = math.max(ground or 0, 0) + M.CLEARANCE
    if p.alt < floor then
        p.alt = floor
        p.pitch = math.max(p.pitch, 0)
        p.pitch_in, p.pitch_age = M.PULL_UP, 0
        return true
    end
    return false
end

-- Buildings. A plane looks LOOK_T seconds of its flight ahead (LOOK_MIN
-- to LOOK_MAX m) along the path its steering makes, in SEGMENTS legs, for
-- a building whose roof stands less than CLEARANCE under it, with its
-- span and WALL_GAP m each side clear. When the pilot's path meets one,
-- it banks or climbs as little as clears it, from BANKS and CLIMBS of its
-- most, turning its attitude no faster than a press does; RELEASE m more
-- each side must be clear before the pilot's steering takes over again.
local LOOK_T, LOOK_MIN, LOOK_MAX, SEGMENTS, SUB = 3, 150, 3000, 6, 3
-- It also looks as far as it flies turning TURN degrees, or climbing
-- CLIMB m at its steepest.
local TURN, CLIMB = 90, 150
local WALL_GAP, RELEASE = 8, 10
local BANKS = { 0, 0.25, -0.25, 0.5, -0.5, 0.75, -0.75, 1, -1 }
-- Dodging, a plane may climb up to twice as steep as it is let to, STEEP at most.
local CLIMBS = { 0, 0.34, 0.67, 1, 1.5, 2 }
local STEEP = 60
-- Seconds to a wall under which the dodge turns up to URGENT times as fast.
local SOON, URGENT = 1.5, 3

local function approach(x, to, by)
    if x < to then return math.min(to, x + by) end
    return math.max(to, x - by)
end

-- How far along the path the plane flies with its attitude led to
-- `bank`, `pitch` it first meets a building, in metres; nil when clear.
local function meets(p, frame, bank, pitch, width)
    local plane = p.plane
    local tau, rate = plane.attitude_tau, plane.turn_rate / math.tan(math.rad(plane.max_bank))
    local sb, sp = plane.bank_step / tau, plane.pitch_step / tau
    local reach = math.max(p.speed * LOOK_T, p.speed * TURN / plane.turn_rate,
        CLIMB / math.tan(math.rad(math.min(STEEP, 2 * plane.max_pitch))))
    reach = math.max(LOOK_MIN, math.min(LOOK_MAX, reach))
    local h = reach / p.speed / (SEGMENTS * SUB)
    local x, y, z, hdg = 0, 0, p.alt, p.heading
    local b, q = p.bank, p.pitch
    local ab, aq = p.aim_bank or p.bank_in, p.aim_pitch or p.pitch_in
    local k = math.cos(math.rad(p.lat))
    local gone = 0
    for _ = 1, SEGMENTS do
        local x0, y0, z0 = x, y, z
        for _ = 1, SUB do
            ab, aq = approach(ab, bank, sb * h), approach(aq, pitch, sp * h)
            b, q = ease(b, ab, h, tau), ease(q, aq, h, tau)
            hdg = hdg + rate * math.tan(math.rad(b)) * h
            local run = p.speed * math.cos(math.rad(q)) * h
            x, y = x + run * math.sin(math.rad(hdg)), y + run * math.cos(math.rad(hdg))
            z = z + p.speed * math.sin(math.rad(q)) * h
        end
        local dx, dy = x - x0, y - y0
        local len = math.sqrt(dx * dx + dy * dy)
        local lon = p.lon + math.deg(x0 / (R * k))
        local lat = p.lat + math.deg(y0 / R)
        local d, top = frame:wall(lon, lat, math.min(z0, z) - M.CLEARANCE, math.deg(math.atan(dx, dy)), len, { width = width })
        if d then return gone + d, top end
        gone = gone + len
    end
end

-- Lead the plane's attitude round or over the buildings the pilot's
-- steering would fly it into, `span` m across, over `dt` seconds.
local function avoid(p, dt, frame, span)
    local plane = p.plane
    local dodging = p.aim_bank ~= nil
    local want_b, want_q, soon = p.bank_in, p.pitch_in, math.huge
    local function free(w)
        return frame:wall(p.lon, p.lat, p.alt - M.CLEARANCE, p.heading, 1, { width = w }) ~= 0
    end
    -- Beside a wall closer than the gap, look past it with what room is left.
    local width = span + 2 * WALL_GAP
    if not free(width) then width = free(span) and span or 0 end
    local release = dodging and free(width + 2 * RELEASE) and 2 * RELEASE or 0
    local hit, top = meets(p, frame, want_b, want_q, width + release)
    if hit then
        soon = hit / p.speed
        local best, far = nil, -1
        local tried = {}
        for _, fb in ipairs(BANKS) do
            for _, fq in ipairs(CLIMBS) do
                local b = math.max(-plane.max_bank, math.min(plane.max_bank, p.bank_in + fb * plane.max_bank))
                local q = math.max(p.pitch_in, math.min(STEEP, fq * plane.max_pitch))
                local cost = math.abs(b - p.bank_in) / plane.max_bank + (q - p.pitch_in) / plane.max_pitch
                if p.side and (b - p.bank_in) * p.side < 0 then cost = cost + 0.3 end
                tried[#tried + 1] = { b = b, q = q, cost = cost }
            end
        end
        table.sort(tried, function(a, b) return a.cost < b.cost end)
        for _, c in ipairs(tried) do
            if c.b ~= p.bank_in or c.q ~= p.pitch_in then
                local d = meets(p, frame, c.b, c.q, width)
                if not d then best, far = c, nil; break end
                if d > far + 1 then best, far = c, d end
            end
        end
        if best and far then
            -- Nothing clears: climb as steeply as tops the first roof met.
            local need = math.deg(math.atan(top + M.CLEARANCE - p.alt, math.max(hit, 1)))
            best = { b = best.b, q = math.max(best.q, math.min(STEEP, need)) }
        end
        if best then
            want_b, want_q = best.b, best.q
            local turn = want_b - p.bank_in
            if math.abs(turn) > 0.5 then p.side = turn > 0 and 1 or -1 end
        end
    end
    local hurry = math.max(1, math.min(URGENT, SOON / soon))
    local ab = approach(p.aim_bank or p.bank_in, want_b, plane.bank_step / plane.attitude_tau * hurry * dt)
    local aq = approach(p.aim_pitch or p.pitch_in, want_q, plane.pitch_step / plane.attitude_tau * hurry * dt)
    if not hit and ab == p.bank_in and aq == p.pitch_in then
        p.aim_bank, p.aim_pitch, p.side = nil, nil, nil
    else
        p.aim_bank, p.aim_pitch = ab, aq
    end
end

-- Metres over the ground a plane starts at, and the seconds after the
-- start in which finer terrain, loading in, moves it with the ground it
-- shows; climbing or descending ends it.
local START_AGL, SETTLE = 500, 10

local function start(handling, at, old)
    if old and old.moves == M then
        M.switch(old, handling)
        return old
    end
    local p = M.new(handling, at.lon, at.lat, at.alt or at.ground + START_AGL, at.heading)
    p.ground, p.settle = at.ground, at.alt and 0 or SETTLE
    p.ground_lon, p.ground_lat = at.lon, at.lat
    return p
end

-- Seconds over which a roof the plane has come too low over lifts it.
local LIFT_TAU = 0.15

local function step(p, dt, ground_at, frame, span)
    if not p.placed and frame and frame.wall then
        -- Start over a building it stands in or could not fly round.
        p.placed = true
        p.alt = math.max(p.alt, (frame:roof(p.lon, p.lat) or 0) + M.CLEARANCE)
        for _ = 1, 8 do
            local d, top = frame:wall(p.lon, p.lat, p.alt - M.CLEARANCE, p.heading, p.speed * SOON, { width = span })
            if not d then break end
            p.alt = top + M.CLEARANCE
        end
    end
    if frame and frame.wall and p.speed > 0 then avoid(p, math.min(dt, MAX_DT), frame, span) end
    if p.settle > 0 then
        -- Read where the last ground was read: a change there is finer terrain, not a slope.
        local finer = ground_at(p.ground_lon, p.ground_lat)
        if finer then p.alt = p.alt + finer - p.ground end
        p.settle = p.settle - dt
    end
    p.ground_lon, p.ground_lat = p.lon, p.lat
    local ground = ground_at(p.lon, p.lat)
    if ground then p.ground = ground end
    if M.step(p, dt, p.ground) and not p.warned then
        p.warned = true
        return "terrain, pull up"
    end
    local roof = frame and frame.roof and frame:roof(p.lon, p.lat)
    if roof and p.alt < roof + M.CLEARANCE then
        p.alt = p.alt + (roof + M.CLEARANCE - p.alt) * math.min(1, dt / LIFT_TAU)
        p.pitch = math.max(p.pitch, 0)
        p.pitch_in, p.pitch_age = M.PULL_UP, 0
        if not p.warned then
            p.warned = true
            return "building, pull up"
        end
    elseif p.alt > math.max(p.ground, roof or 0) + 3 * M.CLEARANCE then
        p.warned = false
    end
end

local function pose(p)
    return { lon = p.lon, lat = p.lat, alt = p.alt, heading = p.heading, pitch = p.pitch, roll = p.bank }
end

local function hud(p)
    return string.format("%3.0f km/h  alt %4.0f m (%4.0f over ground)  hdg %03.0f",
        p.speed * 3.6, p.alt, p.alt - p.ground, p.heading)
end

local function steer(what, sign)
    return function(p)
        if what == "climb" then p.settle = 0 end
        M.press(p, what, sign)
        if ttymap.keymap.releases() then M.hold(p, what, sign, true) end
    end
end

local function let_go(what, sign)
    return function(p) M.hold(p, what, sign, false) end
end

-- The map's pan keys turn and set the speed; K and J pitch the nose.
M.KEYS = {
    { id = "tps_left", label = "Flight: turn left", map = { "pan_left" },
      press = steer("turn", -1), release = let_go("turn", -1) },
    { id = "tps_right", label = "Flight: turn right", map = { "pan_right" },
      press = steer("turn", 1), release = let_go("turn", 1) },
    { id = "tps_climb", label = "Flight: nose up", key = { "K" },
      press = steer("climb", 1), release = let_go("climb", 1) },
    { id = "tps_descend", label = "Flight: nose down", key = { "J" },
      press = steer("climb", -1), release = let_go("climb", -1) },
    { id = "tps_faster", label = "Flight: speed up", map = { "pan_up" }, press = steer("throttle", 1) },
    { id = "tps_slower", label = "Flight: slow down", map = { "pan_down" }, press = steer("throttle", -1) },
}

-- `spec` with what a plane does filled in: how it starts, its keys, how
-- it flies, its pose and its HUD line.
function M.aircraft(spec)
    local handling = spec.handling
    spec.start = spec.start or function(at, old) return start(handling, at, old) end
    spec.keys = spec.keys or M.KEYS
    local span = spec.span or 30
    spec.step = spec.step or function(p, dt, ground_at, frame) return step(p, dt, ground_at, frame, span) end
    spec.pose = spec.pose or pose
    spec.hud = spec.hud or hud
    spec.hint = spec.hint or "the map's keys fly and look around, K J nose (? lists them), f stop"
    return spec
end

return M
