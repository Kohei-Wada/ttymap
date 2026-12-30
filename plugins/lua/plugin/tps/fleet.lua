-- plugin.tps.fleet — more aircraft than the user's, flown from outside
-- through the control socket: the same aircraft, physics and stick.
-- `aircraft` reads them all and the user's, `aircraft_add` and
-- `aircraft_remove` add and remove one, `stick` moves the stick of one:
-- held for some seconds, or an autopilot holding a heading, height or
-- speed until told otherwise, and `wall` looks for buildings and trees along
-- any heading. Nothing here steers them clear of those or of each other;
-- they stop at walls, roofs and trees as the user's aircraft does. With none
-- added and no request waiting, it does not tick.

local plane = require("plugin.tps.plane")
local hover = require("plugin.tps.hover")

local M = {}

-- How much faster than the user's top speed one of these may fly, so
-- that it can catch up with a user flying flat out.
M.FASTER = 1.25

local list, by_id, count = {}, {}, 0
-- Requests answered in the next frame, after the aircraft moved.
local asks = {}
local current, sub, tick

local function clamp(x, lo, hi) return math.max(lo, math.min(hi, x)) end
local function norm(d) return (d + 180) % 360 - 180 end
local function r1(x) return x and math.floor(x * 10 + 0.5) / 10 end

local function wake()
    if not sub then sub = ttymap.on_tick(function(frame, dt) tick(frame, dt) end) end
end

local function ask(fn, reply)
    asks[#asks + 1] = { fn = fn, reply = reply }
    wake()
end

-- The first building or tree higher than `alt` along `heading`: { m, top }, false
-- when the way is clear as far as buildings are loaded, "unknown" where
-- none are loaded.
local function wall_at(lon, lat, alt, heading, distance)
    local ok, d, top = pcall(ttymap.world.wall, lon, lat, alt, heading, distance, { width = 30 })
    if not ok or d == nil then return "unknown" end
    if d == false then return false end
    ---@cast top number set with d
    return { m = math.floor(d), top = math.floor(top) }
end

-- What a pilot can know of the buildings: the first one higher than it
-- within 2 km straight ahead, and the ground and roofs under points ahead.
local function look(p)
    local seen = { wall = wall_at(p.lon, p.lat, p.alt, p.heading, 2000), ahead = {} }
    for _, m in ipairs({ 250, 500, 1000, 2000 }) do
        local lon, lat = plane.move(p.lon, p.lat, p.heading, m)
        local ok, roof = pcall(ttymap.world.roof, lon, lat)
        local high = math.max(ttymap.world.elevation(lon, lat) or 0, ok and roof or 0)
        seen.ahead[#seen.ahead + 1] = { m = m, top = math.floor(high) }
    end
    return seen
end

-- Where a plane or a drone is, as a plane's fields.
local function at(a)
    local p = a.kind.aircraft.pose(a.craft)
    return {
        lon = p.lon,
        lat = p.lat,
        alt = p.alt,
        heading = p.heading,
        pitch = p.pitch,
        bank = p.roll,
        ground = a.craft.ground or 0,
        speed = a.craft.moves and a.craft.speed or a.speed or 0,
    }
end

local function read(a)
    local p, seen = at(a), a.seen or { wall = "unknown" }
    return {
        id = a.id,
        label = a.label,
        aircraft = a.kind.id,
        lon = p.lon,
        lat = p.lat,
        alt = r1(p.alt),
        over_ground = r1(p.alt - p.ground),
        heading = r1(p.heading),
        pitch = r1(p.pitch),
        bank = r1(p.bank),
        speed = r1(p.speed),
        hits = { ground = a.hits.ground, building = a.hits.building },
        touching = a.touching or false,
        hold = next(a.hold) and a.hold or nil,
        wall = seen.wall,
        ahead = seen.ahead,
    }
end

local function user()
    local f = current and current()
    if not f then return nil end
    local g = ttymap.world.elevation(f.lon, f.lat)
    return {
        id = "user",
        aircraft = f.id,
        lon = f.lon,
        lat = f.lat,
        alt = r1(f.alt),
        over_ground = g and r1(f.alt - g),
        heading = r1(f.heading),
        pitch = r1(f.pitch),
        bank = r1(f.roll),
        speed = r1(f.speed),
    }
end

-- The stick, each frame: raw turn and climb while held, else the
-- autopilot's hold, as a pilot's hand would.
-- A drone's stick: each axis -1..1 of its speed, as a key held that far.
local function axis(c, name, v)
    local h = c.held[name]
    if v == 0 then
        if h.held then
            h.sign, h.held = 0, false
        end
        return
    end
    h.sign, h.held, h.age = clamp(v, -1, 1), true, 1
end

local function steer_drone(a)
    local c, s, now = a.craft, a.stick, ttymap.now()
    for _, name in ipairs({ "fwd", "side", "up", "turn" }) do
        local v = 0
        if s[name] and now < s[name .. "_until"] then
            v = s[name]
        elseif name == "turn" and a.hold.heading then
            v = clamp(norm(a.hold.heading - c.heading) / 20, -1, 1)
        elseif name == "up" and a.hold.alt then
            v = clamp((a.hold.alt - c.ground - c.agl) / 10, -1, 1)
        elseif name == "fwd" and a.hold.speed then
            v = a.hold.speed / c.speeds[c.speed].h
        end
        axis(c, name, v)
    end
end

local function steer(a)
    if not a.craft.moves then return steer_drone(a) end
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

local function fly(a, frame, dt)
    if a.start_over then
        local g = ttymap.world.elevation(a.craft.lon, a.craft.lat) or 0
        if a.craft.moves then
            if not a.start_sea then a.craft.alt = g + a.start_over end
        else
            a.craft.agl = clamp(a.start_over - (a.start_sea and g or 0), hover.MIN_AGL, hover.MAX_AGL)
        end
        a.craft.ground, a.start_over = g, nil
    end
    steer(a)
    local k = a.kind.aircraft
    local before = at(a)
    k.step(a.craft, dt, ttymap.world.elevation, frame)
    local p = at(a)
    local r = 6378137 + math.max(0, p.alt)
    local moved = math.sqrt(
        (math.rad(p.lat - before.lat) * r) ^ 2 + (math.rad(p.lon - before.lon) * r * math.cos(math.rad(p.lat))) ^ 2
    )
    if dt > 0 and not a.craft.moves then a.speed = moved / dt end
    local low = p.alt - p.ground <= hover.MIN_AGL + 0.5
    if a.craft.moves then low = a.craft.pressed end
    if low and not a.low then a.hits.ground = a.hits.ground + 1 end
    a.low = low
    -- Buildings stop it, as they stop the user's: count where one cut its way short or lifted it.
    local ok, roof = pcall(ttymap.world.roof, p.lon, p.lat)
    local lifted = ok and roof and p.alt - roof <= (a.craft.moves and 2.8 or hover.MIN_AGL + 0.3)
    local free = a.craft.moves and p.speed * math.cos(math.rad(p.pitch)) * math.min(dt, 0.2) or 0
    local touching = lifted or free > 0.5 and moved < 0.7 * free or false
    if touching and not a.touching then a.hits.building = a.hits.building + 1 end
    a.touching = touching
    a.seen = look(p)
    a.model:set(k.pose(a.craft))
    local g = ttymap.world.elevation(p.lon, p.lat) or 0
    frame:label(p.lon, p.lat, a.label, a.color, { alt = p.alt - g + 12 })
end

tick = function(frame, dt)
    for _, a in ipairs(list) do
        fly(a, frame, dt)
    end
    local waiting = asks
    asks = {}
    for _, q in ipairs(waiting) do
        local ok, out = pcall(q.fn, frame)
        if ok then
            q.reply(out)
        else
            q.reply(nil, tostring(out))
        end
    end
    if #list == 0 and #asks == 0 and sub then
        sub:remove()
        sub = nil
    end
end

-- A plane's handling, or a drone's speeds, with the top speed raised by FASTER.
local function faster(e)
    if e.aircraft.handling then
        local h = e.aircraft.handling
        return setmetatable({ max_speed = h.max_speed * M.FASTER }, { __index = h })
    end
    local speeds = {}
    for i, s in ipairs(e.aircraft.speeds) do
        speeds[i] = setmetatable({ h = s.h * M.FASTER }, { __index = s })
    end
    return speeds
end

local function add(find, o)
    local e = find(o.aircraft or "fighter")
    if not e or not (e.aircraft.handling or e.aircraft.speeds) then error("no aircraft " .. tostring(o.aircraft), 0) end
    local id = o.id
    if not id then
        repeat
            count = count + 1
            id = "ai" .. count
        until not by_id[id]
    end
    if id == "user" or by_id[id] then error("id " .. id .. " is taken", 0) end
    local cam = ttymap.map.camera()
    local lon, lat, heading = o.lon or cam.lon, o.lat or cam.lat, o.heading or cam.heading or 0
    local p, handling
    if e.aircraft.handling then
        handling = faster(e)
        p = plane.new(handling, lon, lat, o.alt or 300, heading, o.speed)
        p.ground, p.settle, p.ground_lon, p.ground_lat = 0, 0, lon, lat
    else
        p = e.aircraft.start({ lon = lon, lat = lat, heading = heading, ground = 0 })
        p.speeds = faster(e)
        p.speed = #p.speeds
    end
    local a = {
        id = id,
        label = o.label or id,
        color = o.color or e.color,
        kind = e,
        plane = handling,
        craft = p,
        stick = {},
        hold = {},
        hits = { ground = 0, building = 0 },
        start_over = o.alt or (p.moves and 300 or 100),
        start_sea = o.alt ~= nil,
    }
    local pose = e.aircraft.pose(p)
    a.model = ttymap.map.add_model({
        segments = e.aircraft.shape,
        color = a.color,
        sea = true,
        faces = e.aircraft.faces,
        face_colors = not o.color and e.face_colors or nil,
        lon = pose.lon,
        lat = pose.lat,
        alt = pose.alt,
        heading = pose.heading,
        pitch = pose.pitch,
        roll = pose.roll,
    })
    list[#list + 1], by_id[id] = a, a
    return a
end

local function one(id)
    local a = by_id[id or ""]
    if not a then error("no aircraft " .. tostring(id), 0) end
    return a
end

-- Run `fn(p)` now; reply with what `then_fn(result, frame)` gives in the next frame.
local function later(fn, then_fn)
    return function(p, reply)
        local ok, out = pcall(fn, p)
        if not ok then return reply(nil, tostring(out)) end
        ask(function(frame) return then_fn(out, frame) end, reply)
    end
end

function M.setup(find, cur)
    current = cur
    ttymap.ctl.handle(
        "aircraft",
        {
            doc = "Every aircraft, the user's first with id user while the user flies: lon, lat, alt and over_ground "
                .. "(m), heading, pitch, bank (deg), speed (m/s). The added ones also have label, hits (times it met "
                .. "the ground's floor, or as building a building or a tree, which stop it), touching (against one "
                .. "now), hold (what its autopilot holds), wall (the first building or tree higher than it within "
                .. "2 km straight ahead: m "
                .. 'along and top in m above sea; false: clear as far as buildings are loaded; "unknown": none '
                .. "loaded there) and ahead (the highest ground or roof at 250, 500, 1000, 2000 m ahead). "
                .. "With none, aircraft is [].",
            params = {},
        },
        later(function() end, function()
            local out = ttymap.json.array({ user() })
            for _, a in ipairs(list) do
                out[#out + 1] = read(a)
            end
            return { aircraft = out }
        end)
    )
    ttymap.ctl.handle(
        "wall",
        {
            doc = "Along each heading (deg, one or a list), the first building or tree higher than the aircraft with this "
                .. "id within distance m (default 2000): m along and top in m above sea; m false when the way is "
                .. 'clear as far as buildings are loaded, "unknown" where none are loaded.',
            params = { id = "string", headings = "any", distance = "number?" },
        },
        later(function(p)
            local a = one(p.id)
            local hs = type(p.headings) == "table" and p.headings or { p.headings }
            if #hs == 0 then error("headings: a number or a list of numbers", 0) end
            for _, h in ipairs(hs) do
                if type(h) ~= "number" then error("headings: a number or a list of numbers", 0) end
            end
            return { a = a, headings = hs, distance = p.distance or 2000 }
        end, function(q)
            local p, out = at(q.a), {}
            for _, h in ipairs(q.headings) do
                local w = wall_at(p.lon, p.lat, p.alt, h, q.distance)
                out[#out + 1] =
                    { heading = h, m = type(w) == "table" and w.m or w, top = type(w) == "table" and w.top or nil }
            end
            return out
        end)
    )
    ttymap.ctl.handle("aircraft_add", {
        doc = "Add an aircraft: aircraft (an id from Fly: fighter, airliner, drone, ...; default fighter), id "
            .. "(default ai1, ai2, ...), label, color (a 256-color index), lon, lat, alt (m above sea), heading, "
            .. "speed (m/s); where the map is centred, 300 m (a drone 100 m) over the ground by default. It may "
            .. "fly 1.25 times its kind's top speed. Answers it as aircraft does, after its first frame.",
        params = {
            id = "string?",
            aircraft = "string?",
            label = "string?",
            color = "integer?",
            lon = "number?",
            lat = "number?",
            alt = "number?",
            heading = "number?",
            speed = "number?",
        },
    }, later(function(p) return add(find, p) end, function(a) return read(a) end))
    ttymap.ctl.handle("aircraft_remove", {
        doc = "Remove the aircraft with this id.",
        params = { id = "string" },
    }, function(p, reply)
        local ok, a = pcall(one, p.id)
        if not ok then return reply(nil, a) end
        a.model:remove()
        by_id[a.id] = nil
        for i, x in ipairs(list) do
            if x == a then
                table.remove(list, i)
                break
            end
        end
        reply({ removed = a.id })
    end)
    ttymap.ctl.handle(
        "stick",
        {
            doc = "Move the stick of one aircraft. turn (-1 left .. 1 right) and climb (-1 down .. 1 up) hold that "
                .. "much bank and pitch for seconds (default 2), then it levels out; a drone takes fwd, side, up "
                .. "and turn, each -1..1 of its speed, and stops after. heading, alt (m above sea) "
                .. "and speed (m/s) are held by an autopilot until changed; a raw turn or climb overrides it "
                .. "while held; off = true lets go of all holds. Answers it as aircraft does, after the next frame.",
            params = {
                id = "string",
                turn = "number?",
                climb = "number?",
                fwd = "number?",
                side = "number?",
                up = "number?",
                seconds = "number?",
                heading = "number?",
                alt = "number?",
                speed = "number?",
                off = "boolean?",
                label = "string?",
            },
        },
        later(function(p)
            local a = one(p.id)
            local now, secs = ttymap.now(), p.seconds or 2
            if p.off then a.hold = {} end
            for _, name in ipairs({ "turn", "climb", "fwd", "side", "up" }) do
                if p[name] then
                    a.stick[name], a.stick[name .. "_until"] = clamp(p[name], -1, 1), now + secs
                end
            end
            if p.heading then a.hold.heading = p.heading % 360 end
            if p.alt then a.hold.alt = p.alt end
            if p.speed and a.plane then
                a.hold.speed = clamp(p.speed, a.plane.min_speed, a.plane.max_speed)
                a.craft.target_speed = a.hold.speed
            elseif p.speed then
                a.hold.speed = clamp(p.speed, 0, a.craft.speeds[a.craft.speed].h)
            end
            if p.label then a.label = p.label end
            return a
        end, function(a) return read(a) end)
    )
end

return M
