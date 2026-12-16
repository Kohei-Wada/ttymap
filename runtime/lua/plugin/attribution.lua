-- attribution — bottom-left always-on chrome showing the tile
-- provider's attribution text.
--
-- The active TileClient's attribution is read from the host at paint
-- time, so this plugin is a pure Lua file with no Rust glue. If the
-- provider returns nil/empty (custom backends without OSM data),
-- nothing is painted. Data the frame draws besides the tiles (the 3D
-- terrain) adds its credit from `frame:credits()`, and plugins add theirs
-- through `ttymap.attribution`.

local added = require("ttymap.attribution")

ttymap.on_tick(function(frame)
    if not frame:show_ui() then return end

    local parts = {}
    for _, credit in ipairs({ ttymap.tile.attribution() or "", frame:credits() or "", table.unpack(added.list()) }) do
        if credit ~= "" then parts[#parts + 1] = credit end
    end
    local text = table.concat(parts, " · ")
    if #text > 0 then
        frame:text_anchored("bottom-left", 0, text, "muted")
    end
end)
