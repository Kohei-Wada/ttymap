-- ttymap.chrome — lets a plugin draw in place of a part of the bundled
-- chrome. The plugin holds the part each frame it draws there; the part
-- stays away while held, and comes back within two frames of the last
-- hold, however the plugin stopped.
--
--   chrome.hold("compass")          -- the plugin, each frame
--   if chrome.held("compass") then  -- the compass
--       return
--   end

local M = {}

local PARTS = { info = true, compass = true }

local frames = 0
local holds = {}

ttymap.on_tick(function() frames = frames + 1 end)

function M.hold(part)
    if not PARTS[part] then error("chrome.hold: no part " .. tostring(part), 2) end
    holds[part] = frames
end

--- Held in this frame or the last, whichever tick runs first.
function M.held(part)
    local at = holds[part]
    return at ~= nil and frames - at <= 1
end

return M
