-- satellite.models — a solid model per satellite in the 3D view: the ISS
-- its own shape, the others one generic shape. Far off a model is drawn
-- bigger, to stay MIN_DOTS across; near enough it is its true size.

local wire = require("ttymap.wire")
local seg, ring, face, band = wire.seg, wire.ring, wire.face, wire.band

local M = {}

local R = 6378137
-- The earth's radius bent by refraction, as the 3D view's far ground.
local EARTH_R = 6371000 / (1 - 0.13)
-- A far satellite is drawn bigger to stay this many dots across.
M.MIN_DOTS = 20
-- Steps a far satellite's size takes, per doubling.
local SIZE_STEPS = 4

M.ISS = 25544

-- A prism along y from `y0` to `y1`, `r` m from its axis at x, z.
local function prism(x, z, r, y0, y1)
    local a, b = {}, {}
    for k = 0, 5 do
        local t = math.rad(60 * k + 30)
        a[#a + 1] = { x + r * math.cos(t), y0, z + r * math.sin(t) }
        b[#b + 1] = { x + r * math.cos(t), y1, z + r * math.sin(t) }
    end
    return a, b
end

-- A prism along x, as `prism` along y.
local function prism_x(y, z, r, x0, x1)
    local a, b = {}, {}
    for k = 0, 5 do
        local t = math.rad(60 * k + 30)
        a[#a + 1] = { x0, y + r * math.cos(t), z + r * math.sin(t) }
        b[#b + 1] = { x1, y + r * math.cos(t), z + r * math.sin(t) }
    end
    return a, b
end

local function body(s, f, a, b)
    ring(s, a)
    ring(s, b)
    for k = 1, #a do
        seg(s, a[k], b[k])
    end
    band(f, a, b)
    face(f, a)
    face(f, b)
end

-- A flat panel `x0..x1` by `y0..y1` at height z, turned `tilt` degrees
-- about the x axis, ahead up.
local function panel(s, f, x0, x1, y0, y1, z, tilt)
    local c, n = math.cos(math.rad(tilt or 0)), math.sin(math.rad(tilt or 0))
    local function at(x, y) return { x, y * c, z + y * n } end
    local p = { at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1) }
    ring(s, p)
    face(f, p)
end

local WHITE, GREY, GOLD, BLUE = "#d9dce1", "#8d939c", "#c08a2e", "#5b84d6"

-- Solar wings turn about their mast to face the sun; half way between
-- flat and upright they show from beside and from above.
local TILT = 45

-- The ISS: its truss 109 m across the way it flies, the modules along
-- it, eight solar wings fore and aft off the truss's ends, radiators
-- under it. Origin at the truss's middle.
local function iss()
    local s, f, colors = {}, {}, {}
    local function paint(c) wire.paint(colors, f, c) end
    -- The truss, a box 5 m square.
    local t0, t1 = { -54.5, -2.5, 2 }, { 54.5, 2.5, 7 }
    wire.box(s, t0[1], t0[2], t0[3], t1[1], t1[2], t1[3])
    face(f, { { t0[1], t0[2], t1[3] }, { t1[1], t0[2], t1[3] }, { t1[1], t1[2], t1[3] }, { t0[1], t1[2], t1[3] } })
    face(f, { { t0[1], t0[2], t0[3] }, { t1[1], t0[2], t0[3] }, { t1[1], t0[2], t1[3] }, { t0[1], t0[2], t1[3] } })
    face(f, { { t0[1], t1[2], t0[3] }, { t1[1], t1[2], t0[3] }, { t1[1], t1[2], t1[3] }, { t0[1], t1[2], t1[3] } })
    paint(GREY)
    -- The modules, from Zvezda aft to Harmony ahead, and Kibo and
    -- Columbus off Harmony's sides.
    body(s, f, prism(0, 0, 2.1, -38, 24))
    body(s, f, prism_x(20, 0, 2.2, 2.1, 17))
    body(s, f, prism_x(20, 0, 2.2, -9, -2.1))
    paint(WHITE)
    -- Zvezda's own wings.
    panel(s, f, -15, -2.1, -34, -31, 0, TILT)
    panel(s, f, 2.1, 15, -34, -31, 0, TILT)
    paint(BLUE)
    -- The radiators, hung under the truss.
    for _, side in ipairs({ -1, 1 }) do
        panel(s, f, side * 14, side * 22, -1, 1, -11)
        seg(s, { side * 18, 0, -11 }, { side * 18, 0, 2 })
    end
    paint(WHITE)
    -- The solar wings, 12 by 35 m, two pairs each side.
    for _, x in ipairs({ -47, -33, 33, 47 }) do
        panel(s, f, x - 6, x + 6, 3, 38, 4.5, TILT)
        panel(s, f, x - 6, x + 6, -38, -3, 4.5, TILT)
    end
    paint(GOLD)
    return { segments = s, faces = f, face_colors = colors, span = 109 }
end

-- Any other: a bus 2 m by 2 by 3 and two blue wings, 16 m across.
local function generic()
    local s, f, colors = {}, {}, {}
    wire.box(s, -1, -1.5, -1, 1, 1.5, 1)
    for _, z in ipairs({ -1, 1 }) do
        face(f, { { -1, -1.5, z }, { 1, -1.5, z }, { 1, 1.5, z }, { -1, 1.5, z } })
    end
    for _, x in ipairs({ -1, 1 }) do
        face(f, { { x, -1.5, -1 }, { x, 1.5, -1 }, { x, 1.5, 1 }, { x, -1.5, 1 } })
    end
    for _, y in ipairs({ -1.5, 1.5 }) do
        face(f, { { -1, y, -1 }, { 1, y, -1 }, { 1, y, 1 }, { -1, y, 1 } })
    end
    wire.paint(colors, f, GOLD)
    seg(s, { -1, 0, 0 }, { -2, 0, 0 })
    seg(s, { 1, 0, 0 }, { 2, 0, 0 })
    panel(s, f, -8, -2, -1, 1, 0, TILT)
    panel(s, f, 2, 8, -1, 1, 0, TILT)
    wire.paint(colors, f, BLUE)
    return { segments = s, faces = f, face_colors = colors, span = 16 }
end

M.shapes = { iss = iss(), generic = generic() }

function M.shape_of(norad_id) return norad_id == M.ISS and M.shapes.iss or M.shapes.generic end

-- How far the sea's horizon lies from `h` metres up.
local function horizon(h) return math.sqrt(2 * EARTH_R * math.max(h, 0)) end

-- The view from `eye` (frame:eye()) with the map area `width` cells
-- across: what `place` needs, reused each frame.
local view = {}
function M.view(eye, width)
    view.lon, view.lat, view.alt = eye.lon, eye.lat, eye.alt
    view.f = width / (2 * math.tan(math.rad(eye.fov / 2)))
    view.reach = horizon(eye.alt)
    return view
end

-- The angle at the earth's center between two places, in radians.
local function arc(lon1, lat1, lon2, lat2)
    local p1, p2 = math.rad(lat1), math.rad(lat2)
    local dp, dl = p2 - p1, math.rad(lon2 - lon1)
    local h = math.sin(dp / 2) ^ 2 + math.cos(p1) * math.cos(p2) * math.sin(dl / 2) ^ 2
    return 2 * math.asin(math.min(1, math.sqrt(h)))
end

-- The scale a satellite `span` m across at `lon`, `lat`, `alt` m up is
-- drawn at from `v`, 1 for its true size, or nil past the horizon.
function M.place(v, span, lon, lat, alt)
    local a = arc(v.lon, v.lat, lon, lat)
    if a * R > v.reach + horizon(alt) then return nil end
    local r1, r2 = R + v.alt, R + alt
    local d = math.sqrt(math.max(r1 * r1 + r2 * r2 - 2 * r1 * r2 * math.cos(a), 1))
    local dots = span * v.f * 2 / d
    if dots >= M.MIN_DOTS then return 1 end
    local steps = math.ceil(math.log(M.MIN_DOTS / dots, 2) * SIZE_STEPS)
    return 2 ^ (steps / SIZE_STEPS)
end

-- Model handles by key, with what they were added as.
local shown = {}
local pose = { lon = 0, lat = 0, alt = 0, sea = true, heading = 0, pitch = 0 }

-- Show satellite `id` as `shape` with the pose in `p` at `scale`,
-- adding, swapping or moving its model.
function M.show(id, shape, p, scale, color)
    pose.lon, pose.lat, pose.alt = p.lon, p.lat, p.alt
    pose.heading, pose.pitch = p.heading, p.pitch
    local m = shown[id]
    if m and (m.scale ~= scale or m.color ~= color) then
        m.model:remove()
        m = nil
    end
    if m then
        m.model:set(pose)
        m.seen = true
        return
    end
    shown[id] = {
        model = ttymap.map.add_model({
            segments = shape.segments,
            faces = shape.faces,
            face_colors = shape.face_colors,
            scale = scale,
            color = color,
            sea = true,
            lon = pose.lon,
            lat = pose.lat,
            alt = pose.alt,
            heading = pose.heading,
            pitch = pose.pitch,
        }),
        scale = scale,
        color = color,
        seen = true,
    }
end

-- Remove every model not shown since the last call.
function M.sweep()
    for id, m in pairs(shown) do
        if m.seen then
            m.seen = false
        else
            m.model:remove()
            shown[id] = nil
        end
    end
end

function M.clear()
    for id, m in pairs(shown) do
        m.model:remove()
        shown[id] = nil
    end
end

return M
