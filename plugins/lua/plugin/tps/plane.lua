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
-- where it was put and its least speed rises with the height (HIGH_TAU),
-- `orbit_above`, the metres above the sea over which `toggle` puts it in
-- orbit: gravity alone moves it, round the turning earth, and each press
-- pushes it by `speed_step` along its path or NUDGE across or over it,
-- and `speed_reach`: out of orbit above `orbit_above`, its top speed
-- grows by `max_speed` for every `speed_reach` metres higher.

local M = {}

-- Lowest height over the ground; below it the plane is pushed up and
-- pulls up. Over water it keeps its own lowest point, as it is banked
-- and pitched, WATER_GAP m over the water and skims level; from there
-- onto land it climbs to CLEARANCE as a PULL_UP degree climb would.
M.CLEARANCE = 15
M.WATER_GAP = 1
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
        lon = lon,
        lat = lat,
        alt = alt,
        heading = heading % 360,
        speed = speed,
        target_speed = speed,
        bank = 0,
        pitch = 0,
        bank_in = 0,
        pitch_in = 0,
        bank_age = math.huge,
        pitch_age = math.huge,
        down = { turn = {}, climb = {} },
        gamma = 0,
        dv = { 0, 0, 0 },
    }
end

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end

-- The top speed of `plane` at `alt` metres above the sea, out of orbit.
function M.top(plane, alt)
    local over = plane.speed_reach and plane.orbit_above and alt - plane.orbit_above or 0
    return over > 0 and plane.max_speed * (1 + over / plane.speed_reach) or plane.max_speed
end

local function in_orbit(p) return p.orbiting and p.plane.orbit_above and p.alt > p.plane.orbit_above end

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
    local axis = ({ throttle = 1, turn = 2, climb = 3 })[what]
    if axis and in_orbit(p) then
        p.dv[axis] = p.dv[axis] + sign * (axis == 1 and plane.speed_step or M.NUDGE)
    elseif what == "turn" then
        p.bank_in = clamp(p.bank_in + sign * plane.bank_step, -plane.max_bank, plane.max_bank)
        p.bank_age = 0
    elseif what == "climb" then
        p.pitch_in = clamp(p.pitch_in + sign * plane.pitch_step, -plane.max_pitch, plane.max_pitch)
        p.pitch_age = 0
    elseif what == "throttle" then
        local cruise, top = plane.cruise, M.top(plane, p.alt)
        local fast = sign > 0 and p.target_speed >= cruise or sign < 0 and p.target_speed > cruise
        local step = fast and plane.fast_step or plane.speed_step
        if fast and top > plane.max_speed then step = step * top / plane.max_speed end
        p.target_speed = clamp(p.target_speed + sign * step, plane.min_speed, top)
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

-- Move `metres` along `bearing` degrees from `lon, lat`, `alt` metres
-- above the sea (0 if nil).
function M.move(lon, lat, bearing, metres, alt)
    local b, r = math.rad(bearing), R + math.max(0, alt or 0)
    local dlat = metres * math.cos(b) / r
    local dlon = metres * math.sin(b) / (r * math.cos(math.rad(lat)))
    return lon + math.deg(dlon), lat + math.deg(dlat)
end

local function ease(x, to, dt, tau) return x + (to - x) * (1 - math.exp(-dt / tau)) end

-- Age the presses by `dt` and ease the attitude after them; the nose
-- levels out too unless `hold_nose`.
local function attitude(p, dt, hold_nose)
    p.bank_age, p.pitch_age = p.bank_age + dt, p.pitch_age + dt
    for what, keys in pairs(p.down) do
        if next(keys) then
            for sign, t in pairs(keys) do
                keys[sign] = t + dt
            end
            if what == "turn" then
                p.bank_age = 0
            else
                p.pitch_age = 0
            end
        end
    end
    local plane = p.plane
    if p.bank_age > M.HOLD then p.bank_in = ease(p.bank_in, 0, dt, LEVEL_TAU) end
    if p.pitch_age > M.HOLD and not hold_nose then p.pitch_in = ease(p.pitch_in, 0, dt, LEVEL_TAU) end
    p.bank = ease(p.bank, p.bank_in, dt, plane.attitude_tau)
    p.pitch = ease(p.pitch, p.pitch_in, dt, plane.attitude_tau)
end

-- In orbit: the WGS-84 earth, turning, with its J2 bulge, as ttymap.sgp4
-- places satellites. A craft is a point and a velocity on axes turning
-- with the earth (x to 0 E on the equator, z to the north pole).
local GM, J2, OMEGA = 3.986004418e14, 1.08262668e-3, 7.2921158553e-5
local F = 1 / 298.257223563
local E2, B = F * (2 - F), R * (1 - F)
local EP2 = R * R / (B * B) - 1
-- m/s a press of h/l or K/J pushes it across or over its path: fine
-- enough to stop drifting within 10 m of a target in 10 s.
M.NUDGE = 1
-- Longest integration step in seconds.
local ORBIT_DT = 0.25

local function to_xyz(lon, lat, alt)
    local l, f = math.rad(lon), math.rad(lat)
    local n = R / math.sqrt(1 - E2 * math.sin(f) ^ 2)
    return (n + alt) * math.cos(f) * math.cos(l),
        (n + alt) * math.cos(f) * math.sin(l),
        (n * (1 - E2) + alt) * math.sin(f)
end

-- Bowring's closed form, as ttymap.sgp4 has it.
local function to_lla(x, y, z)
    local q = math.sqrt(x * x + y * y)
    local t = math.atan(z * R, q * B)
    local f = math.atan(z + EP2 * B * math.sin(t) ^ 3, q - E2 * R * math.cos(t) ^ 3)
    local sf, cf = math.sin(f), math.cos(f)
    return math.deg(math.atan(y, x)), math.deg(f), q * cf + z * sf - R * math.sqrt(1 - E2 * sf * sf)
end

-- East, north and up at `lon, lat`, each { x, y, z }.
local function enu(lon, lat)
    local l, f = math.rad(lon), math.rad(lat)
    local sl, cl, sf, cf = math.sin(l), math.cos(l), math.sin(f), math.cos(f)
    return { -sl, cl, 0 }, { -sf * cl, -sf * sl, cf }, { cf * cl, cf * sl, sf }
end

-- Gravity, and what the earth's turning adds on turning axes, plus `push`.
local function accel(s, push)
    local x, y, z = s[1], s[2], s[3]
    local r2 = x * x + y * y + z * z
    local k = -GM / (r2 * math.sqrt(r2))
    local j, zz = 1.5 * J2 * R * R / r2, 5 * z * z / r2
    local kxy = k * (1 + j * (1 - zz))
    return s[4],
        s[5],
        s[6],
        kxy * x + 2 * OMEGA * s[5] + OMEGA * OMEGA * x + push[1],
        kxy * y - 2 * OMEGA * s[4] + OMEGA * OMEGA * y + push[2],
        k * z * (1 + j * (3 - zz)) + push[3]
end

local function rk4(s, h, push)
    local function at(d, c)
        local t = {}
        for i = 1, 6 do
            t[i] = s[i] + d[i] * c
        end
        return t
    end
    local k1 = { accel(s, push) }
    local k2 = { accel(at(k1, h / 2), push) }
    local k3 = { accel(at(k2, h / 2), push) }
    local k4 = { accel(at(k3, h), push) }
    for i = 1, 6 do
        s[i] = s[i] + h / 6 * (k1[i] + 2 * k2[i] + 2 * k3[i] + k4[i])
    end
end

-- Where `p` is and how it moves over the ground, from its orbit.
local function read_orbit(p)
    local o = p.orbit
    p.lon, p.lat, p.alt = to_lla(o[1], o[2], o[3])
    local e, n, u = enu(p.lon, p.lat)
    local ve = o[4] * e[1] + o[5] * e[2]
    local vn = o[4] * n[1] + o[5] * n[2] + o[6] * n[3]
    local vu = o[4] * u[1] + o[5] * u[2] + o[6] * u[3]
    p.heading = math.deg(math.atan(ve, vn)) % 360
    p.speed = math.sqrt(ve * ve + vn * vn + vu * vu)
    p.gamma = math.deg(math.atan(vu, math.sqrt(ve * ve + vn * vn)))
end

local function enter_orbit(p)
    local x, y, z = to_xyz(p.lon, p.lat, p.alt)
    local e, n, u = enu(p.lon, p.lat)
    local h, g = math.rad(p.heading), math.rad(p.pitch)
    local ve, vn, vu = p.speed * math.cos(g) * math.sin(h), p.speed * math.cos(g) * math.cos(h), p.speed * math.sin(g)
    p.orbit = { x, y, z }
    for i = 1, 3 do
        p.orbit[3 + i] = ve * e[i] + vn * n[i] + vu * u[i]
    end
    -- The nose from here on is a push off its path, which it holds.
    p.gamma, p.pitch, p.pitch_in = p.pitch, 0, 0
end

local function leave_orbit(p)
    p.orbit, p.orbiting, p.dv = nil, nil, { 0, 0, 0 }
    p.pitch, p.pitch_in = p.gamma + p.pitch, p.gamma + p.pitch
    p.target_speed = clamp(p.speed, p.plane.min_speed, M.top(p.plane, p.alt))
end

-- Into orbit, or out of it into free flight, from where it is and as it
-- moves. Returns why not where it cannot: low down, or not able to.
function M.toggle(p)
    local above = p.plane.orbit_above
    if not above then return "no orbit for this aircraft" end
    if p.orbiting then
        if p.orbit then
            leave_orbit(p)
        else
            p.orbiting = nil
        end
    elseif p.alt > above then
        p.orbiting = true
    else
        return string.format("orbit only over %d km", math.floor(above / 1000 + 0.5))
    end
end

local function orbit(p, dt)
    if not p.orbit then enter_orbit(p) end
    if dt <= 0 then return false end
    local plane = p.plane
    attitude(p, dt, false)
    local k = 1 - math.exp(-dt / plane.speed_tau)
    local dv = { p.dv[1] * k / dt, p.dv[2] * k / dt, p.dv[3] * k / dt }
    for i = 1, 3 do
        p.dv[i] = p.dv[i] * (1 - k)
    end
    local steps = math.ceil(dt / ORBIT_DT)
    local h = dt / steps
    local o = p.orbit
    for _ = 1, steps do
        local lon, lat = to_lla(o[1], o[2], o[3])
        local e, n, u = enu(lon, lat)
        -- It pushes along, right of and over its path in space, not over the turning ground.
        local w = { o[4] - OMEGA * o[2], o[5] + OMEGA * o[1], o[6] }
        local ve = w[1] * e[1] + w[2] * e[2]
        local vn = w[1] * n[1] + w[2] * n[2] + w[3] * n[3]
        local flat = math.max(1e-9, math.sqrt(ve * ve + vn * vn))
        local v = math.max(1e-9, math.sqrt(w[1] ^ 2 + w[2] ^ 2 + w[3] ^ 2))
        local push = {}
        for i = 1, 3 do
            push[i] = dv[2] * (vn * e[i] - ve * n[i]) / flat + dv[3] * u[i] + dv[1] * w[i] / v
        end
        rk4(o, h, push)
    end
    read_orbit(p)
    if p.alt <= plane.orbit_above then leave_orbit(p) end
    return false
end

local function sub(a, b) return { a[1] - b[1], a[2] - b[2], a[3] - b[3] } end
local function dot(a, b) return a[1] * b[1] + a[2] * b[2] + a[3] * b[3] end

local function sat_at(tle, t)
    local q = ttymap.sgp4.propagate(tle, t)
    return q and { to_xyz(q.lon, q.lat, q.alt) }
end

-- Where the satellite of `tle` is at unix seconds `t`, and `t`; when
-- nil, now to a fraction of a second: where it is between two whole seconds.
local function sat_when(tle, t)
    local at = sat_at(tle, t)
    if not at or t then return at, t end
    local s = os.time()
    local a, b = sat_at(tle, s), sat_at(tle, s + 1)
    if not (a and b) then return nil end
    local ab = sub(b, a)
    local ab2 = dot(ab, ab)
    -- One that stands over the ground (geostationary) is where it is at any fraction.
    return at, s + (ab2 > 0 and dot(sub(at, a), ab) / ab2 or 0)
end

-- Metres from `p`, in orbit, to the satellite of `tle` at unix seconds
-- `t` (now when nil), and the metres a second they close.
function M.closing(p, tle, t)
    local o = p.orbit
    local at
    if o then
        at, t = sat_when(tle, t)
    end
    if not at then return nil end
    local a, b = sat_at(tle, t - 0.5), sat_at(tle, t + 0.5)
    if not (a and b) then return nil end
    local d = sub(o, at)
    local v = sub({ o[4], o[5], o[6] }, sub(b, a))
    local r = math.sqrt(dot(d, d))
    return r, -dot(d, v) / math.max(r, 1e-9)
end

-- Metres the satellite of `tle` is ahead of `p`, in orbit, right of it
-- and over it, at unix seconds `t` (now when nil): along, across and
-- over its path in space, as its presses push it.
function M.offset(p, tle, t)
    local o = p.orbit
    local at = o and sat_when(tle, t)
    if not at then return nil end
    local lon, lat = to_lla(o[1], o[2], o[3])
    local e, n, u = enu(lon, lat)
    local w = { o[4] - OMEGA * o[2], o[5] + OMEGA * o[1], o[6] }
    local ve, vn = dot(w, e), dot(w, n)
    local flat = math.max(1e-9, math.sqrt(ve * ve + vn * vn))
    local right = { (vn * e[1] - ve * n[1]) / flat, (vn * e[2] - ve * n[2]) / flat, (vn * e[3] - ve * n[3]) / flat }
    -- Ahead square to the other two, so the three add up to the distance.
    local ahead =
        { u[2] * right[3] - u[3] * right[2], u[3] * right[1] - u[1] * right[3], u[1] * right[2] - u[2] * right[1] }
    local d = sub(at, o)
    return dot(d, ahead), dot(d, right), dot(d, u)
end

-- The satellite picked in the satellite plugin's panel, if it runs.
local function target()
    local sat = package.loaded["plugin.satellite"]
    return type(sat) == "table" and type(sat.target) == "function" and sat.target() or nil
end

-- Metres east, north and up from `lon, lat, alt` to the satellite
-- picked, while `p` is in orbit; nil otherwise.
function M.sight(p, lon, lat, alt)
    local sat = p.orbit and target()
    local at = sat and sat_when(sat.tle)
    if not at then return nil end
    local e, n, u = enu(lon, lat)
    local d = sub(at, { to_xyz(lon, lat, alt) })
    return dot(d, e), dot(d, n), dot(d, u)
end

local function metres(m)
    if m < 1000 then return string.format("%d m", math.floor(m + 0.5)) end
    return string.format(m < 100000 and "%.1f km" or "%.0f km", m / 1000)
end

local function rate(v)
    v = math.abs(v)
    if v >= 1000 then return string.format("%.1f km/s", v / 1000) end
    return string.format(v < 10 and "%.1f m/s" or "%.0f m/s", v)
end

-- In orbit, how far the picked satellite is, where (ahead or behind,
-- above or below, right or left) and how fast it comes, at unix seconds
-- `t` (now when nil).
function M.target_line(p, t)
    local sat = p.orbit and target()
    local r, c
    if sat then
        r, c = M.closing(p, sat.tle, t)
    end
    if not r then return nil end
    ---@cast sat table
    local ahead, right, up = M.offset(p, sat.tle, t)
    ---@cast ahead number
    ---@cast right number
    ---@cast up number
    return string.format(
        "%s %s, %s %s, %s %s, %s %s, %s %s",
        sat.name,
        metres(r),
        metres(math.abs(ahead)),
        ahead >= 0 and "ahead" or "behind",
        metres(math.abs(up)),
        up >= 0 and "above" or "below",
        metres(math.abs(right)),
        right >= 0 and "right" or "left",
        c >= 0 and "closing" or "opening",
        rate(c)
    )
end

-- Fly `dt` seconds over `ground` (metres above the sea under the plane,
-- nil when unknown: the sea), kept `clear(p)` m over it, in its attitude
-- after the step (CLEARANCE if nil). Returns true when the ground pushed it up.
function M.step(p, dt, ground, clear)
    local plane = p.plane
    if in_orbit(p) then return orbit(p, dt) end
    if p.orbit then leave_orbit(p) end
    p.orbiting = nil
    dt = math.min(dt, MAX_DT)
    local high = plane.hold_above and p.alt - math.max(ground or 0, 0) - plane.hold_above or 0
    attitude(p, dt, high > 0)
    -- Coming down from far out it slows with its top speed.
    p.target_speed = math.min(p.target_speed, M.top(plane, p.alt))
    local speed = p.target_speed
    if high > 0 then speed = math.max(speed, math.min(plane.max_speed, plane.min_speed + high / M.HIGH_TAU)) end
    p.speed = ease(p.speed, speed, dt, plane.speed_tau)

    local turn = plane.turn_rate * math.tan(math.rad(p.bank)) / math.tan(math.rad(plane.max_bank))
    p.heading = (p.heading + turn * dt) % 360
    local pr = math.rad(p.pitch)
    p.lon, p.lat = M.move(p.lon, p.lat, p.heading, p.speed * math.cos(pr) * dt, p.alt)
    if p.lon > 180 then
        p.lon = p.lon - 360
    elseif p.lon < -180 then
        p.lon = p.lon + 360
    end
    local alt = p.alt + p.speed * math.sin(pr) * dt
    if p.alt > plane.ceiling then
        local sink = math.max(SINK_MIN, (p.alt - plane.ceiling) / SINK_TAU)
        p.alt = math.max(plane.ceiling, math.min(alt, p.alt - sink * dt))
    else
        p.alt = math.min(alt, plane.ceiling)
    end

    local base = math.max(ground or 0, 0)
    local function floor() return base + (clear and clear(p) or M.CLEARANCE) end
    if p.alt < floor() then
        p.pitch = math.max(p.pitch, 0)
        -- Its nose coming up lowers its floor over water: never pushed down.
        p.alt = math.max(p.alt, floor())
        -- Over water it levels out and skims; over ground it pulls up.
        p.pitch_in, p.pitch_age = p.wet and math.max(p.pitch_in, 0) or M.PULL_UP, 0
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
    local p =
        M.new(handling, at.lon, at.lat, at.alt or at.ground + (handling.start_agl or START_AGL), at.heading, at.speed)
    if at.pitch then
        p.pitch, p.pitch_in = at.pitch, at.pitch
    end
    p.orbiting = at.orbit or nil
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

-- Metres a bridge deck's slab reaches under its top.
M.DECK_DEPTH = 2

local function deck(lon, lat, alt) return ttymap.world.deck(lon, lat, alt) or nil end

-- A height moved from `alt0` to `alt` at `lon, lat` kept `over` m over a
-- deck it was over and `under` m under its slab where it was under one,
-- or over it where that is lower than `least`; and whether a deck moved it.
function M.decks(lon, lat, alt0, alt, over, under, least)
    local was = math.max(alt0, alt) - over + 1
    local floor = deck(lon, lat, was)
    local above = deck(lon, lat, alt + under + M.DECK_DEPTH)
    if above and above > was and alt > above - M.DECK_DEPTH - under then
        if least and above - M.DECK_DEPTH - under < least then return above + over, true end
        return above - M.DECK_DEPTH - under, true
    end
    if floor and alt < floor + over then return floor + over, true end
    return alt, false
end

-- Move `p` (its `lon`, `lat`, a disc `width` m across at `alt` m above
-- the sea) `m` metres along `bearing` up to the first wall and on along
-- it. Returns the metres moved and the bearing along the last wall met.
function M.glide(p, alt, bearing, m, width)
    local gone, along, turns = 0, nil, 0
    while m >= 1e-3 and turns < 4 do
        turns = turns + 1
        local d, _, facing = ttymap.world.wall(p.lon, p.lat, alt, bearing, m, { width = width })
        if not d then
            p.lon, p.lat = M.move(p.lon, p.lat, bearing, m)
            return gone + m, along
        end
        ---@cast facing number set with d
        local off = math.rad(bearing - facing)
        if d < 0.01 and math.cos(off) >= 0 then
            -- Touching a wall it leaves or runs along, which hides the next: step off it and look again.
            p.lon, p.lat = M.move(p.lon, p.lat, facing, 0.05)
            d, _, facing = ttymap.world.wall(p.lon, p.lat, alt, bearing, m, { width = width })
            if not d or d < 0.01 and math.cos(math.rad(bearing - facing)) >= 0 then
                p.lon, p.lat = M.move(p.lon, p.lat, bearing, m)
                return gone + m, along
            end
            ---@cast facing number set with d
            off = math.rad(bearing - facing)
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
-- buildings, then keep the plane over the roof under it, and on a deck
-- with no room under it over `least`.
local function slide(p, dt, body, lon0, lat0, alt0, least)
    local dx = math.rad(p.lon - lon0) * R * math.cos(math.rad(lat0))
    local dy = math.rad(p.lat - lat0) * R
    local alt1 = p.alt
    p.lon, p.lat, p.alt = lon0, lat0, alt0
    local m, v = math.sqrt(dx * dx + dy * dy), alt1 - alt0
    local gone, along = M.glide(p, alt0 - WALL_BELOW, math.deg(math.atan(dx, dy)), m, body + 2 * SPARE)
    local roof = ttymap.world.roof(p.lon, p.lat)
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
    roof = ttymap.world.roof(p.lon, p.lat)
    if roof and p.alt < roof + ROOF_GAP then
        p.alt = roof + ROOF_GAP
        p.pitch_in = math.max(p.pitch_in, 0)
        if p.pitch < 0 then p.pitch = p.pitch * (1 - k) end
    end
    -- A deck is a roof from above and a ceiling from below.
    local alt, met = M.decks(p.lon, p.lat, alt0, p.alt, ROOF_GAP, ROOF_GAP, least)
    if met then
        local up = alt > p.alt and 1 or -1
        p.alt = alt
        p.pitch_in = up * math.max(up * p.pitch_in, 0)
        if up * p.pitch < 0 then p.pitch = p.pitch * (1 - k) end
    end
end

-- `floor(ground, pitch, roll)`: the least metres above the sea for the
-- origin of a model drawn with `lists` (its `segments` and `faces`, as
-- `ttymap.map.add_model` takes them), posed `pitch` and `roll` degrees as
-- the 3D view draws it, that keep its lowest point WATER_GAP m over water
-- at `ground` m above the sea (the sea if nil or under it). What is not a
-- point of three numbers is passed over.
function M.over_water(lists)
    local pts = {}
    for _, list in ipairs(lists) do
        for _, c in ipairs(list) do
            for i = 1, #c - 2, 3 do
                local x, y, z = c[i], c[i + 1], c[i + 2]
                if type(x) == "number" and type(y) == "number" and type(z) == "number" then
                    pts[#pts + 1] = { x, y, z }
                end
            end
        end
    end
    return function(ground, pitch, roll)
        local sp, cp = math.sin(math.rad(pitch)), math.cos(math.rad(pitch))
        local sr, cr = math.sin(math.rad(roll or 0)), math.cos(math.rad(roll or 0))
        local least = 0
        for _, c in ipairs(pts) do
            least = math.min(least, c[2] * sp + (c[3] * cr - c[1] * sr) * cp)
        end
        return math.max(ground or 0, 0) - least + M.WATER_GAP
    end
end

-- How many metres over the ground `p` keeps, as a function of its
-- attitude: low over water, CLEARANCE elsewhere.
local function clearance(p, dt, floor)
    local rise = p.speed * math.sin(math.rad(M.PULL_UP)) * math.min(dt, MAX_DT)
    p.wet = ttymap.world.water(p.lon, p.lat)
    p.lift = p.wet and 0 or math.min(M.CLEARANCE, (p.lift or M.CLEARANCE) + rise)
    return function() return math.max(p.lift, floor(0, p.pitch, p.bank)) end
end

local function step(p, dt, ground_at, body, floor)
    if not p.placed then
        -- Start over a building it would start in.
        p.placed = true
        p.alt = math.max(p.alt, (ttymap.world.roof(p.lon, p.lat) or 0) + ROOF_GAP)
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
    local clear = clearance(p, dt, floor)
    local pushed = M.step(p, dt, p.ground, clear)
    p.pressed = pushed
    if not p.orbit then slide(p, dt, body, lon0, lat0, alt0, math.max(p.ground or 0, 0) + clear()) end
    -- Skimming the water is no warning.
    if pushed and not p.warned and p.lift >= M.CLEARANCE then
        p.warned = true
        return "terrain, pull up"
    elseif p.alt > p.ground + 3 * M.CLEARANCE then
        p.warned = false
    end
end

local function pose(p)
    local pitch = p.orbit and p.gamma + p.pitch or p.pitch
    return {
        lon = p.lon,
        lat = p.lat,
        alt = p.alt,
        heading = p.heading,
        pitch = pitch,
        roll = p.bank,
        floor = p.pressed,
    }
end

-- Above `orbit_above`, whether it is in orbit or flies free, and in
-- orbit the target line.
local function space_line(p)
    if not (p.plane.orbit_above and p.alt > p.plane.orbit_above) then return nil end
    if not p.orbit then return "free flight" end
    local far = M.target_line(p)
    return far and "in orbit  " .. far or "in orbit"
end

local function hud(p)
    local line = string.format(
        "%3.0f km/h  alt %4.0f m (%4.0f over ground)  hdg %03.0f",
        p.speed * 3.6,
        p.alt,
        p.alt - p.ground,
        p.heading
    )
    local space = space_line(p)
    return space and line .. "  " .. space or line
end

local function note(p) return nil, space_line(p) end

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
    {
        id = "tps_left",
        label = "Flight: turn left",
        map = { "pan_left" },
        press = steer("turn", -1),
        release = let_go("turn", -1),
    },
    {
        id = "tps_right",
        label = "Flight: turn right",
        map = { "pan_right" },
        press = steer("turn", 1),
        release = let_go("turn", 1),
    },
    {
        id = "tps_climb",
        label = "Flight: nose up",
        key = { "K" },
        press = steer("climb", 1),
        release = let_go("climb", 1),
    },
    {
        id = "tps_descend",
        label = "Flight: nose down",
        key = { "J" },
        press = steer("climb", -1),
        release = let_go("climb", -1),
    },
    { id = "tps_faster", label = "Flight: speed up", map = { "pan_up" }, press = steer("throttle", 1) },
    { id = "tps_slower", label = "Flight: slow down", map = { "pan_down" }, press = steer("throttle", -1) },
}

-- The same keys, labelled also for orbit, where `h` `l` `K` `J` push,
-- and `o` into orbit and out. A label fits the help's 36 columns.
M.ORBIT_KEYS = {}
local PUSH = { tps_left = true, tps_right = true, tps_climb = true, tps_descend = true }
for i, k in ipairs(M.KEYS) do
    local copy = {}
    for name, v in pairs(k) do
        copy[name] = v
    end
    if PUSH[k.id] then copy.label = k.label .. " / push in orbit" end
    M.ORBIT_KEYS[i] = copy
end
M.ORBIT_KEYS[#M.ORBIT_KEYS + 1] = {
    id = "tps_orbit",
    label = "Flight: orbit on / off, over 100 km",
    key = { "o" },
    press = function(p)
        local why = M.toggle(p)
        if why then ttymap.notify("Flight: " .. why) end
    end,
}

-- `spec` with what a plane does filled in: how it starts, its keys, how
-- it flies, its pose and its HUD line.
function M.aircraft(spec)
    local handling = spec.handling
    spec.start = spec.start or function(at, old) return start(handling, at, old) end
    spec.keys = spec.keys or (handling.orbit_above and M.ORBIT_KEYS or M.KEYS)
    local body = spec.body or 4
    local floor = M.over_water({ spec.shape, spec.faces or {} })
    spec.step = spec.step or function(p, dt, ground_at) return step(p, dt, ground_at, body, floor) end
    spec.pose = spec.pose or pose
    -- The dials show all its line says.
    if not spec.hud then
        spec.hud, spec.note = hud, spec.note or note
    end
    spec.hint = spec.hint or "the map's keys fly and look around, K J nose (? lists them), f stop"
    return spec
end

return M
