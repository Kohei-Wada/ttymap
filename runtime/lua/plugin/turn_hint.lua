-- turn_hint — tell how to turn the camera the first time per run that
-- the map is drawn in 3D, then stop watching. And on the first frame of
-- each start a person made, until help has been opened once
-- (`plugin.help` keeps that), which keys open help and the commands;
-- once it has, after an update, that help says what is new.
--
-- `setup{ whats_new = false }` keeps quiet about what is new.

local options = require "ttymap.options"
local whats_new = require "ttymap.whats_new"

local M = {}

local DEFAULTS = { whats_new = true }
local o = DEFAULTS

-- Whether version `a` comes before `b`, both "x.y.z".
local function older(a, b)
    local x, y = {}, {}
    for n in a:gmatch("%d+") do
        x[#x + 1] = tonumber(n)
    end
    for n in b:gmatch("%d+") do
        y[#y + 1] = tonumber(n)
    end
    for i = 1, 3 do
        if (x[i] or 0) ~= (y[i] or 0) then return (x[i] or 0) < (y[i] or 0) end
    end
    return false
end

local turn
turn = ttymap.on_tick(function(frame)
    if frame:camera().mode ~= "3d" then return end
    turn:remove()
    ttymap.notify("Right-drag to turn the camera")
end)

local start
start = ttymap.on_tick(function()
    start:remove()
    if ttymap.scripted() then return end
    local key
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.id == "help" and row.keys[1] then key = row.keys[1] end
    end
    local seen = ttymap.storage and ttymap.storage.open("whats_new")
    if not (ttymap.storage and ttymap.storage.open("help"):get("opened", false)) then
        -- Nothing kept and help never opened: a first install has seen this version.
        if seen and seen:get("seen") == nil then seen:set("seen", ttymap.version) end
        ttymap.notify(key and key .. " help · : commands" or ": commands")
        return
    end
    local last = seen:get("seen")
    if last ~= nil and not older(last, ttymap.version) then return end
    seen:set("seen", ttymap.version)
    local lines, version = whats_new.get(ttymap.version)
    if o.whats_new and lines and (last == nil or older(last, version)) then
        ttymap.notify(
            key and ("ttymap %s: press %s for what's new"):format(ttymap.version, key)
                or ("ttymap %s: what's new is in the help"):format(ttymap.version)
        )
    end
end)

function M.setup(opts) o = options.merge(DEFAULTS, opts) end

return M
