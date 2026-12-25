-- plugin.tps.shadow — the aircraft's outline laid flat on the water
-- straight below it, so that the gap between the two tells how high it
-- flies over the last metres. Drawn only over water and while some of it
-- can be in the picture.

local M = {}

-- Metres over the water it lies, under the spray's foam.
local LIFT = 0.2
local COLORS = { dark = "#05070d", bright = "#a4b0c4" }
local M_PER_DEG = 6378137 * math.pi / 180

function M.new() return {} end

function M.clear(sh)
    if sh.model then sh.model:remove() end
    sh.model = nil
end

-- `pts` (x, y, z, x, y, z, ...) turned by `roll` and `pitch` as the 3D view
-- turns a model, then flattened: x right, y ahead, z 0. Nil for one with
-- anything but numbers in it.
local function flat(pts, sr, cr, sp, cp)
    local out = {}
    for i = 1, #pts - 2, 3 do
        local x, y, z = pts[i], pts[i + 1], pts[i + 2]
        if type(x) ~= "number" or type(y) ~= "number" or type(z) ~= "number" then return nil end
        local z1 = -x * sr + z * cr
        out[#out + 1] = x * cr + z * sr
        out[#out + 1] = y * cp - z1 * sp
        out[#out + 1] = 0
    end
    return out
end

-- Whether any of the water `reach` m ahead, behind or to the sides of
-- `p` is on the map area of `frame`.
local function seen(frame, p, surface, reach)
    local c = M_PER_DEG * math.cos(math.rad(p.lat))
    local h = math.rad(p.heading)
    for _, a in ipairs({ 0, math.pi / 2, math.pi, -math.pi / 2 }) do
        local e, n = math.sin(h + a) * reach, math.cos(h + a) * reach
        if frame:project(p.lon + e / c, p.lat + n / M_PER_DEG, { alt = surface + LIFT, sea = true }) then
            return true
        end
    end
    return false
end

-- Lay or move the shadow of aircraft `a` (its `shape`, `faces`), `span` m
-- across, at pose `p`.
function M.step(sh, frame, a, span, p)
    local over = ttymap.world.water(p.lon, p.lat)
    local surface = over and math.max(ttymap.world.elevation(p.lon, p.lat) or 0, 0)
    if not over or p.alt <= surface or not seen(frame, p, surface, span * 0.6) then return M.clear(sh) end
    local sr, cr = math.sin(math.rad(p.roll or 0)), math.cos(math.rad(p.roll or 0))
    local sp, cp = math.sin(math.rad(p.pitch or 0)), math.cos(math.rad(p.pitch or 0))
    local faces, segments = {}, {}
    for _, f in ipairs(a.faces or {}) do
        faces[#faces + 1] = flat(f, sr, cr, sp, cp)
    end
    if #faces == 0 then
        for _, s in ipairs(a.shape or {}) do
            segments[#segments + 1] = flat(s, sr, cr, sp, cp)
        end
    end
    M.clear(sh)
    local ok, model = pcall(ttymap.map.add_model, {
        segments = segments,
        faces = faces,
        unlit = true,
        color = COLORS[ttymap.opt.render.style] or COLORS.dark,
        lon = p.lon,
        lat = p.lat,
        alt = surface + LIFT,
        sea = true,
        heading = p.heading,
    })
    if ok then sh.model = model end
end

return M
