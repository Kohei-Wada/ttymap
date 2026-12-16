-- tps.flight — arcade flight: speed, heading and altitude, steered by
-- key presses. No stall, no wind. A turn or climb holds while presses keep
-- coming and the plane levels out on its own once they stop; where the
-- terminal sends key releases, it holds while the key is down and levels
-- out once it is let go.

local M = {}

M.MIN_SPEED, M.MAX_SPEED = 40, 1400
-- Throttle steps: SPEED_STEP a press up to CRUISE, FAST_STEP above it.
M.SPEED_STEP, M.CRUISE, M.FAST_STEP = 10, 250, 50
-- How each plane handles: the most it banks and pitches and how much
-- a press adds, the degrees a second it turns at full bank, the seconds
-- its attitude and speed take to follow, the speed it starts at, and the
-- most metres above the sea it climbs to.
M.AIRLINER = {
    max_bank = 45, bank_step = 15, max_pitch = 20, pitch_step = 5,
    turn_rate = 20, attitude_tau = 0.3, speed_tau = 1.5, start_speed = 80,
    ceiling = 12000,
}
M.FIGHTER = {
    max_bank = 75, bank_step = 25, max_pitch = 40, pitch_step = 10,
    turn_rate = 45, attitude_tau = 0.15, speed_tau = 0.5, start_speed = 250,
    ceiling = 15000,
}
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

-- A `plane` (M.AIRLINER, M.FIGHTER) at `speed`, its start speed if nil.
function M.new(plane, lon, lat, alt, heading, speed)
    speed = speed or plane.start_speed
    return {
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
        local fast = sign > 0 and p.target_speed >= M.CRUISE or sign < 0 and p.target_speed > M.CRUISE
        local step = fast and M.FAST_STEP or M.SPEED_STEP
        p.target_speed = clamp(p.target_speed + sign * step, M.MIN_SPEED, M.MAX_SPEED)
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
    p.bank = ease(p.bank, p.bank_in, dt, plane.attitude_tau)
    p.pitch = ease(p.pitch, p.pitch_in, dt, plane.attitude_tau)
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

return M
