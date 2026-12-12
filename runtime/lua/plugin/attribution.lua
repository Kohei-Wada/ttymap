-- attribution — bottom-left always-on chrome showing the tile
-- provider's attribution text.
--
-- The active TileClient's attribution is read from the host at paint
-- time, so this plugin is a pure Lua file with no Rust glue. If the
-- provider returns nil/empty (custom backends without OSM data),
-- nothing is painted. Data the frame draws besides the tiles (the 3D
-- terrain) adds its credit from `map:credits()`.

ttymap.api.frame.on_tick(function(map)
    if not map:show_ui() then return end

    local text = ttymap.tile:attribution()
    local credits = map:credits()
    if credits then
        text = text and #text > 0 and (text .. " · " .. credits) or credits
    end
    if text and #text > 0 then
        map:text_anchored("bottom-left", 0, text, "muted")
    end
end)
