-- ttymap.whats_new — what is new in each version, a few short lines that
-- `plugin.help` shows and `plugin.turn_hint` points to after an update.
-- A minor version (x.y.0) needs its lines; a patch version may have none.

local M = {}

M.lines = {
    ["0.17.0"] = {
        "Cars to drive: add ttymap/ttymap-cars",
        "Trains and buses in ttymap-directions",
        "25 large bridges at their real height",
        "Tunnels, and spray off the water",
        "Less CPU on laptops",
    },
}

-- get(version) -> the lines for `version`, its own or else its minor's,
-- and the version they are for; nil when neither has any.
function M.get(version)
    if M.lines[version] then return M.lines[version], version end
    local minor = version:match("^(%d+%.%d+)%.")
    if minor and M.lines[minor .. ".0"] then return M.lines[minor .. ".0"], minor .. ".0" end
end

return M
