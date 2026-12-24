local pins = {}
local marks = ttymap.map.add_marks({})

ttymap.register_palette_command({
    id = "pin", key = "P", label = "Pin the map center",
    invoke = function()
        local cam = ttymap.map.camera()
        pins[#pins + 1] = { lon = cam.lon, lat = cam.lat, glyph = "●", label = "pin " .. #pins + 1 }
        marks:set(pins)
        ttymap.notify(("pinned %.4f, %.4f"):format(cam.lon, cam.lat))
    end,
})

ttymap.on_tick(function(frame)
    if #pins > 0 then
        frame:text_anchored("top-left", 0, #pins .. " pins", "muted")
    end
end)
