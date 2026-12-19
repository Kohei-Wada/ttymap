-- visitors — company for a flight: a hot air balloon that drifts ahead,
-- a UFO that circles the aircraft and a V of birds that flap. `:` palette → "Toggle visitors".

local tps = require("plugin.tps")
local wire = require("plugin.tps.wire")

local function ring(r, z, n)
    local pts = {}
    for i = 1, n do
        local a = 2 * math.pi * i / n
        pts[i] = { r * math.cos(a), r * math.sin(a), z }
    end
    return pts
end

-- Rings from bottom to top as one closed hull.
local function hull(rings)
    local segments, faces = {}, {}
    for k, r in ipairs(rings) do
        wire.ring(segments, r)
        local up = rings[k + 1]
        if up then
            for i = 1, #r do wire.seg(segments, r[i], up[i]) end
            wire.band(faces, r, up)
        end
    end
    return segments, faces
end

local function balloon()
    local rings = {}
    for k = 0, 8 do
        local a = math.pi * k / 8
        local r = math.max(1.5, 14 * math.sin(a))
        rings[#rings + 1] = ring(r, 30 - 16 * math.cos(a) - (k < 2 and 6 or 0), 12)
    end
    local segments, faces = hull(rings)
    local floor = { { -2, -2, 0 }, { 2, -2, 0 }, { 2, 2, 0 }, { -2, 2, 0 } }
    local rim = { { -2, -2, 3 }, { 2, -2, 3 }, { 2, 2, 3 }, { -2, 2, 3 } }
    wire.box(segments, -2, -2, 0, 2, 2, 3)
    wire.band(faces, floor, rim)
    wire.face(faces, floor)
    for i = 1, 4 do wire.seg(segments, rim[i], { rim[i][1] * 2, rim[i][2] * 2, 10 }) end
    return { segments = segments, faces = faces, color = "#ff4fa3" }
end

local function ufo()
    local segments, faces = hull({
        ring(6, -5, 16), ring(22, 0, 16), ring(14, 3, 16), ring(8, 8, 16), ring(2, 11, 16),
    })
    local base = ring(6, -5, 16)
    for i = 1, #base, 2 do
        local p = base[i]
        wire.seg(segments, p, { p[1] * 0.3, p[2] * 0.3, -40 })
    end
    return { segments = segments, faces = faces, color = "#39ff6a" }
end

local function bird(up)
    local segments, faces = {}, {}
    local z = up and 3 or -2
    wire.seg(segments, { 0, 2, 0 }, { 0, -2, 0 })
    -- Outlined, since a model's size on screen is that of its segments.
    for _, part in ipairs({
        { { 0, 1.5, 0 }, { 4, 0, z }, { 7, -1, z * 1.6 }, { 0, -1, 0 } },
        { { 0, 1.5, 0 }, { -4, 0, z }, { -7, -1, z * 1.6 }, { 0, -1, 0 } },
        { { 0, -1.5, 0 }, { 1.2, -3.5, 0 }, { -1.2, -3.5, 0 } },
    }) do
        wire.ring(segments, part)
        wire.face(faces, part)
    end
    return { segments = segments, faces = faces, color = "#e8e8e8" }
end

-- `right`, `ahead` and `up` metres from the aircraft, in its heading.
local function beside(f, right, ahead, up)
    local h = math.rad(f.heading)
    local east = right * math.cos(h) + ahead * math.sin(h)
    local north = -right * math.sin(h) + ahead * math.cos(h)
    return f.lon + east / (111320 * math.cos(math.rad(f.lat))), f.lat + north / 111320, f.alt + up
end

local BALLOON, UFO, WINGS = balloon(), ufo(), { bird(true), bird(false) }

-- Each visitor returns the models it shows this step, as { shape, pose }.
local VISITORS = {
    function(f, t)
        local lon, lat, alt = beside(f, -50, 220, 30 + 10 * math.sin(t * 0.4))
        return { { BALLOON, { lon = lon, lat = lat, alt = alt, heading = (t * 10) % 360, pitch = 0, roll = 2 * math.sin(t) } } }
    end,
    function(f, t)
        local orbit = t * 0.8
        local lon, lat, alt = beside(f, 150 * math.sin(orbit), 150 * math.cos(orbit), 25 + 12 * math.sin(t * 2))
        return { {
            UFO,
            {
                lon = lon, lat = lat, alt = alt, heading = (t * 240) % 360,
                pitch = 6 * math.sin(t * 1.3), roll = 8 * math.cos(t * 1.7),
            },
        } }
    end,
    function(f, t)
        local wings = WINGS[math.floor(t * 5) % 2 + 1]
        local flock = {}
        for i = 0, 6 do
            local side = i % 2 == 0 and 1 or -1
            local rank = math.ceil(i / 2)
            local lon, lat, alt = beside(f, 90 + side * rank * 14, 160 - rank * 12, -10 + 2 * math.sin(t * 3 + i))
            flock[#flock + 1] = {
                wings,
                { lon = lon, lat = lat, alt = alt, heading = f.heading, pitch = 0, roll = 5 * math.sin(t * 2 + i) },
            }
        end
        return flock
    end,
}

local handles, models, t = nil, {}, 0

local function clear()
    for key, m in pairs(models) do
        m.model:remove()
        models[key] = nil
    end
    t = 0
end

-- A model whose shape changed is added again, since `set` moves it only.
local function step(f)
    t = t + f.dt
    for i, visitor in ipairs(VISITORS) do
        for j, show in ipairs(visitor(f, t)) do
            local key, shape, pose = i .. "/" .. j, show[1], show[2]
            local m = models[key]
            if m and m.shape == shape then
                m.model:set(pose)
            else
                if m then m.model:remove() end
                pose.segments, pose.faces, pose.color, pose.sea = shape.segments, shape.faces, shape.color, true
                models[key] = { shape = shape, model = ttymap.map.add_model(pose) }
            end
        end
    end
end

local function toggle()
    if handles then
        for _, h in ipairs(handles) do h:remove() end
        handles = nil
        clear()
        return
    end
    handles = {
        tps.on_step(step),
        tps.on_change(function(f) if not f then clear() end end),
    }
end

ttymap.register_palette_command({
    label = "Toggle visitors",
    invoke = toggle,
})
