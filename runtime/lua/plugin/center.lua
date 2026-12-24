-- center marker — toggle a fixed crosshair at the map's current
-- centre. Toggle pattern: when enabled, an `on_tick` subscriber is
-- registered against the bus and its `EventHandle` is held; toggle
-- off calls `:remove()` so the callback is genuinely gone from the
-- bus iteration (no per-frame `if not enabled then return end`
-- early-return cost when the marker is hidden).

-- { col, row, text } from the center cell; the middle stays open so what is there can be read.
local ARMS = { { -4, 0, "  " }, { 3, 0, "  " }, { 0, -2, " " }, { 0, 2, " " } }

local handle = nil

local function toggle()
    if handle then
        handle:remove()
        handle = nil
    else
        handle = ttymap.on_tick(function(frame)
            local cam = frame:camera()
            local c, r = frame:project(cam.lon, cam.lat)
            if not c then return end
            for _, a in ipairs(ARMS) do
                if c + a[1] >= 0 and r + a[2] >= 0 then
                    frame:text_at(c + a[1], r + a[2], a[3], "accent", { reverse = true })
                end
            end
        end)
    end
end

ttymap.register_palette_command({
    id = "center",
    label = "Toggle center marker",
    key = "c",
    invoke = toggle,
})
