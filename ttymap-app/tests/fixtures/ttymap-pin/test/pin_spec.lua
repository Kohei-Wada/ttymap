local t = require "ttymap.test"

describe("pin", function()
    it("pins the map center", function()
        require "plugin.pin"
        ttymap.map.set_camera { lon = 139.7671, lat = 35.6812 }
        t.step()
        t.keys("P")
        assert(t.screen():find("pinned 139.7671, 35.6812", 1, true))
    end)

    it("fails with the whole message", function() assert(false, "one\ntwo") end)

    it("fails on an error a callback raises", function()
        ttymap.on_tick(function() error("in a tick") end)
        t.step(3)
    end)

    it("fails on a request no answer matches", function()
        ttymap.http.fetch("https://example.com/none")
        t.step()
    end)

    it("answers from what it saved", function()
        t.http("example.com/gone", 404)
        t.http("example.com/", "saved")
        local body = ttymap.http.fetch("https://example.com/body")
        local gone = ttymap.http.fetch("https://example.com/gone")
        t.step()
        assert(body:try_take() == "saved")
        assert(select(2, gone:try_take()) == "http 404")
    end)

    it("moves the clock it is given", function()
        local start = ttymap.now()
        t.step(30, 0.1)
        assert(math.abs(ttymap.now() - start - 3) < 1e-9)
    end)
end)
