-- tps.approach — a replayed approach into Haneda RWY 34L: a base leg,
-- a 3°/s left turn onto a 12 km final, a 3° glide slope at 75 m/s,
-- and the roll-out on the runway.

local flight = require("plugin.tps.plane")

local M = {}

local RWY = { lon = 139.7856418, lat = 35.5366291, course = 330.2, elev = 6 }
local SPEED, FINAL, GLIDE = 75, 12000, 3
local TURN_RATE, BASE_T, ROLL_T = 3, 40, 12
local TURN_T = 90 / TURN_RATE
local FINAL_T = FINAL / SPEED
local BANK = 25

M.DURATION = BASE_T + TURN_T + FINAL_T + ROLL_T

-- The pose `t` seconds in: lon, lat, alt (metres above the sea),
-- heading, pitch, roll.
function M.at(t)
    t = math.max(0, math.min(t, M.DURATION))
    local move = flight.move
    local f_lon, f_lat = move(RWY.lon, RWY.lat, RWY.course + 180, FINAL)
    local radius = SPEED / math.rad(TURN_RATE)
    local p = { pitch = -GLIDE, roll = 0 }
    local to_go
    if t >= BASE_T + TURN_T + FINAL_T then
        local s = t - BASE_T - TURN_T - FINAL_T
        -- Slowing evenly to a stop on the runway.
        local d = SPEED * s - SPEED / (2 * ROLL_T) * s * s
        p.lon, p.lat = move(RWY.lon, RWY.lat, RWY.course, d)
        p.heading, p.alt, p.pitch = RWY.course, RWY.elev, 0
        return p
    elseif t >= BASE_T + TURN_T then
        local s = (t - BASE_T - TURN_T) * SPEED
        p.lon, p.lat = move(f_lon, f_lat, RWY.course, s)
        p.heading, to_go = RWY.course, FINAL - s
    else
        -- The turn's center lies left of where the final starts.
        local c_lon, c_lat = move(f_lon, f_lat, RWY.course - 90, radius)
        if t >= BASE_T then
            local a = (t - BASE_T) * TURN_RATE
            p.lon, p.lat = move(c_lon, c_lat, RWY.course + 180 - a, radius)
            p.heading, p.roll = RWY.course + 90 - a, -BANK
        else
            local b_lon, b_lat = move(c_lon, c_lat, RWY.course + 180, radius)
            p.lon, p.lat = move(b_lon, b_lat, RWY.course - 90, (BASE_T - t) * SPEED)
            p.heading = RWY.course + 90
        end
        to_go = FINAL + (BASE_T + TURN_T - t) * SPEED
    end
    p.heading = p.heading % 360
    p.alt = RWY.elev + math.min(to_go * math.tan(math.rad(GLIDE)), 760)
    if to_go * math.tan(math.rad(GLIDE)) > 760 then p.pitch = 0 end
    return p
end

-- The approach flown by the aircraft `base` (the airliner): it takes no
-- keys, and stops once it has rolled out.
function M.aircraft(base)
    local a = {}
    for k, v in pairs(base) do a[k] = v end
    a.name = "Haneda approach demo"
    a.scripted = true
    a.keys = {}
    a.hint = "Haneda 34L approach (zoom keys move the camera, < > ( ) look, f stop)"
    a.start = function() return { t = 0 } end
    a.step = function(c, dt)
        c.t = c.t + dt
        if c.t >= M.DURATION then c.ended = "landed" end
    end
    a.pose = function(c) return M.at(c.t) end
    a.note = nil
    a.hud = function(c)
        local p = M.at(c.t)
        return string.format("Haneda 34L  alt %4.0f m  hdg %03.0f", p.alt, p.heading)
    end
    return a
end

return M
