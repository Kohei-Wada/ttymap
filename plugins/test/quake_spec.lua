local t = require "ttymap.test"

-- A USGS feed of quakes, each { lon, lat, mag }.
local function feed(quakes)
    local features = {}
    for i, q in ipairs(quakes) do
        features[i] = ('{"geometry":{"coordinates":[%s,%s]},"properties":{"mag":%s}}'):format(q[1], q[2], q[3])
    end
    return '{"features":[' .. table.concat(features, ",") .. "]}"
end

describe("quake", function()
    it("draws the larger quake over a smaller one in its cell", function()
        -- Rat Islands, a day of USGS's feed: an M5.7 and an M4.3 50 km apart.
        t.http("earthquake.usgs.gov", feed { { 178.2, 52.354, 5.7 }, { 178.248, 51.943, 4.3 } })
        ttymap.map.set_camera { lon = 178.2, lat = 52.354, zoom = 3 }
        t.keys(":", "Toggle quakes", "Enter")
        t.step(2)
        local screen = t.screen()
        local _, big = screen:gsub("✸", "")
        local _, small = screen:gsub("·", "")
        assert(big == 1 and small == 0, big .. " ✸ and " .. small .. " ·")
    end)
end)
