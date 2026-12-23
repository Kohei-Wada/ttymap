-- aircraft.airliner — the model each live aircraft is drawn as in 3D:
-- a twin-jet about the size of an A320, in metres, x right, y ahead,
-- z up, origin at the wing root on the belly. `shape` and `faces` are
-- the whole of it, `far` five strokes for when it is a few dots across.

local function seg(out, a, b) out[#out + 1] = { a[1], a[2], a[3], b[1], b[2], b[3] } end

local function ring(out, pts)
    for i = 1, #pts do
        seg(out, pts[i], pts[i % #pts + 1])
    end
end

-- Corners in order, filled as triangles from the first.
local function face(out, pts)
    local f = {}
    for _, p in ipairs(pts) do
        f[#f + 1] = p[1]
        f[#f + 1] = p[2]
        f[#f + 1] = p[3]
    end
    out[#out + 1] = f
end

local R = 2.0
local NOSE, TAIL = { 0, 19, R - 0.3 }, { 0, -20, R + 1.2 }

-- The fuselage, square in section: at live-aircraft distances a rounder
-- one reads no differently.
local function section(y) return { { R, y, R }, { 0, y, 2 * R }, { -R, y, R }, { 0, y, 0 } } end

local rings = { section(-14), section(2), section(15) }

local function wing(side)
    return { { side * 1.8, 4, 0.9 }, { side * 17, -6, 2.3 }, { side * 17, -8, 2.3 }, { side * 1.8, -3, 0.9 } }
end

local function tailplane(side)
    return {
        { side * 1, -14, R + 0.8 },
        { side * 6.2, -18, R + 1.2 },
        { side * 6.2, -19.5, R + 1.2 },
        { side * 1, -18, R + 0.8 },
    }
end

local FIN = { { 0, -12, 2 * R }, { 0, -18.5, 11.5 }, { 0, -20.5, 11.5 }, { 0, -19, 2 * R } }

local shape, faces, far = {}, {}, {} ---@type number[][], number[][], number[][]

for i, r in ipairs(rings) do
    ring(shape, r)
    for k = 1, 4 do
        local j = k % 4 + 1
        if i < #rings then
            seg(shape, r[k], rings[i + 1][k])
            face(faces, { r[k], r[j], rings[i + 1][j], rings[i + 1][k] })
        end
    end
end
for k = 1, 4 do
    local j = k % 4 + 1
    local front, back = rings[#rings], rings[1]
    seg(shape, front[k], NOSE)
    seg(shape, back[k], TAIL)
    face(faces, { front[k], front[j], NOSE })
    face(faces, { back[k], back[j], TAIL })
end

for _, side in ipairs({ -1, 1 }) do
    ring(shape, wing(side))
    face(faces, wing(side))
    ring(shape, tailplane(side))
    face(faces, tailplane(side))
end
ring(shape, FIN)
face(faces, FIN)

seg(far, { 0, -20, 2 }, { 0, 19, 2 })
seg(far, { -17, -7, 2.3 }, { 0, 1, 1 })
seg(far, { 0, 1, 1 }, { 17, -7, 2.3 })
seg(far, { -6.2, -18.5, 3 }, { 6.2, -18.5, 3 })
seg(far, { 0, -15, 4 }, { 0, -19.5, 11.5 })

return { shape = shape, faces = faces, far = far, span = 39 }
