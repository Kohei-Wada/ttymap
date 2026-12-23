-- The drone: a small quadcopter to look at towns from street height up
-- to 300 m, moved as plugin.tps.hover moves it. Its nearest camera is
-- its own, looking where it faces.

local hover = require("plugin.tps.hover")
local wire = require("ttymap.wire")
local seg = wire.seg

-- 1.35 m across the rotors, about a toy's size scaled up so it shows.
local function shape()
    local s = {}
    local k = 1.5
    local function line(a, b) seg(s, { a[1] * k, a[2] * k, a[3] * k }, { b[1] * k, b[2] * k, b[3] * k }) end
    local a = 0.45
    line({ -a, -a, 0 }, { a, a, 0 })
    line({ -a, a, 0 }, { a, -a, 0 })
    for _, c in ipairs({ { a, a }, { -a, a }, { a, -a }, { -a, -a } }) do
        local r = 0.22
        for i = 0, 5 do
            local t0, t1 = i * math.pi / 3, (i + 1) * math.pi / 3
            line(
                { c[1] + r * math.cos(t0), c[2] + r * math.sin(t0), 0.05 },
                { c[1] + r * math.cos(t1), c[2] + r * math.sin(t1), 0.05 }
            )
        end
    end
    line({ 0, 0, 0 }, { 0, 0.35, -0.1 })
    line({ -0.12, -0.15, -0.12 }, { 0.12, -0.15, -0.12 })
    return s
end

-- A dark body between lighter rotors.
local BODY, ROTOR = "#6a7280", "#c8ced8"

local function faces()
    local f, paint = {}, {}
    local k, a, r, b = 1.5, 0.45, 0.22, 0.12
    local function at(x, y, z) return { x * k, y * k, z * k } end
    wire.face(f, { at(-b, -b, 0), at(b, -b, 0), at(b, b, 0), at(-b, b, 0) })
    wire.paint(paint, f, BODY)
    for _, c in ipairs({ { a, a }, { -a, a }, { a, -a }, { -a, -a } }) do
        local hex = {}
        for i = 0, 5 do
            local t = i * math.pi / 3
            hex[#hex + 1] = at(c[1] + r * math.cos(t), c[2] + r * math.sin(t), 0.05)
        end
        wire.face(f, hex)
    end
    wire.paint(paint, f, ROTOR)
    return f, paint
end

local skin, paint = faces()

return hover.aircraft({
    name = "Drone",
    color = "accent_alt",
    shape = shape(),
    faces = skin,
    face_colors = paint,
    chase = { 12, 30, 60, 120 },
    chase_start = 1,
    eye = { 0, 0 },
    eye_name = "own camera",
    speeds = {
        { name = "walk", h = 1.5, v = 1.5, turn = 50 },
        { name = "town", h = 8, v = 4, turn = 70 },
        { name = "fast", h = 28, v = 10, turn = 90 },
    },
    speed = 2,
})
