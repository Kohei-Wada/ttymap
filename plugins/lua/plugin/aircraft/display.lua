-- aircraft.display — formatting helpers for the aircraft panel +
-- markers. Pure functions; no state, no I/O.

local opensky = require("plugin.aircraft.opensky")

local CALLSIGN, ALT, ON_GROUND = opensky.CALLSIGN, opensky.ALT, opensky.ON_GROUND
local VELOCITY, HEADING, VRATE = opensky.VELOCITY, opensky.HEADING, opensky.VRATE

local M = {}

-- Map a true-track in degrees (0 = north, clockwise) to one of
-- eight unicode arrows. Each arrow covers a 45° sector centred on
-- its cardinal/intercardinal direction; e.g. north spans
-- [337.5°, 22.5°). Mirrors the helper that lived in the Rust
-- plugin before the takeover.
local ARROWS = { "↑", "↗", "→", "↘", "↓", "↙", "←", "↖" }

local function heading_arrow(deg)
    local n = deg % 360
    if n < 0 then n = n + 360 end
    local sector = math.floor((n + 22.5) / 45) % 8
    return ARROWS[sector + 1]
end

-- Structured line for the panel — a vec of `{ text, style }` spans
-- matching the shape `LuaCardComponent` understands. The bridge
-- highlights the selected row natively (List + ListState), so this
-- helper just paints the title in `accent` and leaves selection to
-- the host. Secondary info (altitude, ground state) renders muted.
function M.fmt(a)
    local cs = (a[CALLSIGN] or ""):gsub("^%s+", ""):gsub("%s+$", "")
    if cs == "" then cs = "(no callsign)" end
    local alt, velocity, vrate = a[ALT], a[VELOCITY], a[VRATE]
    local secondary
    if a[ON_GROUND] == true then
        secondary = "  (ground)"
    else
        local parts = {}
        if type(alt) == "number" then
            parts[#parts + 1] = string.format("%dm", math.floor(alt))
        end
        if type(velocity) == "number" then
            -- m/s → km/h.
            parts[#parts + 1] = string.format("%dkm/h", math.floor(velocity * 3.6 + 0.5))
        end
        if type(vrate) == "number" and math.abs(vrate) > 0.5 then
            parts[#parts + 1] = vrate > 0 and "↑" or "↓"
        end
        secondary = "  " .. table.concat(parts, " ")
    end
    return {
        { text = cs,        style = "accent" },
        { text = secondary, style = "muted" },
    }
end

function M.marker_for(a)
    if a[ON_GROUND] == true then return "◇" end
    local heading = a[HEADING]
    if type(heading) == "number" then return heading_arrow(heading) end
    return "◆"
end

-- Where a plane's marker stands: its altitude above the ground, which
-- only the 3D view draws.
function M.marker_alt(a)
    local alt = a[ALT]
    if a[ON_GROUND] ~= true and type(alt) == "number" then return alt end
    return 0
end

return M
