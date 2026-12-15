-- tps.flight — arcade flight: speed, heading and altitude, steered by
-- key presses. No stall, no wind. A terminal sends presses and their
-- repeats but no releases, so a turn or climb holds while presses keep
-- coming and the plane levels out on its own once they stop.

local M = {}

M.MIN_SPEED, M.MAX_SPEED = 40, 1400
-- Throttle steps: SPEED_STEP a press up to CRUISE, FAST_STEP above it.
M.SPEED_STEP, M.CRUISE, M.FAST_STEP = 10, 250, 50
M.MAX_BANK, M.BANK_STEP = 45, 15
M.MAX_PITCH, M.PITCH_STEP = 20, 5
-- Degrees a second the plane turns at full bank.
M.TURN_RATE = 20
-- Lowest height over the ground; below it the plane is pushed up and
-- pulls up.
M.CLEARANCE = 15
M.PULL_UP = 10
M.CEILING = 9000
-- Seconds a press holds before the plane starts to level out.
M.HOLD = 1.0
local LEVEL_TAU, ATTITUDE_TAU, SPEED_TAU = 1.0, 0.3, 1.5
local MAX_DT = 0.2
local R = 6378137.0

function M.new(lon, lat, alt, heading, speed)
    return {
        lon = lon, lat = lat, alt = alt, heading = heading % 360,
        speed = speed or 80, target_speed = speed or 80,
        bank = 0, pitch = 0,
        bank_in = 0, pitch_in = 0,
        bank_age = math.huge, pitch_age = math.huge,
    }
end

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end

-- One key press: `what` is "turn" (+1 right), "climb" (+1 up) or
-- "throttle" (+1 faster).
function M.press(p, what, sign)
    if what == "turn" then
        p.bank_in = clamp(p.bank_in + sign * M.BANK_STEP, -M.MAX_BANK, M.MAX_BANK)
        p.bank_age = 0
    elseif what == "climb" then
        p.pitch_in = clamp(p.pitch_in + sign * M.PITCH_STEP, -M.MAX_PITCH, M.MAX_PITCH)
        p.pitch_age = 0
    elseif what == "throttle" then
        local fast = sign > 0 and p.target_speed >= M.CRUISE or sign < 0 and p.target_speed > M.CRUISE
        local step = fast and M.FAST_STEP or M.SPEED_STEP
        p.target_speed = clamp(p.target_speed + sign * step, M.MIN_SPEED, M.MAX_SPEED)
    end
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
    if p.bank_age > M.HOLD then p.bank_in = ease(p.bank_in, 0, dt, LEVEL_TAU) end
    if p.pitch_age > M.HOLD then p.pitch_in = ease(p.pitch_in, 0, dt, LEVEL_TAU) end
    p.bank = ease(p.bank, p.bank_in, dt, ATTITUDE_TAU)
    p.pitch = ease(p.pitch, p.pitch_in, dt, ATTITUDE_TAU)
    p.speed = ease(p.speed, p.target_speed, dt, SPEED_TAU)

    local rate = M.TURN_RATE * math.tan(math.rad(p.bank)) / math.tan(math.rad(M.MAX_BANK))
    p.heading = (p.heading + rate * dt) % 360
    local pr = math.rad(p.pitch)
    p.lon, p.lat = M.move(p.lon, p.lat, p.heading, p.speed * math.cos(pr) * dt)
    if p.lon > 180 then p.lon = p.lon - 360 elseif p.lon < -180 then p.lon = p.lon + 360 end
    p.alt = math.min(p.alt + p.speed * math.sin(pr) * dt, M.CEILING)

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
