-- A copy of runtime/lua/ttymap/wire.lua for these plugins on a ttymap
-- before it had one; the runtime's own comes first in package.path.
-- wire_tests.rs keeps the two the same.
-- ttymap.wire — helpers that build the `segments` and `faces` of
-- `ttymap.map.add_model`: x right, y ahead, z up, in model units.
--
--   local s, f = {}, {}
--   wire.box(s, -1, -2, 0, 1, 2, 1)
--   wire.face(f, { { -1, 2, 1 }, { 1, 2, 1 }, { 0, 4, 0.5 } })
--   ttymap.map.add_model({ segments = s, faces = f, lon = 139.7, lat = 35.7 })

local M = {}

function M.seg(out, a, b) out[#out + 1] = { a[1], a[2], a[3], b[1], b[2], b[3] } end

function M.ring(out, pts)
    for i = 1, #pts do
        M.seg(out, pts[i], pts[i % #pts + 1])
    end
end

function M.box(out, x0, y0, z0, x1, y1, z1)
    local b = { { x0, y0, z0 }, { x1, y0, z0 }, { x1, y1, z0 }, { x0, y1, z0 } }
    local t = { { x0, y0, z1 }, { x1, y0, z1 }, { x1, y1, z1 }, { x0, y1, z1 } }
    M.ring(out, b)
    M.ring(out, t)
    for i = 1, 4 do
        M.seg(out, b[i], t[i])
    end
end

-- A face for `add_model`'s `faces`: corners in order, filled as
-- triangles from the first, so a corner that dents in goes first.
function M.face(out, pts)
    local f = {}
    for _, p in ipairs(pts) do
        f[#f + 1] = p[1]
        f[#f + 1] = p[2]
        f[#f + 1] = p[3]
    end
    out[#out + 1] = f
end

-- The faces between two rings of as many corners, and of a ring to a point.
function M.band(out, a, b)
    for i = 1, #a do
        local j = i % #a + 1
        M.face(out, { a[i], a[j], b[j], b[i] })
    end
end

function M.cone(out, ring, tip)
    for i = 1, #ring do
        M.face(out, { ring[i], ring[i % #ring + 1], tip })
    end
end

-- Colors for `add_model`'s `face_colors`: the faces of `faces` that
-- `colors` has none for yet take the colors given, in turn and over again.
function M.paint(colors, faces, ...)
    local turn, from = { ... }, #colors
    for i = from + 1, #faces do
        colors[i] = turn[(i - from - 1) % #turn + 1]
    end
end

return M
