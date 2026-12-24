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

    it("starts the world's clock at noon UTC on 2026-01-01 and steps it", function()
        assert(ttymap.clock() == 1767268800, ttymap.clock())
        t.step(60, 1)
        assert(ttymap.clock() == 1767268860, ttymap.clock())
        local night = ttymap.set_clock { at = 1767312000, rate = 0 }
        t.step(10, 1)
        assert(ttymap.clock() == 1767312000, ttymap.clock())
        night:remove()
        assert(ttymap.clock() == 1767268870, ttymap.clock())
    end)
end)
