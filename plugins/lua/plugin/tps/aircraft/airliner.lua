-- The airliner: a twin-engine jet about the size of an A320, flown as a
-- plane (plugin.tps.plane).

local plane = require("plugin.tps.plane")
local wire = require("ttymap.wire")
local seg, ring, box, face = wire.seg, wire.ring, wire.box, wire.face

-- 39 m long, 34 m wingspan, fin 11.5 m tall. Origin at the wing root, on
-- the belly.
local function shape()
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
        for i = 1, #rings - 1 do
            seg(s, rings[i][k], rings[i + 1][k])
        end
        seg(s, rings[#rings][k], { 0, 19, r - 0.3 })
        seg(s, rings[1][k], { 0, -20, r + 1.2 })
    end
    for _, side in ipairs({ -1, 1 }) do
        ring(s, {
            { side * 1.8, 4, 0.9 },
            { side * 17, -6, 2.3 },
            { side * 17, -8, 2.3 },
            { side * 1.8, -3, 0.9 },
        })
        box(s, side * 5.2, 1, -0.6, side * 6.8, 5, 0.8)
        ring(s, {
            { side * 1, -14, r + 0.8 },
            { side * 6.2, -18, r + 1.2 },
            { side * 6.2, -19.5, r + 1.2 },
            { side * 1, -18, r + 0.8 },
        })
    end
    ring(s, { { 0, -12, 2 * r }, { 0, -18.5, 11.5 }, { 0, -20.5, 11.5 }, { 0, -19, 2 * r } })
    return s
end

-- A white fuselage over a grey belly, grey wings and engines, and a fin
-- of a red whose dark shades stay red in 256 colors.
local WHITE, BELLY, WING, ENGINE, FIN = "#ffffff", "#7a8496", "#a3abb8", "#7d8594", "#ff2a1a"

local function faces()
    local f, paint = {}, {}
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
        rings[#rings + 1] = oct(y)
    end
    for i = 1, #rings - 1 do
        wire.band(f, rings[i], rings[i + 1])
    end
    wire.cone(f, rings[#rings], { 0, 19, r - 0.3 })
    wire.cone(f, rings[1], { 0, -20, r + 1.2 })
    -- Around the fuselage from its right side over the top: the sixth
    -- and seventh of the eight are underneath.
    wire.paint(paint, f, WHITE, WHITE, WHITE, WHITE, WHITE, BELLY, BELLY, WHITE)
    for _, side in ipairs({ -1, 1 }) do
        face(f, {
            { side * 1.8, 4, 0.9 },
            { side * 17, -6, 2.3 },
            { side * 17, -8, 2.3 },
            { side * 1.8, -3, 0.9 },
        })
        wire.paint(paint, f, WING)
        local x0, x1 = side * 5.2, side * 6.8
        local b = { { x0, 1, -0.6 }, { x1, 1, -0.6 }, { x1, 5, -0.6 }, { x0, 5, -0.6 } }
        local t = { { x0, 1, 0.8 }, { x1, 1, 0.8 }, { x1, 5, 0.8 }, { x0, 5, 0.8 } }
        face(f, b)
        face(f, t)
        wire.band(f, b, t)
        wire.paint(paint, f, ENGINE)
        face(f, {
            { side * 1, -14, r + 0.8 },
            { side * 6.2, -18, r + 1.2 },
            { side * 6.2, -19.5, r + 1.2 },
            { side * 1, -18, r + 0.8 },
        })
        wire.paint(paint, f, WING)
    end
    face(f, { { 0, -12, 2 * r }, { 0, -18.5, 11.5 }, { 0, -20.5, 11.5 }, { 0, -19, 2 * r } })
    wire.paint(paint, f, FIN)
    return f, paint
end

-- In five strokes, for when it is a few dots across and the full one
-- would be a blob.
local function far()
    local s = {}
    seg(s, { 0, -20, 2 }, { 0, 19, 2 })
    seg(s, { -17, -7, 2.3 }, { 0, 1, 1 })
    seg(s, { 0, 1, 1 }, { 17, -7, 2.3 })
    seg(s, { -6.2, -18.5, 3 }, { 6.2, -18.5, 3 })
    seg(s, { 0, -15, 4 }, { 0, -19.5, 11.5 })
    return s
end

local skin, paint = faces()

return plane.aircraft({
    name = "Airliner",
    color = "accent_alt",
    shape = shape(),
    faces = skin,
    face_colors = paint,
    far = far(),
    span = 39,
    body = 4,
    chase = { 60, 120, 250, 500, 1000 },
    chase_start = 2,
    eye = { 19, 2 },
    handling = {
        max_bank = 45,
        bank_step = 15,
        max_pitch = 20,
        pitch_step = 5,
        turn_rate = 20,
        attitude_tau = 0.3,
        speed_tau = 1.5,
        start_speed = 80,
        min_speed = 40,
        max_speed = 1400,
        speed_step = 10,
        cruise = 250,
        fast_step = 50,
        ceiling = 12000,
    },
})
