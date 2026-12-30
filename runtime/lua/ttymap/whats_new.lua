-- ttymap.whats_new — what is new in each version, a few items that
-- `plugin.help` shows and `plugin.turn_hint` points to after an update,
-- each `{ name, a line that explains it }`. A minor version (x.y.0)
-- needs its items; a patch version may have none.

local M = {}

M.lines = {
    ["0.22.0"] = {
        { "Solid trees", "Cars and aircraft stop at the trees they meet" },
        { "Update ttymap-cars", "Run Update plugins, or a bus can get stuck in trees" },
        { "Weather in the sky", "Clouds, rain, snow: ttymap-weather with sky = true" },
        { "For plugin authors", "ttymap.map.set_weather sets the 3D view's weather" },
    },
    ["0.21.0"] = {
        { "Boats on small rivers", "ttymap-boats goes up rivers, canals and streams" },
        { "Truer ground in 3D", "Heights from Mapterhorn, closer to the real ones" },
        { "Smoother far jumps in 3D", "About twice the frames on a laptop" },
        { "Rivers and bays filled in 3D", "Water reaches its banks on uneven ground" },
        { "tile.source is gone", "Delete the line that sets it from your init.lua" },
    },
    ["0.20.0"] = {
        { "Drive a boat", "ttymap-boats: add it to ttymap.pack in init.lua" },
        { "Ride the dragon", "ttymap-creatures now adds it to Fly by itself" },
        { "For plugin authors", "ttymap.held tells whether a key is held" },
    },
    ["0.19.0"] = {
        { "Wind on the map", "ttymap-weather: add it to ttymap.pack in init.lua" },
        { "Restart ttymap", "In the : palette: loads updates, keeps the view" },
        { "A key for any plugin", "Each default plugin's command has an id to bind" },
    },
    ["0.18.0"] = {
        { "Drive through tunnels", "A car goes through a road tunnel, lit inside" },
        { "Shadows", "An aircraft or a car lays its shadow below it" },
        { "Rivers and trees in 3D", "Rivers as water; trees in the near woods" },
        { "Fly low over water", "As low as the aircraft's own shape lets it" },
        { "The engine on another machine", "runtime.engine_command, such as ssh" },
    },
    ["0.17.0"] = {
        { "Drive a car", "ttymap-cars: add it to ttymap.pack in init.lua" },
        { "Trains and buses in Directions", "ttymap-directions plans a journey leaving now" },
        { "Large bridges at their real height", "25 of them, such as the Golden Gate" },
        { "Tunnels and spray", "Tunnels from a dark mouth; spray off the water" },
        { "Less CPU on laptops", "A low flight over Tokyo: 2.5 cores, was 3.5" },
    },
}

-- get(version) -> the items for `version`, its own or else its minor's,
-- and the version they are for; nil when neither has any.
function M.get(version)
    if M.lines[version] then return M.lines[version], version end
    local minor = version:match("^(%d+%.%d+)%.")
    if minor and M.lines[minor .. ".0"] then return M.lines[minor .. ".0"], minor .. ".0" end
end

return M
