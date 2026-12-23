-- ttymap.dial — round instruments in braille dots, as the compass draws
-- itself: a ring, ticks, needles, a letter and an artificial horizon on a
-- WIDTH x HEIGHT cell dial, each dot in a colour. Used by the compass and
-- the flight's dials; not part of the plugin API yet.
--
--   local d = dial.new()
--   d:ring(-135, 135); d:needle(40, "label_city")
--   dial.draw_at(frame, col, row, d:cells())

local geo = require("ttymap.geo")

local M = {}

M.WIDTH, M.HEIGHT = 13, 6
local W, H = M.WIDTH, M.HEIGHT

local DOT_BITS = { { 0x01, 0x08 }, { 0x02, 0x10 }, { 0x04, 0x20 }, { 0x40, 0x80 } }

local Dial = {}
Dial.__index = Dial

--- A blank dial. Angles are degrees clockwise from straight up.
function M.new()
    -- A braille dot is about as wide as it is tall, so a circle in dots
    -- looks round on screen.
    return setmetatable({
        layers = {},
        by_color = {},
        letters = {},
        ox = W - 0.5,
        oy = H * 2 - 0.5,
        rx = W - 1.5,
        ry = H * 2 - 1.5,
    }, Dial)
end

-- The dots of `color`; a later colour wins a cell over an earlier one,
-- "body" loses to all, and a `solo` colour shows alone in its cells.
local function layer(d, color, solo)
    color = color or "body"
    local l = d.by_color[color]
    if not l then
        l = { color = color, solo = solo, g = {} }
        for r = 1, H do
            l.g[r] = {}
            for c = 1, W do
                l.g[r][c] = 0
            end
        end
        d.by_color[color] = l
        d.layers[#d.layers + 1] = l
    end
    return l
end

function Dial:dot(x, y, color, solo)
    local cx, cy = math.floor(x + 0.5), math.floor(y + 0.5)
    if cx < 0 or cy < 0 or cx >= W * 2 or cy >= H * 4 then return end
    local g = layer(self, color, solo).g
    local r, c = cy // 4 + 1, cx // 2 + 1
    g[r][c] = g[r][c] | DOT_BITS[cy % 4 + 1][cx % 2 + 1]
end

--- The ring, whole or from `from` to `to` degrees.
function Dial:ring(from, to, color)
    if not from then
        for i = 0, 71 do
            local a = i / 72 * 2 * math.pi
            self:dot(self.ox + self.rx * math.sin(a), self.oy - self.ry * math.cos(a), color)
        end
        return
    end
    local n = math.max(1, math.floor((to - from) / 5 + 0.5))
    for i = 0, n do
        local a = math.rad(from + (to - from) * i / n)
        self:dot(self.ox + self.rx * math.sin(a), self.oy - self.ry * math.cos(a), color)
    end
end

--- A tick `len` dots long inside the ring at `deg`.
function Dial:tick(deg, len, color)
    local a = math.rad(deg)
    local s, c = math.sin(a), math.cos(a)
    for t = 0, len - 1 do
        self:dot(self.ox + (self.rx - 2 - t) * s, self.oy - (self.ry - 2 - t) * c, color)
    end
end

--- A needle from the centre towards `deg`; `opts.length` is its share of
--- the full length, `opts.tail` the colour of a short tail behind it,
--- `opts.solo` to show it alone in the cells it passes.
function Dial:needle(deg, color, opts)
    opts = opts or {}
    local a = math.rad(deg)
    local sx, sy = math.sin(a), -math.cos(a)
    local len = (math.min(self.rx, self.ry) - 3) * (opts.length or 1)
    for i = 0, 40 do
        local t = i / 40 * len
        self:dot(self.ox + sx * t, self.oy + sy * t, color, opts.solo)
    end
    if opts.tail then
        for i = 1, 12 do
            local t = i / 12 * len * 0.45
            self:dot(self.ox - sx * t, self.oy - sy * t, opts.tail)
        end
    end
end

--- `ch` in the cell just inside the ring at `deg`.
function Dial:letter(deg, ch, color)
    local a = math.rad(deg)
    local sx, sy = math.sin(a), -math.cos(a)
    local c = math.floor(self.ox / 2 + sx * (self.rx - 1) / 2) + 1
    local r = math.floor(self.oy / 4 + sy * (self.ry - 2) / 4) + 1
    c, r = math.max(1, math.min(W, c)), math.max(1, math.min(H, r))
    self.letters[(r - 1) * W + c] = { ch, color or "body" }
end

--- An artificial horizon inside the ring: a line turned by `roll`
--- (right wing down positive) and lowered `per_deg` dots a degree of
--- `pitch` (nose up positive), held at the ring's edge past it; the sky's
--- side dotted in `sky`.
function Dial:horizon(roll, pitch, line, sky, per_deg)
    local a = math.rad(roll)
    local ca, sa = math.cos(a), math.sin(a)
    local rr = math.min(self.rx, self.ry) - 2
    local off = math.max(3 - rr, math.min(rr - 3, pitch * (per_deg or 0.15)))
    for y = 0, H * 4 - 1 do
        for x = 0, W * 2 - 1 do
            local dx, dy = x - self.ox, y - self.oy
            local ex = dx * self.ry / self.rx
            if ex * ex + dy * dy <= rr * rr then
                local up = off - (dy * ca + dx * sa)
                if math.abs(up) < 0.6 then
                    self:dot(x, y, line)
                elseif up > 0 and x % 2 == 0 and y % 2 == 0 then
                    self:dot(x, y, sky)
                end
            end
        end
    end
end

--- The dial's cells: rows of `{ char, color }`, " " where no dot is.
function Dial:cells()
    local rows = {}
    for r = 1, H do
        local row = {}
        for c = 1, W do
            local lt = self.letters[(r - 1) * W + c]
            if lt then
                row[c] = { lt[1], lt[2] }
            else
                local bits, color, solo = 0, "body", nil
                for _, l in ipairs(self.layers) do
                    local b = l.g[r][c]
                    if b ~= 0 then
                        if l.solo then solo = l end
                        if l.color ~= "body" then color = l.color end
                        bits = bits | b
                    end
                end
                if solo then
                    bits, color = solo.g[r][c], solo.color
                end
                row[c] = { bits == 0 and " " or utf8.char(0x2800 + bits), color }
            end
        end
        rows[r] = row
    end
    return rows
end

local function text(row, from, to)
    local t = {}
    for c = from, to or #row do
        t[#t + 1] = row[c][1]
    end
    return table.concat(t)
end

--- One row of cells at `rows_in` from `anchor`'s corner, ground and all.
--- `text_anchored` draws one colour per call and right-aligns, so the row
--- is drawn whole in `base`, then each run of another colour is redrawn
--- from its start to the row's end and what follows it back in `base`.
function M.draw_anchored(frame, anchor, rows_in, row, base)
    frame:text_anchored(anchor, rows_in, text(row, 1), base)
    local c = 1
    while c <= #row do
        local color = row[c][2]
        if color ~= "body" then
            local e = c
            while e < #row and row[e + 1][2] == color do
                e = e + 1
            end
            frame:text_anchored(anchor, rows_in, text(row, c), color)
            if e < #row then frame:text_anchored(anchor, rows_in, text(row, e + 1), base) end
            c = e + 1
        else
            c = c + 1
        end
    end
end

--- The cells with their top-left at map cell `col`, `row`, ground and
--- all: each row whole in "body", then each run of another colour over it.
function M.draw_at(frame, col, row, cells)
    for r, cs in ipairs(cells) do
        frame:text_at(col, row + r - 1, text(cs, 1), "body")
        local c = 1
        while c <= #cs do
            local color = cs[c][2]
            local e = c
            while e < #cs and cs[e + 1][2] == color do
                e = e + 1
            end
            if color ~= "body" then frame:text_at(col + c - 1, row + r - 1, text(cs, c, e), color) end
            c = e + 1
        end
    end
end

--- The compass: a fixed tick for ahead at the top, a needle in `needle`
--- pointing north, its tail and an N at its tip, for `heading`.
function M.compass(heading, needle)
    local d = M.new()
    d:ring()
    for t = 0, 1 do
        d:dot(d.ox, d.oy - d.ry + 2 + t)
    end
    d:needle(-heading, needle, { tail = "body" })
    d:letter(-heading, "N", needle)
    return d
end

--- The line under the compass, `NE  30°`, centred in WIDTH cells.
function M.compass_label(heading)
    local deg = math.floor(heading % 360 + 0.5) % 360
    local s = string.format("%-2s %3d°", geo.compass(deg), deg)
    return M.centre(s)
end

--- `s` centred in WIDTH cells.
function M.centre(s)
    local pad = (W - utf8.len(s)) // 2
    return string.rep(" ", pad) .. s .. string.rep(" ", W - pad - utf8.len(s))
end

return M
