-- The flight (plugins/lua/plugin/tps): aircraft another plugin brings, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("aircraft another plugin brings", function()
    it("an aircraft brought before or after setup follows the user s and stays", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        tps.bring("kart")
        assert(next(loads) == nil, "bringing loads nothing")
        tps.setup({ aircraft = { "plugin.tps.aircraft.fighter", "plugin.tps.aircraft.airliner" } })
        assert(rows() == "Fighter,Airliner,Kart", rows())
        tps.bring("plugin.tps.aircraft.drone")
        assert(rows() == "Fighter,Airliner,Kart,Drone", rows())
        choose("Kart")
        tick()
        assert(model and loads.kart == 1)
    end)

    it("the default fleet takes brought aircraft after its own and one in both once", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        tps.setup({})
        tps.bring("plugin.tps.aircraft.fighter")
        tps.bring("kart")
        tps.bring("kart")
        assert(rows() == "Airliner,Fighter,Drone,Shuttle,Kart", rows())
    end)

    it("of two with one id the first stays and the user is told once", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner" } })
        tps.bring("kart")
        tps.bring("other.kart")
        assert(rows() == "Airliner,Kart", rows())
        rows()
        local about = 0
        for _, m in ipairs(said) do
            if m:find("other.kart", 1, true) then about = about + 1 end
        end
        assert(about == 1 and said[1]:find("^Flight: other%.kart: .*kart"), said[1])
    end)

    it("a broken aircraft brought is reported once by its module", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner" } })
        package.preload["cars.broken"] = function() return { name = "Broken" } end
        tps.bring("cars.broken")
        assert(rows() == "Airliner", rows())
        rows()
        assert(#said == 1 and said[1]:find("^Flight: cars%.broken: "), said[1])
    end)

    it("leave out drops a brought aircraft by its id", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        tps.bring("kart")
        tps.bring("plugin.tps.aircraft.drone")
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner" }, leave_out = { "kart" } })
        assert(rows() == "Airliner,Drone", rows())
        assert(not loads.kart, "a left out one is not loaded")
    end)

    it("the plugin in the docs brings its aircraft when the flight loads before it", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        stub.kites("loaded")
        package.loaded["plugin.tps"] = tps
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner" } })
        tick()
        assert(rows() == "Airliner,Kart", rows())
    end)

    it("the plugin in the docs brings its aircraft when the flight loads after it", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        stub.kites("waiting")
        tick()
        tick()
        package.loaded["plugin.tps"] = tps
        pack_tps = "loaded"
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner" } })
        tick()
        assert(rows() == "Airliner,Kart", rows())
    end)

    it("the plugin in the docs stops looking when the flight is off", function()
        stub.prelude()
        stub.plugin()
        stub.brought()
        stub.kites(nil)
        local looked = 0
        local coming = require("ttymap.pack").list
        require("ttymap.pack").list = function()
            looked = looked + 1
            return coming()
        end
        tick()
        tick()
        assert(looked == 1, looked)
    end)
end)
