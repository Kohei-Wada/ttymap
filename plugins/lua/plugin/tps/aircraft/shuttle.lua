-- The shuttle: a delta-winged orbiter flown as a plane (plugin.tps.plane),
-- with no ceiling and a top speed near orbital speed, about 28,000 km/h,
-- up to where the earth is a ball. It starts at a runway's height. Above
-- 20 km its nose stays where it was put, so a climb to space needs no
-- held key, and its least speed rises with the height, so it never
-- hangs in space. Above 100 km it flies on free, its top speed growing
-- with the height so that the Moon's distance is minutes away, and `o`
-- puts it in orbit and takes it out (plugin.tps.plane).

local plane = require("plugin.tps.plane")
local wire = require("ttymap.wire")
local seg, ring, face = wire.seg, wire.ring, wire.face

-- 37 m long, 24 m wingspan, 17 m to the fin's top. Origin under the
-- wing root, on the belly; y ahead.
local NOSE = { 0, 18.5, 1.6 }
-- Fuselage stations: y, half width, bottom, top.
local ST = { { 15, 1.6, 0.5, 3.0 }, { 11, 2.6, 0, 4.6 }, { -12, 2.6, 0, 4.6 }, { -17.5, 2.4, 0.4, 4.6 } }
-- One wing's outline from its kink, where it dents in, round to the glove.
local function wing(side)
    return {
        { side * 4.5, 4, 0.4 },
        { side * 11.9, -13, 0.4 },
        { side * 11.9, -15.5, 0.4 },
        { side * 2.6, -15.5, 0.4 },
        { side * 2.6, 11, 0.4 },
    }
end
local FIN = { { 0, -8, 4.6 }, { 0, -15, 16.5 }, { 0, -17.8, 16.5 }, { 0, -17.5, 4.6 } }
local ENGINES = { { 0, -18.5, 3.4, 1.1 }, { -1.3, -18.5, 1.6, 1.1 }, { 1.3, -18.5, 1.6, 1.1 } }

local function rings()
    local out = {}
    for _, t in ipairs(ST) do
        local y, w, z0, z1 = t[1], t[2], t[3], t[4]
        local zm = (z0 + z1) / 2
        out[#out + 1] = {
            { -w, y, zm },
            { -w * 0.7, y, z1 },
            { w * 0.7, y, z1 },
            { w, y, zm },
            { w * 0.7, y, z0 },
            { -w * 0.7, y, z0 },
        }
    end
    return out
end

local function shape()
    local s = {}
    local rs = rings()
    for _, r in ipairs(rs) do
        ring(s, r)
    end
    for k = 1, 6 do
        for i = 1, #rs - 1 do
            seg(s, rs[i][k], rs[i + 1][k])
        end
        seg(s, rs[1][k], NOSE)
    end
    -- The cockpit windows and the payload bay doors' seam.
    seg(s, { -1.4, 12.6, 4.4 }, { 1.4, 12.6, 4.4 })
    seg(s, { -1.8, 13.6, 3.6 }, { 1.8, 13.6, 3.6 })
    seg(s, { 0, 10, 4.6 }, { 0, -12, 4.6 })
    for _, side in ipairs({ -1, 1 }) do
        ring(s, wing(side))
        -- The elevons' hinge line.
        seg(s, { side * 2.6, -13.5, 0.4 }, { side * 11.9, -13.5, 0.4 })
        -- The OMS pod beside the fin.
        ring(
            s,
            { { side * 1.0, -10, 4.6 }, { side * 2.2, -11, 5.8 }, { side * 2.2, -18, 5.6 }, { side * 1.0, -18, 4.6 } }
        )
    end
    ring(s, FIN)
    for _, e in ipairs(ENGINES) do
        local x, y, z, r = e[1], e[2], e[3], e[4]
        ring(s, { { x - r, y, z }, { x, y, z + r }, { x + r, y, z }, { x, y, z - r } })
        seg(s, { x, y + 1.5, z }, { x, y, z })
    end
    return s
end

-- White on top, the black of the heat tiles under it and on the nose cap
-- and the wings' leading edges.
local WHITE, BLACK, GREY = "#eceef1", "#25282e", "#8d939c"

local function faces()
    local f, paint = {}, {}
    local rs = rings()
    for i = 1, #rs - 1 do
        wire.band(f, rs[i], rs[i + 1])
    end
    -- Round each band from its left side over the top and under.
    wire.paint(paint, f, WHITE, WHITE, WHITE, BLACK, BLACK, BLACK)
    wire.cone(f, rs[1], NOSE)
    wire.paint(paint, f, BLACK)
    face(f, rs[#rs])
    wire.paint(paint, f, GREY)
    for _, side in ipairs({ -1, 1 }) do
        face(f, wing(side))
        wire.paint(paint, f, WHITE)
        face(f, { { side * 2.6, 11, 0.35 }, { side * 4.5, 4, 0.35 }, { side * 3.6, 4, 0.35 }, { side * 2.6, 8, 0.35 } })
        wire.paint(paint, f, BLACK)
        face(
            f,
            { { side * 1.0, -10, 4.6 }, { side * 2.2, -11, 5.8 }, { side * 2.2, -18, 5.6 }, { side * 1.0, -18, 4.6 } }
        )
        wire.paint(paint, f, WHITE)
    end
    face(f, FIN)
    wire.paint(paint, f, WHITE)
    return f, paint
end

-- In a few strokes: the delta and a fin drawn taller than it is.
local function far()
    local s = {}
    seg(s, { 0, -18, 1 }, { 0, 18.5, 1 })
    seg(s, { -12, -14, 0.5 }, { 0, 10, 1 })
    seg(s, { 0, 10, 1 }, { 12, -14, 0.5 })
    seg(s, { -12, -14, 0.5 }, { 12, -14, 0.5 })
    seg(s, { 0, -8, 4 }, { 0, -16, 22 })
    return s
end

local skin, paint = faces()

local MIN_SPEED, MAX_SPEED = 90, 7800

return plane.aircraft({
    name = "Shuttle",
    color = "#59616c",
    shape = shape(),
    faces = skin,
    face_colors = paint,
    far = far(),
    span = 24,
    body = 5.2,
    chase = { 40, 80, 160, 400, 1000, 3000 },
    chase_start = 3,
    eye = { 15, 4.2 },
    exhaust = { nozzles = ENGINES, min_speed = MIN_SPEED, max_speed = MAX_SPEED },
    handling = {
        max_bank = 70,
        bank_step = 20,
        max_pitch = 75,
        pitch_step = 10,
        turn_rate = 40,
        attitude_tau = 0.15,
        speed_tau = 1.5,
        start_speed = 120,
        min_speed = MIN_SPEED,
        max_speed = MAX_SPEED,
        speed_step = 20,
        cruise = 300,
        fast_step = 500,
        ceiling = math.huge,
        start_agl = plane.CLEARANCE,
        hold_above = 20000,
        orbit_above = 100000,
        speed_reach = 200000,
    },
})
