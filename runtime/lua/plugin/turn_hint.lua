-- turn_hint — tell how to turn the camera the first time per run that
-- the map is drawn in 3D, then stop watching. And on the first frame of
-- each start a person made, until help has been opened once
-- (`plugin.help` keeps that), which keys open help and the commands.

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
    if ttymap.storage and ttymap.storage.open("help"):get("opened", false) then return end
    local hint = ": commands"
    for _, row in ipairs(ttymap.keymap.list()) do
        if row.id == "help" and row.keys[1] then hint = row.keys[1] .. " help · " .. hint end
    end
    ttymap.notify(hint)
end)
