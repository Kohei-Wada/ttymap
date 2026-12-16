-- ttymap.attribution — credits for the data plugins draw, shown on the
-- attribution line after the map's own.
--
--   local credit = require("ttymap.attribution").add("Earthquakes: USGS")
--   credit:remove()   -- when the layer is hidden

local M = {}

local credits = {}

local Credit = {}
Credit.__index = Credit

function Credit:remove()
    for i, c in ipairs(credits) do
        if c == self then
            table.remove(credits, i)
            return
        end
    end
end

--- Show `text` on the attribution line until the returned credit's
--- `:remove()`. The same text added twice shows once.
function M.add(text)
    if type(text) ~= "string" or text == "" then
        error("attribution.add: text must be a non-empty string", 2)
    end
    local c = setmetatable({ text = text }, Credit)
    credits[#credits + 1] = c
    return c
end

--- The texts added and not removed, each once, in the order added.
function M.list()
    local out, seen = {}, {}
    for _, c in ipairs(credits) do
        if not seen[c.text] then
            seen[c.text] = true
            out[#out + 1] = c.text
        end
    end
    return out
end

return M
