-- aircraft.models — a solid airliner per airborne plane in the 3D view,
-- kept big enough to see however far it is, out to where the earth's
-- curve hides it.

local airliner = require("plugin.aircraft.airliner")

local M = {}

local R = 6378137
-- The earth's radius bent by refraction, as the 3D view's far ground.
local EARTH_R = 6371000 / (1 - 0.13)
-- Below this many dots across, a plane draws its five strokes.
local FAR_DOTS = 14
-- And is drawn bigger to stay this many dots across.
M.MIN_DOTS = 10
-- Steps a far plane's size takes, per doubling.
local SIZE_STEPS = 4

local SPAN = airliner.span

-- Model handles by icao24, with what they were added as.
local shown = {}
local pose = { lon = 0, lat = 0, alt = 0, sea = true, heading = 0, pitch = 0 }

---@param kind "shape"|"far"
local function add(kind, scale, color)
    return ttymap.map.add_model({
        segments = airliner[kind] --[[@as number[][] ]],
        faces = kind == "shape" and airliner.faces or nil,
        scale = scale,
        color = color,
        sea = true,
        lon = pose.lon,
        lat = pose.lat,
        alt = pose.alt,
        heading = pose.heading,
        pitch = pose.pitch,
    })
end

function M.clear()
    for id, m in pairs(shown) do
        m.model:remove()
        shown[id] = nil
    end
end

-- How far the sea's horizon lies from `h` metres up.
local function horizon(h) return math.sqrt(2 * EARTH_R * math.max(h, 0)) end

-- The view from `eye` (frame:eye()) with the map area `width` cells
-- across: what `place` needs, reused each frame.
local view = {}
function M.view(eye, width)
    view.lon, view.lat, view.alt = eye.lon, eye.lat, eye.alt
    view.f = width / (2 * math.tan(math.rad(eye.fov / 2)))
    view.cos = math.cos(math.rad(eye.lat))
    view.reach = horizon(eye.alt)
    return view
end

-- How a plane at `lon`, `lat`, `alt` metres above the sea is drawn
-- from `v`: as "shape" or "far" at a scale, or nil past the horizon.
function M.place(v, lon, lat, alt)
    local dn = math.rad(lat - v.lat) * R
    local de = math.rad(lon - v.lon) * R * v.cos
    local ground = math.sqrt(dn * dn + de * de)
    if ground > v.reach + horizon(alt) then return nil end
    local d = math.sqrt(ground * ground + (alt - v.alt) ^ 2)
    local dots = SPAN * v.f * 2 / math.max(d, 1)
    if dots >= FAR_DOTS then return "shape", 1 end
    local steps = math.ceil(math.log(M.MIN_DOTS / dots, 2) * SIZE_STEPS)
    return "far", 2 ^ (math.max(steps, 0) / SIZE_STEPS)
end

-- Show the plane `id` with the pose in `p` (lon, lat, alt, heading,
-- pitch) as `kind` at `scale`, adding, swapping or moving its model.
function M.show(id, p, kind, scale, color)
    pose.lon, pose.lat, pose.alt = p.lon, p.lat, p.alt
    pose.heading, pose.pitch = p.heading, p.pitch
    local m = shown[id]
    if m and (m.kind ~= kind or m.scale ~= scale) then
        m.model:remove()
        m = nil
    end
    if m then
        m.model:set(pose)
        m.seen = true
    else
        shown[id] = { model = add(kind, scale, color), kind = kind, scale = scale, seen = true }
    end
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

-- The metres across a plane drawn as `kind` at `scale` spans.
function M.span(scale) return SPAN * scale end

return M
