-- tps.models — the plane as wireframe segments for
-- `ttymap.map.add_model`, in metres: x right, y ahead, z up.

local M = {}

local function seg(out, a, b)
    out[#out + 1] = { a[1], a[2], a[3], b[1], b[2], b[3] }
end

local function ring(out, pts)
    for i = 1, #pts do seg(out, pts[i], pts[i % #pts + 1]) end
end

local function box(out, x0, y0, z0, x1, y1, z1)
    local b = { { x0, y0, z0 }, { x1, y0, z0 }, { x1, y1, z0 }, { x0, y1, z0 } }
    local t = { { x0, y0, z1 }, { x1, y0, z1 }, { x1, y1, z1 }, { x0, y1, z1 } }
    ring(out, b)
    ring(out, t)
    for i = 1, 4 do seg(out, b[i], t[i]) end
end

-- A twin-engine airliner about the size of an A320: 39 m long, 34 m
-- wingspan, fin 11.5 m tall. Origin at the wing root, on the belly.
function M.airliner()
    local s = {}
    local r = 2.0
    local function oct(y)
        local pts = {}
        for i = 0, 7 do
            local a = i * math.pi / 4
            pts[#pts + 1] = { r * math.cos(a), y, r + r * math.sin(a) }
        end
        return pts
    end
    local rings = {}
    for _, y in ipairs({ -14, -6, 2, 10, 15 }) do
        local p = oct(y)
        rings[#rings + 1] = p
        ring(s, p)
    end
    for k = 1, 8, 2 do
        for i = 1, #rings - 1 do seg(s, rings[i][k], rings[i + 1][k]) end
        seg(s, rings[#rings][k], { 0, 19, r - 0.3 })
        seg(s, rings[1][k], { 0, -20, r + 1.2 })
    end
    for _, side in ipairs({ -1, 1 }) do
        ring(s, { { side * 1.8, 4, 0.9 }, { side * 17, -6, 2.3 },
                  { side * 17, -8, 2.3 }, { side * 1.8, -3, 0.9 } })
        box(s, side * 5.2, 1, -0.6, side * 6.8, 5, 0.8)
        ring(s, { { side * 1, -14, r + 0.8 }, { side * 6.2, -18, r + 1.2 },
                  { side * 6.2, -19.5, r + 1.2 }, { side * 1, -18, r + 0.8 } })
    end
    ring(s, { { 0, -12, 2 * r }, { 0, -18.5, 11.5 }, { 0, -20.5, 11.5 }, { 0, -19, 2 * r } })
    return s
end

-- The airliner in five strokes, for when it is a few dots across and
-- the full one would be a blob.
function M.airliner_far()
    local s = {}
    seg(s, { 0, -20, 2 }, { 0, 19, 2 })
    seg(s, { -17, -7, 2.3 }, { 0, 1, 1 })
    seg(s, { 0, 1, 1 }, { 17, -7, 2.3 })
    seg(s, { -6.2, -18.5, 3 }, { 6.2, -18.5, 3 })
    seg(s, { 0, -15, 4 }, { 0, -19.5, 11.5 })
    return s
end

-- A generic modern fighter: 17.5 m long, 11 m wingspan, twin fins
-- canted out, 4.4 m tall. Origin at the wing root, on the belly.
function M.fighter()
    local s = {}
    -- Fuselage stations: y, half width, bottom, top.
    local st = { { 5, 0.6, 0.4, 1.4 }, { 1, 1.6, 0.1, 1.6 }, { -6, 1.5, 0.1, 1.5 }, { -8.5, 1.1, 0.3, 1.2 } }
    local rings = {}
    for _, t in ipairs(st) do
        local y, w, z0, z1 = t[1], t[2], t[3], t[4]
        local zm = (z0 + z1) / 2
        local p = { { -w, y, zm }, { 0, y, z1 }, { w, y, zm }, { 0, y, z0 } }
        rings[#rings + 1] = p
        ring(s, p)
    end
    for k = 1, 4 do
        for i = 1, #rings - 1 do seg(s, rings[i][k], rings[i + 1][k]) end
        seg(s, rings[1][k], { 0, 8.5, 0.9 })
    end
    local top, front, back = { 0, 2.8, 2.2 }, { 0, 4.8, 1.4 }, { 0, 0.5, 1.5 }
    seg(s, front, top)
    seg(s, top, back)
    for _, side in ipairs({ -1, 1 }) do
        local mid = { side * 0.5, 2.8, 1.6 }
        seg(s, front, mid)
        seg(s, mid, back)
        seg(s, top, mid)
        ring(s, { { side * 1.0, 5.0, 0.9 }, { side * 1.6, 2.5, 0.7 }, { side * 5.5, -2.5, 0.7 },
                  { side * 5.5, -4.2, 0.7 }, { side * 1.6, -5.0, 0.7 } })
        ring(s, { { side * 1.4, -5.6, 0.7 }, { side * 4.0, -7.8, 0.7 },
                  { side * 4.0, -9.0, 0.7 }, { side * 1.4, -8.8, 0.7 } })
        ring(s, { { side * 1.2, -3.5, 1.4 }, { side * 2.6, -6.5, 4.4 },
                  { side * 2.6, -8.6, 4.4 }, { side * 1.2, -8.0, 1.4 } })
    end
    return s
end

-- The fighter in a few strokes, fins drawn taller than they are so the
-- V still shows when it is a few dots across.
function M.fighter_far()
    local s = {}
    seg(s, { 0, -8.5, 1 }, { 0, 8.5, 1 })
    seg(s, { -5.5, -4, 0.7 }, { 0, 4, 0.9 })
    seg(s, { 0, 4, 0.9 }, { 5.5, -4, 0.7 })
    for _, side in ipairs({ -1, 1 }) do seg(s, { side * 1, -5, 1.2 }, { side * 4, -8, 7 }) end
    return s
end

-- Metres across each plane, for choosing between its two drawings.
M.SPAN = { airliner = 39, fighter = 17.5 }

return M
