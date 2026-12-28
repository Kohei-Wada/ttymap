-- The palette commands of satellite and tps answer to the keys ttymap.keymap.set binds to their ids.
local t = require "ttymap.test"

local function has(text) return t.screen():find(text, 1, true) ~= nil end

describe("palette ids", function()
    it("toggles the satellites on the key bound to satellite", function()
        ttymap.keymap.set("satellite", "x")
        require "plugin.satellite"
        t.http("celestrak.org", "")
        t.keys("x")
        assert(has("╭ satellite"), "opened")
        t.keys("x")
        assert(not has("╭ satellite"), "closed")
    end)

    it("runs the flight's commands on the keys bound to tps_fly and tps_look_back_toggle", function()
        ttymap.keymap.set("tps_fly", "F")
        ttymap.keymap.set("tps_look_back_toggle", "V")
        require("plugin.tps").setup {}
        t.keys("F")
        assert(has("fly>"), "fly")
        t.keys("Esc", "V")
        assert(has("Flight: look back off"), "look back")
    end)
end)
