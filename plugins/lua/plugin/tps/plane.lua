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
-- above) and the most metres above the sea it climbs to. Optional:
-- `start_agl`, the metres over the ground it starts at, and
-- `hold_above`, the metres over the ground above which its nose stays
-- where it was put and its least speed rises with the height (HIGH_TAU).

local M = {}

-- Lowest height over the ground; below it the plane is pushed up and
-- pulls up.
M.CLEARANCE = 15
M.PULL_UP = 10
-- Over its ceiling (after a switch) a plane sinks this fast, at least
-- SINK_MIN m/s.
local SINK_TAU, SINK_MIN = 4, 50
-- Above `hold_above` the least speed rises a metre a second for every
-- HIGH_TAU metres over it, so a dive from high up never drags, however
-- slow the throttle was set.
M.HIGH_TAU = 60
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
    local plane = p.plane
    local high = plane.hold_above and p.alt - math.max(ground or 0, 0) - plane.hold_above or 0
    if p.bank_age > M.HOLD then p.bank_in = ease(p.bank_in, 0, dt, LEVEL_TAU) end
    if p.pitch_age > M.HOLD and high <= 0 then p.pitch_in = ease(p.pitch_in, 0, dt, LEVEL_TAU) end
    p.bank = ease(p.bank, p.bank_in, dt, plane.attitude_tau)
    p.pitch = ease(p.pitch, p.pitch_in, dt, plane.attitude_tau)
    local speed = p.target_speed
    if high > 0 then speed = math.max(speed, math.min(plane.max_speed, plane.min_speed + high / M.HIGH_TAU)) end
    p.speed = ease(p.speed, speed, dt, plane.speed_tau)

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

-- Metres over the ground a plane starts at, and the seconds after the
-- start in which finer terrain, loading in, moves it with the ground it
-- shows; climbing or descending ends it.
local START_AGL, SETTLE = 500, 10

local function start(handling, at, old)
    if old and old.moves == M then
        M.switch(old, handling)
        return old
    end
    local p = M.new(handling, at.lon, at.lat, at.alt or at.ground + (handling.start_agl or START_AGL), at.heading)
    p.ground, p.settle = at.ground, at.alt and 0 or SETTLE
    p.ground_lon, p.ground_lat = at.lon, at.lat
    return p
end

-- Buildings. The body, `body` m across, keeps SPARE m more each side off
-- walls (a building is one when its roof stands over WALL_BELOW m under
-- the belly) and the belly ROOF_GAP m over roofs. Only the part of the
-- motion into a wall or roof is taken away: the plane slides along it,
-- turning along a wall in about TURN_TAU seconds; met head on, unless
-- diving, it climbs the wall's face at its own speed.
local SPARE, WALL_BELOW, ROOF_GAP, TURN_TAU = 2, 1.5, 2.5, 0.2

local function angle(a) return (a + 180) % 360 - 180 end

-- Move `p` (its `lon`, `lat`, a disc `width` m across at `alt` m above
-- the sea) `m` metres along `bearing` up to the first wall and on along
-- it. Returns the metres moved and the bearing along the last wall met.
function M.glide(p, frame, alt, bearing, m, width)
    local gone, along, turns = 0, nil, 0
    while m >= 1e-3 and turns < 4 do
        turns = turns + 1
        local d, _, facing = frame:wall(p.lon, p.lat, alt, bearing, m, { width = width })
        local off = d and math.rad(bearing - facing)
        if not d then
            p.lon, p.lat = M.move(p.lon, p.lat, bearing, m)
            return gone + m, along
        end
        if d < 0.01 and math.cos(off) >= 0 then
            -- Touching a wall it leaves or runs along, which hides the next: step off it and look again.
            p.lon, p.lat = M.move(p.lon, p.lat, facing, 0.05)
            d, _, facing = frame:wall(p.lon, p.lat, alt, bearing, m, { width = width })
            off = d and math.rad(bearing - facing)
            if not d or d < 0.01 and math.cos(off) >= 0 then
                p.lon, p.lat = M.move(p.lon, p.lat, bearing, m)
                return gone + m, along
            end
        end
        local run = math.max(0, d - 0.01)
        p.lon, p.lat = M.move(p.lon, p.lat, bearing, run)
        gone = gone + run
        m = (m - run) * math.abs(math.sin(off))
        bearing = facing + (math.sin(off) >= 0 and 90 or -90)
        along = bearing
    end
    return gone, along
end

-- Redo the horizontal part of a step from `lon0, lat0, alt0` along the
-- buildings, then keep the plane over the roof under it.
local function slide(p, dt, frame, body, lon0, lat0, alt0)
    local dx = math.rad(p.lon - lon0) * R * math.cos(math.rad(lat0))
    local dy = math.rad(p.lat - lat0) * R
    local alt1 = p.alt
    p.lon, p.lat, p.alt = lon0, lat0, alt0
    local m, v = math.sqrt(dx * dx + dy * dy), alt1 - alt0
    local gone, along = M.glide(p, frame, alt0 - WALL_BELOW, math.deg(math.atan(dx, dy)), m, body + 2 * SPARE)
    local roof = frame:roof(p.lon, p.lat)
    if roof and roof + ROOF_GAP > math.max(alt0, alt1) + 1 then
        -- In a building's side after all (a wall the body already overlaps): stay out of it.
        p.lon, p.lat, gone, along = lon0, lat0, 0, along or p.heading
    end
    p.alt = alt1
    local k = 1 - math.exp(-math.min(dt, MAX_DT) / TURN_TAU)
    if along then
        if v >= 0 then
            v = math.sqrt(math.max(v * v, m * m + v * v - gone * gone))
            p.alt = alt0 + v
        end
        p.heading = (p.heading + angle(along - p.heading) * k) % 360
        local up = math.deg(math.atan(v, math.max(1e-3, gone)))
        if up > p.pitch then p.pitch = p.pitch + (up - p.pitch) * k end
    end
    roof = frame:roof(p.lon, p.lat)
    if roof and p.alt < roof + ROOF_GAP then
        p.alt = roof + ROOF_GAP
        p.pitch_in = math.max(p.pitch_in, 0)
        if p.pitch < 0 then p.pitch = p.pitch * (1 - k) end
    end
end

local function step(p, dt, ground_at, frame, body)
    local walls = frame and frame.wall and frame.roof
    if walls and not p.placed then
        -- Start over a building it would start in.
        p.placed = true
        p.alt = math.max(p.alt, (frame:roof(p.lon, p.lat) or 0) + ROOF_GAP)
    end
    if p.settle > 0 then
        -- Read where the last ground was read: a change there is finer terrain, not a slope.
        local finer = ground_at(p.ground_lon, p.ground_lat)
        if finer then p.alt = p.alt + finer - p.ground end
        p.settle = p.settle - dt
    end
    p.ground_lon, p.ground_lat = p.lon, p.lat
    local ground = ground_at(p.lon, p.lat)
    if ground then p.ground = ground end
    local lon0, lat0, alt0 = p.lon, p.lat, p.alt
    local pushed = M.step(p, dt, p.ground)
    if walls then slide(p, dt, frame, body, lon0, lat0, alt0) end
    if pushed and not p.warned then
        p.warned = true
        return "terrain, pull up"
    elseif p.alt > p.ground + 3 * M.CLEARANCE then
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
    local body = spec.body or 4
    spec.step = spec.step or function(p, dt, ground_at, frame) return step(p, dt, ground_at, frame, body) end
    spec.pose = spec.pose or pose
    -- The dials show all its line says.
    if not spec.hud then spec.hud, spec.note = hud, spec.note or function() end end
    spec.hint = spec.hint or "the map's keys fly and look around, K J nose (? lists them), f stop"
    return spec
end

return M
