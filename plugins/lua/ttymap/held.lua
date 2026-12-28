-- A copy of runtime/lua/ttymap/held.lua for these plugins on a ttymap
-- before it had one; the runtime's own comes first in package.path.
-- held_tests.rs keeps the two the same.
-- ttymap.held — whether a key that moves something is held, per axis: a
-- direction, -1, 0 or 1.
--
-- Where the terminal sends key releases, a key is held from `down` to
-- `up`; of two directions down, the newer wins. Elsewhere `press` is
-- called for a key's press and for each of the terminal's repeats: the
-- first press holds for the terminal's repeat delay, then each repeat
-- for a little over its interval, both learned from the repeats seen in
-- every plugin, the interval's longest gap too, since ssh bunches them.
-- The terminal repeats only the last key held, so an axis whose key was
-- held when another key came is carried while that one may yet repeat,
-- and `carry` seconds after its repeats stop: nobody can tell if it is
-- still held.
--
--   local keys = require("ttymap.held").new({ tap = { turn = 0.1 }, carry = { turn = 0 } })
--   keys:press("fwd", 1, ttymap.now())   -- in a key's `press`, without releases
--   keys:value("fwd", ttymap.now())      -- 1 while it is held

local M = {}

local learn = { delay = 0.55, interval = 0.035, jitter = 0 }
local function first_hold() return learn.delay + 0.1 end
local function repeat_hold(jitter)
    return math.min(0.3, math.max(0.1, 3 * learn.interval, 1.3 * math.max(jitter or 0, learn.jitter)))
end

local Held = {}
Held.__index = Held

function M.new(opts)
    opts = opts or {}
    return setmetatable({ tap = opts.tap or {}, carry = opts.carry or {}, slots = {}, downs = {}, newest = {} }, Held)
end

local function slot(self, axis)
    local s = self.slots[axis]
    if not s then
        s = { axis = axis, count = 0 }
        self.slots[axis] = s
    end
    return s
end

local function live(self, s, t, untapped)
    if not s.last then return false end
    local limit = s.count == 1 and (not untapped and self.tap[s.axis] or first_hold()) or repeat_hold(s.jitter)
    return t - s.last < limit
end

-- A press of `axis` toward `sign` at `t` seconds, on a terminal without releases.
function Held:press(axis, sign, t)
    local s = slot(self, axis)
    -- A gap inside a run of repeats that outlived the hold was a stall on
    -- the way: remember it so the next one is ridden through.
    if s.sign == sign and s.last and s.count >= 2 and not live(self, s, t) and t - s.last < 0.6 then
        learn.jitter = math.max(learn.jitter, t - s.last)
        s.last = t - 0.001
    end
    local gap = s.last and t - s.last
    -- A press soon after the first is the terminal's first repeat, however long its delay.
    if s.sign == sign and gap and (live(self, s, t) or s.count == 1 and gap < 1) then
        if s.count == 1 and gap > 0.15 and gap < 1 then
            learn.delay = learn.delay * 0.5 + gap * 0.5
        elseif s.count >= 2 then
            if gap < 0.15 then
                learn.interval = learn.interval * 0.8 + gap * 0.2
                learn.jitter = learn.jitter * 0.995
            end
            s.jitter = math.max(s.jitter or 0, gap)
        end
        s.count = s.count + 1
    else
        s.count, s.jitter = 1, nil
    end
    s.sign, s.last, s.carried = sign, t, false
    for _, o in pairs(self.slots) do
        if o ~= s and (live(self, o, t) or o.carried) then o.carried = true end
    end
    self.stream = s
end

-- A key of `axis` went down, where the terminal sends releases: true for
-- a new press, false for a repeat.
function Held:down(axis, sign)
    local d = self.downs[axis] or {}
    self.downs[axis] = d
    if d[sign] then return false end
    d[sign] = true
    self.newest[axis] = sign
    return true
end

-- A key of `axis` was let go: true if it was down.
function Held:up(axis, sign)
    local d = self.downs[axis]
    if not (d and d[sign]) then return false end
    d[sign] = nil
    return true
end

-- -1, 0 or 1: the direction `axis` is held toward at `t` seconds.
function Held:value(axis, t)
    local d = self.downs[axis]
    if d and next(d) then
        local newest = self.newest[axis]
        if newest and d[newest] then return newest end
        return (next(d))
    end
    local s = self.slots[axis]
    if not s then return 0 end
    if live(self, s, t) then return s.sign end
    local stream = self.stream
    if s.carried and stream and stream ~= s and live(self, stream, t - (self.carry[axis] or 1), true) then
        return s.sign
    end
    s.carried = false
    return 0
end

-- Takes back a hold of `axis` seen without releases, as when another key
-- rules it out.
function Held:forget(axis)
    local s = self.slots[axis]
    if s then
        s.carried, s.last = false, nil
    end
end

return M
