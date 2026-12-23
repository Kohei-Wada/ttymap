-- The fighter: a generic modern jet, flown as a plane (plugin.tps.plane).
-- It turns, climbs and speeds up faster than the airliner; drawn at its
-- real size, half the airliner's, its camera starts half as far away.

local plane = require("plugin.tps.plane")
local wire = require("ttymap.wire")
local seg, ring, face = wire.seg, wire.ring, wire.face

-- 17.5 m long, 11 m wingspan, twin fins canted out, 4.4 m tall. Origin
-- at the wing root, on the belly.
local function shape()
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
        for i = 1, #rings - 1 do
            seg(s, rings[i][k], rings[i + 1][k])
        end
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
        ring(s, {
            { side * 1.0, 5.0, 0.9 },
            { side * 1.6, 2.5, 0.7 },
            { side * 5.5, -2.5, 0.7 },
            { side * 5.5, -4.2, 0.7 },
            { side * 1.6, -5.0, 0.7 },
        })
        ring(s, {
            { side * 1.4, -5.6, 0.7 },
            { side * 4.0, -7.8, 0.7 },
            { side * 4.0, -9.0, 0.7 },
            { side * 1.4, -8.8, 0.7 },
        })
        ring(s, {
            { side * 1.2, -3.5, 1.4 },
            { side * 2.6, -6.5, 4.4 },
            { side * 2.6, -8.6, 4.4 },
            { side * 1.2, -8.0, 1.4 },
        })
    end
    return s
end

-- Two greys, the darker on top, with a darker radome, canopy and nozzle.
local TOP, UNDER, RADOME, CANOPY, NOZZLE = "#aab5c3", "#dde3ea", "#737d8b", "#3a5370", "#484b52"

local function faces()
    local f, paint = {}, {}
    local st = { { 5, 0.6, 0.4, 1.4 }, { 1, 1.6, 0.1, 1.6 }, { -6, 1.5, 0.1, 1.5 }, { -8.5, 1.1, 0.3, 1.2 } }
    local rings = {}
    for _, t in ipairs(st) do
        local y, w, z0, z1 = t[1], t[2], t[3], t[4]
        local zm = (z0 + z1) / 2
        rings[#rings + 1] = { { -w, y, zm }, { 0, y, z1 }, { w, y, zm }, { 0, y, z0 } }
    end
    for i = 1, #rings - 1 do
        wire.band(f, rings[i], rings[i + 1])
    end
    -- Around the fuselage from its left side over the top.
    wire.paint(paint, f, TOP, TOP, UNDER, UNDER)
    wire.cone(f, rings[1], { 0, 8.5, 0.9 })
    wire.paint(paint, f, RADOME)
    face(f, rings[#rings])
    wire.paint(paint, f, NOZZLE)
    local top, front, back = { 0, 2.8, 2.2 }, { 0, 4.8, 1.4 }, { 0, 0.5, 1.5 }
    for _, side in ipairs({ -1, 1 }) do
        local mid = { side * 0.5, 2.8, 1.6 }
        face(f, { front, mid, top })
        face(f, { top, mid, back })
        wire.paint(paint, f, CANOPY)
        face(f, {
            { side * 1.6, 2.5, 0.7 },
            { side * 5.5, -2.5, 0.7 },
            { side * 5.5, -4.2, 0.7 },
            { side * 1.6, -5.0, 0.7 },
            { side * 1.0, 5.0, 0.9 },
        })
        face(f, {
            { side * 1.4, -5.6, 0.7 },
            { side * 4.0, -7.8, 0.7 },
            { side * 4.0, -9.0, 0.7 },
            { side * 1.4, -8.8, 0.7 },
        })
        wire.paint(paint, f, TOP)
        face(f, {
            { side * 1.2, -3.5, 1.4 },
            { side * 2.6, -6.5, 4.4 },
            { side * 2.6, -8.6, 4.4 },
            { side * 1.2, -8.0, 1.4 },
        })
        wire.paint(paint, f, UNDER)
    end
    return f, paint
end

-- In a few strokes, fins drawn taller than they are so the V still shows
-- when it is a few dots across.
local function far()
    local s = {}
    seg(s, { 0, -8.5, 1 }, { 0, 8.5, 1 })
    seg(s, { -5.5, -4, 0.7 }, { 0, 4, 0.9 })
    seg(s, { 0, 4, 0.9 }, { 5.5, -4, 0.7 })
    for _, side in ipairs({ -1, 1 }) do
        seg(s, { side * 1, -5, 1.2 }, { side * 4, -8, 7 })
    end
    return s
end

local skin, paint = faces()

local MIN_SPEED, MAX_SPEED = 40, 1400

return plane.aircraft({
    name = "Fighter",
    color = "accent_alt",
    shape = shape(),
    faces = skin,
    face_colors = paint,
    far = far(),
    span = 17.5,
    body = 3.2,
    chase = { 30, 60, 120, 250, 500 },
    chase_start = 2,
    eye = { 8, 1.5 },
    -- One nozzle at the tail: x, y, z and its radius.
    exhaust = { nozzles = { { 0, -8.5, 0.75, 0.95 } }, min_speed = MIN_SPEED, max_speed = MAX_SPEED },
    handling = {
        max_bank = 75,
        bank_step = 25,
        max_pitch = 40,
        pitch_step = 10,
        turn_rate = 45,
        attitude_tau = 0.15,
        speed_tau = 0.5,
        start_speed = 250,
        min_speed = MIN_SPEED,
        max_speed = MAX_SPEED,
        speed_step = 10,
        cruise = 250,
        fast_step = 50,
        ceiling = 15000,
    },
})
