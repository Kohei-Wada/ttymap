-- plugin.tps.camera — the chase camera: where it stands behind the
-- aircraft, what it keeps clear of, how it turns, and the look around.

local plane = require("plugin.tps.plane")

local M = {}

-- Degrees the camera looks down at the aircraft.
local LOOK_DOWN = 15
-- Seconds the camera takes to swing behind the aircraft after a turn.
local SWING = 0.5
-- Cells the chase camera keeps between the aircraft and the map's edges.
local MARGIN = 3
-- The map's turn and pitch keys swing the look round the aircraft and up
-- or down: `rate` degrees a second while held, LOOK_STEP degrees a press,
-- over the first LOOK_TAP seconds of a hold or eased over LOOK_EASE where
-- no releases come.
local LOOK_STEP, LOOK_TAP, LOOK_EASE = 5, 0.2, 0.1
local LOOK = { turn = { rate = 90 }, tilt = { rate = 50 } }
-- The chase camera looks 80 degrees down at most and LOOK_UP degrees up
-- at the aircraft at most: a little past level, where the sky fills the
-- view and the horizon stays at its foot. It stands as an eye, EYE_CLEAR m
-- over the ground at least (as high as the aircraft's own eye where that
-- is lower), and keeps the aircraft ROW of the way down.
local LOOK_UP, EYE_CLEAR, ROW = 5, 2, 0.75
-- Seconds the chase camera takes to come in front of a building behind
-- the aircraft and to stand back again once it is passed, and the least
-- share of its distance it keeps.
local PULL_IN, PULL_OUT, MIN_PULL = 0.25, 0.5, 0.1
local function clamp_tilt(t) return math.max(LOOK_DOWN - 80, math.min(LOOK_DOWN + LOOK_UP, t)) end
-- High up the camera looks down at least DIP_MARGIN past the horizon's
-- dip, so the earth stays in view, up to FAR_DOWN, where far out the
-- earth shows under the aircraft.
local EARTH_R, DIP_MARGIN, FAR_DOWN = 6371000, 10, 86
local function base_look_down(height)
    local dip = math.deg(math.acos(EARTH_R / (EARTH_R + math.max(0, height))))
    return math.min(FAR_DOWN, math.max(LOOK_DOWN, dip + DIP_MARGIN))
end

local move = plane.move

-- Degrees down the middle of the chase camera's view looks, standing
-- `back` m behind the aircraft along `heading` and `rise` m over it:
-- nearest `want` that keeps the turned aircraft `MARGIN` cells inside
-- the map's top and bottom; where it cannot, nearest `want` that cuts
-- off both its ends.
local function fit(frame, s, p, back, rise, heading, want)
    local eye = frame:eye()
    if not eye then return want end
    local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
    local half = math.deg(math.atan(2 * frame:area_height() - 4 * MARGIN, f))
    local sr, cr = math.sin(math.rad(p.roll)), math.cos(math.rad(p.roll))
    local sp, cp = math.sin(math.rad(p.pitch)), math.cos(math.rad(p.pitch))
    local d = math.rad(p.heading - heading)
    local sd, cd = math.sin(d), math.cos(d)
    local lo, hi = -math.huge, math.huge
    for _, c in ipairs(s.kind.corners) do
        local x = c[1] * cr + c[3] * sr
        local z = -c[1] * sr + c[3] * cr
        local y = c[2] * cp - z * sp
        z = c[2] * sp + z * cp
        y = -x * sd + y * cd
        local down = math.deg(math.atan(rise - z, back + y))
        lo, hi = math.max(lo, down - half), math.min(hi, down + half)
    end
    if lo > hi then
        lo, hi = hi, lo
    end
    return math.max(lo, math.min(want, hi))
end

-- Metres of the `run` wanted back along `bearing` from `lon, lat` at `alt`
-- that an eye can stand clear of the buildings, ROOM m short of a wall. A
-- deck is none: `stand` puts the eye over or under it.
local ROOM, DECK_CLEAR = 2, 0.5
local function room(lon, lat, alt, bearing, run, rise)
    local gone = 0
    for _ = 1, 8 do
        local slon, slat = move(lon, lat, bearing, gone)
        local line = alt + rise * gone / run
        local d, top = ttymap.world.wall(slon, slat, line, bearing, run - gone, { width = 2 * ROOM })
        if not d then return run end
        gone = gone + d
        local dlon, dlat = move(lon, lat, bearing, gone)
        local deck = ttymap.world.deck(dlon, dlat, top + DECK_CLEAR)
        if not deck or math.abs(deck - top) > DECK_CLEAR then return math.max(0, gone - ROOM) end
        gone = gone + 1
        if gone >= run then return run end
    end
    return math.max(0, gone - ROOM)
end

-- The tops of the decks at `lon, lat`, highest first.
local function decks(lon, lat)
    local tops, top = {}, ttymap.world.deck(lon, lat)
    while top and #tops < 4 do
        tops[#tops + 1] = top
        top = ttymap.world.deck(lon, lat, top - 0.01)
    end
    return tops
end

-- What an eye `back` m behind `at` along `heading` stands on and under,
-- followed from the aircraft in steps of at least STEP m, at most STEPS:
-- the floor is the ground, roof or deck nearest in height to the one
-- before, a deck only where its slab is not over that; the ceiling the
-- underside of a deck over the aircraft, nearest the one before while it
-- goes on. There, below the ceiling, whatever the eye at `alt` is over
-- is floor too. In a tunnel from the floor before, its floor is the
-- floor and its roof the ceiling.
local STEP, STEPS = 2, 16
-- Metres from a tunnel's floor to its roof, as `ttymap.world` has it, and
-- how far over the floor before a tunnel's is looked for.
local TUNNEL_ROOF, TUNNEL_REACH = 5, 1.2
local function stand(at, heading, back, alt)
    local fallback = ttymap.world.elevation(at.lon, at.lat) or 0
    local floor, ceiling = at.alt, nil
    local n = math.min(STEPS, math.ceil(back / STEP))
    local all
    for i = 0, n do
        local lon, lat = move(at.lon, at.lat, heading, n > 0 and -back * i / n or 0)
        local bore = ttymap.world.tunnel(lon, lat, floor + TUNNEL_REACH)
        local ground, roof, tops =
            ttymap.world.elevation(lon, lat) or fallback, ttymap.world.roof(lon, lat), decks(lon, lat)
        if bore then
            ground, roof, tops = bore, nil, {}
        end
        local best = ground
        if roof and math.abs(roof - floor) < math.abs(best - floor) then best = roof end
        for _, t in ipairs(tops) do
            if t - plane.DECK_DEPTH <= floor and math.abs(t - floor) < math.abs(best - floor) then best = t end
        end
        local over
        for _, t in ipairs(tops) do
            local u = t - plane.DECK_DEPTH
            if u > best then
                if i == 0 and u > at.alt and (not over or u < over) then over = u end
                if i > 0 and ceiling and (not over or math.abs(u - ceiling) < math.abs(over - ceiling)) then
                    over = u
                end
            end
        end
        if bore then over = bore + TUNNEL_ROOF end
        floor, ceiling = best, over
        all = { ground, roof or ground, table.unpack(tops) }
    end
    ceiling = ceiling or math.huge
    for _, h in ipairs(all) do
        if h <= alt and h < ceiling then floor = math.max(floor, h) end
    end
    return floor, ceiling
end

-- What the camera turns round, at what distance, from which heading,
-- how many degrees down at it it wants to look, and how far down the
-- view it puts it. In the cockpit it
-- turns round the aircraft's eye at no distance, so it looks out from
-- there. An aircraft with `look` aims it; else it swings behind the
-- aircraft, looks down past the horizon high up, and the look keys turn
-- and tilt it, in the cockpit with the nose. A `level` aircraft's cockpit
-- looks level with its nose, the horizon in the middle of the view.
local function aim(s, p, dt)
    local a = s.kind.aircraft
    local at, dist = { lon = p.lon, lat = p.lat, alt = p.alt }, a.chase[s.chase]
    if s.cockpit then
        at.lon, at.lat = move(p.lon, p.lat, p.heading, a.eye[1])
        at.alt, dist = p.alt + a.eye[2], 0
    end
    if a.look then
        local heading, pitch = a.look(s.craft)
        return at, dist, heading, 90 - pitch, 0.5
    end
    if s.cockpit or not s.cam_heading then s.cam_heading = p.heading end
    local k = 1 - math.exp(-math.min(dt, 0.2) / SWING)
    local d = (p.heading - s.cam_heading + 180) % 360 - 180
    s.cam_heading = (s.cam_heading + d * k) % 360
    local base = base_look_down(p.alt - (ttymap.world.elevation(p.lon, p.lat) or 0))
    local down, row = base - s.tilt, ROW
    if s.cockpit and a.level then
        down, row = -s.tilt - p.pitch, 0.5
    elseif s.cockpit then
        down = down - p.pitch
        -- No aircraft to leave room for: looking down for the earth, the
        -- cockpit comes to put it in the middle.
        row = ROW + (0.5 - ROW) * (base - LOOK_DOWN) / (FAR_DOWN - LOOK_DOWN)
    else
        -- No lower than LOOK_UP degrees under the aircraft.
        s.lift_most = math.max(0, down + LOOK_UP)
        down = down - math.min(s.lift, s.lift_most)
    end
    return at, dist, (s.cam_heading + s.turn) % 360, math.min(math.max(80, base), down), row
end

-- In orbit the chase camera stands lower and looks higher while the
-- picked satellite is ahead, within FOLLOW m and over AIM_ROW of the way
-- down the view: it keeps it there, unless the look keys turn the look
-- or tilt it down, or it would have to look more than LOOK_UP degrees up
-- at the aircraft.
local FOLLOW, AIM_ROW = 1000000, 0.2
local function lift(s, frame, lon, lat, alt, heading, down, dt)
    local want = 0
    local e, n, u
    if s.craft.moves == plane and s.turn == 0 and s.tilt >= 0 then
        e, n, u = plane.sight(s.craft, lon, lat, alt)
    end
    ---@cast n number set with e
    ---@cast u number set with e
    local eye = frame:eye()
    local h = math.rad(heading)
    if eye and e and e * math.sin(h) + n * math.cos(h) > 0 and math.sqrt(e * e + n * n + u * u) < FOLLOW then
        local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
        local top = down - math.deg(math.atan((0.5 - AIM_ROW) * 4 * frame:area_height(), f))
        local below = -math.deg(math.atan(u, math.sqrt(e * e + n * n)))
        want = math.max(0, s.lift + top - below)
        -- Where no look up brings it in, the line says where it is.
        if want > s.lift_most then want = 0 end
    end
    s.lift = s.lift + (want - s.lift) * (1 - math.exp(-math.min(dt, 0.2) / SWING))
end

-- The camera: it turns round what `aim` gives at its distance, comes in
-- front of a wall behind, swings round over the ground and roofs where
-- it would stand below them, and looks back at the aircraft from where
-- it ends up, the aircraft as far down the view as `aim` says, lower or
-- higher only as far as keeps all of it in view.
local function chase(s, frame, p, dt)
    local at, dist, heading, down, row = aim(s, p, dt)
    local run = dist * math.cos(math.rad(down))
    if run > 0 then
        local up = dist * math.sin(math.rad(down))
        local pull = math.max(MIN_PULL, room(at.lon, at.lat, at.alt, heading + 180, run, up) / run)
        -- In over PULL_IN seconds to keep out of a wall, back out over PULL_OUT.
        local tau = s.pull and pull < s.pull and PULL_IN or PULL_OUT
        s.pull = s.pull and s.pull + (1 - math.exp(-math.min(dt, 0.2) / tau)) * (pull - s.pull) or pull
        dist = dist * s.pull
    end
    local back, rise = dist * math.cos(math.rad(down)), dist * math.sin(math.rad(down))
    -- No higher over what the aircraft is on than its own eye needs.
    local clear = math.max(0, math.min(EYE_CLEAR, at.alt - stand(at, heading, 0, at.alt)))
    local lon, lat = move(at.lon, at.lat, heading, -back)
    local under, top = stand(at, heading, back, at.alt + rise)
    if at.alt + rise < under + clear then
        rise = math.min(dist, under + clear - at.alt)
        back = math.sqrt(dist * dist - rise * rise)
        lon, lat = move(at.lon, at.lat, heading, -back)
        under, top = stand(at, heading, back, at.alt + rise)
    end
    local eye_alt = math.min(math.max(at.alt + rise, under + clear), top - DECK_CLEAR)
    if dist > 0 then down = math.deg(math.atan(eye_alt - at.alt, back)) end
    local eye = frame:eye()
    if eye then
        local f = frame:area_width() / math.tan(math.rad(eye.fov / 2))
        down = down - math.deg(math.atan((row - 0.5) * 4 * frame:area_height(), f))
    end
    if not s.cockpit then
        down = fit(frame, s, p, back, eye_alt - p.alt, heading, down)
        lift(s, frame, lon, lat, eye_alt, heading, down, dt)
    end
    s.follower:set({
        lon = lon,
        lat = lat,
        alt = eye_alt,
        sea = true,
        eye = true,
        heading = heading,
        pitch = math.max(0, math.min(150, 90 - down)),
        mode = "3d",
    })
end

-- A look key of `axis` and `sign` (+1 right, up) went down where releases come.
local function look_down(l, sign)
    if l.down[sign] then return end
    l.down[sign] = true
    l.sign, l.age = sign, 0
end

-- The other key takes over if it is down; a tap finishes its step.
local function look_up(l, sign)
    if not l.down[sign] then return end
    l.down[sign] = nil
    if l.down[-sign] then
        l.sign, l.age = -sign, LOOK_TAP
    end
end

-- Degrees `l` moves the look in `dt` seconds.
local function looked(l, rate, dt)
    local by = 0
    if l.sign ~= 0 then
        local before = l.age
        l.age = l.age + dt
        local slow = math.max(0, math.min(l.age, LOOK_TAP) - before)
        local fast = next(l.down) and math.max(0, l.age - math.max(before, LOOK_TAP)) or 0
        by = l.sign * (slow * LOOK_STEP / LOOK_TAP + fast * rate)
        if l.age >= LOOK_TAP and not next(l.down) then l.sign = 0 end
    end
    if l.queued ~= 0 then
        local q = l.queued * (1 - math.exp(-math.min(dt, 0.2) / LOOK_EASE))
        if math.abs(l.queued - q) < 0.05 then q = l.queued end
        l.queued = l.queued - q
        by = by + q
    end
    return by
end

local function look(s, dt)
    local looking = false
    for axis, spec in pairs(LOOK) do
        local l = s.look[axis]
        local by = looked(l, spec.rate, dt)
        if by ~= 0 or next(l.down) then
            looking = true
            if axis == "turn" then
                s.turn = (s.turn + by + 180) % 360 - 180
            else
                s.tilt = clamp_tilt(s.tilt + by)
            end
        end
    end
    if looking then
        s.dragged, s.back = s.clock, false
    end
end

M.LOOK, M.LOOK_STEP, M.SWING = LOOK, LOOK_STEP, SWING
M.clamp_tilt, M.look_down, M.look_up = clamp_tilt, look_down, look_up
M.chase, M.look = chase, look

return M
