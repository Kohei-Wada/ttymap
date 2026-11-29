-- red_relief — toggle the red relief image map layer (赤色立体地図),
-- drawn by the engine from GSI elevation tiles (Japan only; elsewhere
-- the map shows through unchanged).
--
-- While on, the GSI attribution sits one row above the tile
-- attribution, as GSI's terms ask ("国土地理院" plus a link to the
-- tile list, which goes out once as a notification since a terminal
-- line can't carry a link).

local MIN_ZOOM = 6  -- `map::relief::MIN_ZOOM` in the engine
local TERMS_URL = "https://maps.gsi.go.jp/development/ichiran.html"

local handle = nil  -- on_tick handle while the layer is on

local function on_tick(map)
    if not map:show_ui() then return end
    local text
    if map:zoom() < MIN_ZOOM then
        text = "Red relief: zoom in to see terrain"
    else
        text = "標高: 国土地理院"
    end
    map:text_anchored("bottom-left", 1, text, "muted")
end

local function toggle()
    if handle then
        handle:remove()
        handle = nil
        ttymap.map:set_relief_visible(false)
    else
        handle = ttymap.api.frame.on_tick(on_tick)
        ttymap.map:set_relief_visible(true)
        ttymap.notify("Red relief: 国土地理院 標高タイル " .. TERMS_URL)
    end
end

ttymap.register_palette_command({
    label  = "Toggle red relief",
    invoke = toggle,
})
