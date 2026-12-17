-- plugin.tps.fleet — more planes than the user's, flown from outside
-- through the control socket: the same planes, physics and stick.
-- `aircraft` reads them all and the user's, `aircraft_add` and
-- `aircraft_remove` add and remove one, `stick` moves the stick of one:
-- held for some seconds, or an autopilot holding a heading, height or
-- speed until told otherwise. Nothing here keeps them off buildings.

local plane = require("plugin.tps.plane")

local M = {}

local list, by_id, count = {}, {}, 0
local current
-- The ground under the user's aircraft, read in the last frame.
local user_ground

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end
local function norm(d) return (d + 180) % 360 - 180 end
local function r1(x) return x and math.floor(x * 10 + 0.5) / 10 end

-- What a pilot can know of the buildings: the first one higher than it
-- within 2 km straight ahead, and the ground and roofs under points ahead.
local function look(f, p)
    if not f then return end
    local seen = {}
    local ok, d, top = pcall(function() return f:wall(p.lon, p.lat, p.alt, p.heading, 2000, { width = 30 }) end)
    if ok and d then seen.wall = { m = math.floor(d), top = math.floor(top) }
    elseif ok and d == false then seen.wall = false end
    seen.ahead = {}
    for _, m in ipairs({ 250, 500, 1000, 2000 }) do
        local lon, lat = plane.move(p.lon, p.lat, p.heading, m)
        local g = f:elevation(lon, lat)
        local rok, roof = pcall(function() return f:roof(lon, lat) end)
        local high = math.max(g or 0, rok and roof or 0)
        seen.ahead[#seen.ahead + 1] = { m = m, top = math.floor(high) }
    end
    return seen
end

local function read(a)
    local p = a.craft
    local out = {
        id = a.id, label = a.label, aircraft = a.kind.id,
        lon = p.lon, lat = p.lat, alt = r1(p.alt), over_ground = r1(p.alt - (p.ground or 0)),
        heading = r1(p.heading), pitch = r1(p.pitch), bank = r1(p.bank), speed = r1(p.speed),
        hits = { ground = a.hits.ground, building = a.hits.building }, inside = a.inside or nil,
        hold = next(a.hold) and a.hold or nil,
    }
    if a.seen then out.wall, out.ahead = a.seen.wall, a.seen.ahead end
    return out
end

local function user()
    local f = current and current()
    if not f then return nil end
    local g = user_ground
    return {
        aircraft = f.id, lon = f.lon, lat = f.lat, alt = r1(f.alt), over_ground = g and r1(f.alt - g),
        heading = r1(f.heading), pitch = r1(f.pitch), bank = r1(f.roll), speed = r1(f.speed),
    }
end

local function state()
    local out = {}
    for i, a in ipairs(list) do out[i] = read(a) end
    return { user = user(), aircraft = out }
end

-- The stick, each frame: raw turn and climb while held, else the
-- autopilot's hold, as a pilot's hand would.
local function steer(a, dt)
    local p, h, s = a.craft, a.plane, a.stick
    local now = ttymap.now()
    if s.turn and now < s.turn_until then
        p.bank_in, p.bank_age = s.turn * h.max_bank, 0
    elseif a.hold.heading then
        p.bank_in, p.bank_age = clamp(norm(a.hold.heading - p.heading) * 1.5, -h.max_bank, h.max_bank), 0
    end
    if s.climb and now < s.climb_until then
        p.pitch_in, p.pitch_age = s.climb * h.max_pitch, 0
    elseif a.hold.alt then
        local vs = clamp((a.hold.alt - p.alt) * 0.4, -p.speed * 0.6, p.speed * 0.6)
        p.pitch_in = clamp(math.deg(math.asin(clamp(vs / math.max(p.speed, 1), -1, 1))), -h.max_pitch, h.max_pitch)
        p.pitch_age = 0
    end
end

local function tick(frame, dt)
    local f = current and current()
    user_ground = f and frame:elevation(f.lon, f.lat)
    for _, a in ipairs(list) do
        if a.start_over then
            local g = frame:elevation(a.craft.lon, a.craft.lat) or 0
            a.craft.alt, a.craft.ground, a.start_over = g + a.start_over, g, nil
        end
        steer(a, dt)
        local k = a.kind.aircraft
        k.step(a.craft, dt, function(lon, lat) return frame:elevation(lon, lat) end)
        local p = a.craft
        local low = p.alt - (p.ground or 0) <= plane.CLEARANCE + 0.5
        if low and not a.low then a.hits.ground = a.hits.ground + 1 end
        a.low = low
        local ok, roof = pcall(function() return frame:roof(p.lon, p.lat) end)
        local inside = ok and roof and p.alt < roof or false
        if inside and not a.inside then a.hits.building = a.hits.building + 1 end
        a.inside = inside
        a.seen = look(frame, p)
        local pose = k.pose(p)
        a.model:set(pose)
        local g = frame:elevation(p.lon, p.lat) or 0
        frame:label(p.lon, p.lat, a.label, a.color, { alt = p.alt - g + 12 })
    end
end

local function add(find, o)
    local e = find(o.aircraft or "fighter")
    if not e or not e.aircraft.handling then error("no plane " .. tostring(o.aircraft) .. ": fighter or airliner", 0) end
    local cam = ttymap.map.camera()
    local lon, lat = o.lon or cam.lon, o.lat or cam.lat
    count = count + 1
    local id = o.id or ("ai" .. count)
    if by_id[id] then error("id " .. id .. " is taken", 0) end
    local p = plane.new(e.aircraft.handling, lon, lat, o.alt or 300, o.heading or cam.heading or 0, o.speed)
    p.ground, p.settle, p.ground_lon, p.ground_lat = 0, 0, lon, lat
    local a = {
        id = id, label = o.label or id, color = o.color or e.color, kind = e, plane = e.aircraft.handling,
        craft = p, stick = {}, hold = {}, hits = { ground = 0, building = 0 }, start_over = not o.alt and 300 or nil,
    }
    local pose = e.aircraft.pose(p)
    a.model = ttymap.map.add_model({
        segments = e.aircraft.shape, color = a.color, sea = true,
        lon = pose.lon, lat = pose.lat, alt = pose.alt, heading = pose.heading, pitch = pose.pitch, roll = pose.roll,
    })
    list[#list + 1], by_id[id] = a, a
    return a
end

local function one(id)
    local a = by_id[id or ""]
    if not a then error("no aircraft " .. tostring(id), 0) end
    return a
end

function M.setup(find, cur)
    current = cur
    ttymap.on_tick(tick)
    local function call(fn)
        return function(p, reply)
            local ok, out = pcall(fn, p)
            if ok then reply(out) else reply(nil, tostring(out)) end
        end
    end
    ttymap.ctl.handle("aircraft", {
        doc = "Read the user's aircraft and the others: lon, lat, alt and over_ground (m), heading, pitch, bank "
            .. "(deg), speed (m/s); for the others also wall (the first building higher than it within 2 km "
            .. "straight ahead: m, top in m above sea; false: none loaded in the way), ahead (the highest ground "
            .. "or roof at 250, 500, 1000, 2000 m ahead), hits (times it went into the ground's floor or a "
            .. "building), inside (in a building now), hold (what its autopilot holds).",
        params = {},
    }, call(function() return state() end))
    ttymap.ctl.handle("aircraft_add", {
        doc = "Add a plane: aircraft fighter or airliner, label, color (a 256-color index), lon, lat, alt (m above "
            .. "sea), heading, speed (m/s); where the map is centred, 300 m over the ground by default. Answers its id.",
        params = { id = "string?", aircraft = "string?", label = "string?", color = "integer?", lon = "number?",
            lat = "number?", alt = "number?", heading = "number?", speed = "number?" },
    }, call(function(p) return read(add(find, p)) end))
    ttymap.ctl.handle("aircraft_remove", {
        doc = "Remove the plane with this id.",
        params = { id = "string" },
    }, call(function(p)
        local a = one(p.id)
        a.model:remove()
        by_id[a.id] = nil
        for i, x in ipairs(list) do if x == a then table.remove(list, i) break end end
        return { removed = a.id }
    end))
    ttymap.ctl.handle("stick", {
        doc = "Move the stick of one plane. turn (-1 left .. 1 right) and climb (-1 down .. 1 up) hold that "
            .. "much bank and pitch for seconds (default 2), then it levels out. heading, alt (m above sea) "
            .. "and speed (m/s) are held by an autopilot until changed; a raw turn or climb overrides it "
            .. "while held; off = true lets go of all holds. Answers the plane as aircraft does.",
        params = { id = "string", turn = "number?", climb = "number?", seconds = "number?", heading = "number?",
            alt = "number?", speed = "number?", off = "boolean?", label = "string?" },
    }, call(function(p)
        local a = one(p.id)
        local now, secs = ttymap.now(), p.seconds or 2
        if p.off then a.hold = {} end
        if p.turn then a.stick.turn, a.stick.turn_until = clamp(p.turn, -1, 1), now + secs end
        if p.climb then a.stick.climb, a.stick.climb_until = clamp(p.climb, -1, 1), now + secs end
        if p.heading then a.hold.heading = p.heading % 360 end
        if p.alt then a.hold.alt = p.alt end
        if p.speed then
            a.hold.speed = clamp(p.speed, a.plane.min_speed, a.plane.max_speed)
            a.craft.target_speed = a.hold.speed
        end
        if p.label then a.label = p.label end
        return read(a)
    end))
end

return M
