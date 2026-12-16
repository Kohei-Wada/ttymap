-- plugin.tps.wire — helpers that draw an aircraft as wireframe segments
-- for `ttymap.map.add_model`, in metres: x right, y ahead, z up.

local M = {}

function M.seg(out, a, b)
    out[#out + 1] = { a[1], a[2], a[3], b[1], b[2], b[3] }
end

function M.ring(out, pts)
    for i = 1, #pts do M.seg(out, pts[i], pts[i % #pts + 1]) end
end

function M.box(out, x0, y0, z0, x1, y1, z1)
    local b = { { x0, y0, z0 }, { x1, y0, z0 }, { x1, y1, z0 }, { x0, y1, z0 } }
    local t = { { x0, y0, z1 }, { x1, y0, z1 }, { x1, y1, z1 }, { x0, y1, z1 } }
    M.ring(out, b)
    M.ring(out, t)
    for i = 1, 4 do M.seg(out, b[i], t[i]) end
end

return M
