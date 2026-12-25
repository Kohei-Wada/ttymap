-- The flight (plugins/lua/plugin/tps): the drone, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("the drone", function()
    it("the drone takes the map keys and its own while it flies", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        choose("Drone")
        tick()
        local want = {
            k = "drone_fwd",
            Up = "drone_fwd",
            j = "drone_back",
            Down = "drone_back",
            h = "drone_left",
            Left = "drone_left",
            l = "drone_right",
            Right = "drone_right",
            ["<"] = "drone_turn_left",
            [">"] = "drone_turn_right",
            ["("] = "drone_look_up",
            [")"] = "drone_look_down",
            K = "drone_up",
            J = "drone_down",
            e = "drone_speed",
            [" "] = "drone_stop",
            a = "tps_closer",
            z = "tps_farther",
        }
        for key, id in pairs(want) do
            assert(bound[key] and bound[key].id == id, key)
        end
        assert(bound.n == nil and bound.m == nil, "the map keeps n and m")
        press("f")
        assert(flight_keys() == 0, "nothing bound once it stops")
    end)

    it("the drone starts 150 m over the ground and climbs straight up", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        releases = true
        choose("Drone")
        tick()
        near(model.alt, 1150, 1e-6)
        local from = at()
        press("K")
        ticks(10)
        release("K")
        ticks(3)
        local north, east = moved(from)
        near(north, 0, 1e-6)
        near(east, 0, 1e-6)
        -- 0.2 s at half speed, 0.8 s at 4 m/s, then 0.04 s to a stop.
        near(model.alt - 1150, 0.4 + 3.2 + 0.08, 1e-6)
        press("J")
        ticks(400)
        release("J")
        ticks(3)
        near(model.alt, 1001.5, 1e-6)
    end)

    it("a held drone key moves at full speed and letting go stops it at once", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        releases = true
        choose("Drone")
        tick()
        local from = at()
        press("k")
        ticks(15)
        local north = moved(from)
        near(north, 0.8 + 1.3 * 8, 0.05)
        release("k")
        tick()
        local stopped = moved(from)
        ticks(10)
        near(moved(from), stopped, 1e-9)
        -- A tap is one small step, 0.1 s at full speed.
        from = at()
        press("l")
        release("l")
        ticks(5)
        local _, east = moved(from)
        near(east, 0.8, 1e-6)
    end)

    it("without releases a drone key moves while the repeats come", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        choose("Drone")
        tick()
        local from = at()
        press("k")
        tick()
        assert(moved(from) > 0, "moves at once")
        for _ = 1, 20 do
            press("k")
            tick()
        end
        local going = moved(from)
        ticks(5)
        local stopped = moved(from)
        assert(stopped - going < 2, "stops once the repeats stop: " .. (stopped - going))
        ticks(5)
        near(moved(from), stopped, 1e-9)
    end)

    it("the drone turns and its camera looks from straight down to sixty up", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        releases = true
        choose("Drone")
        tick()
        local heading = model.heading
        press(">")
        ticks(10)
        release(">")
        ticks(2)
        near(model.heading - heading, (0.1 + 0.8 + 0.02) * 70, 1e-6)
        near(cam.heading, model.heading, 1e-9)
        assert(last_follow.eye, "an eye")
        press("(")
        ticks(40)
        release("(")
        near(cam.pitch, 150, 1e-9)
        press(")")
        ticks(60)
        release(")")
        ticks(2)
        near(cam.pitch, 0, 1e-9)
        follow_opts.on_mouse({ turn = 30, tilt = 45 })
        tick()
        near(cam.pitch, 45, 1e-9)
        near(model.heading, (heading + 64.4 + 30) % 360, 1e-6)
    end)

    it("the drone camera stands back along its look and steps down to its own", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        choose("Drone")
        tick()
        -- 12 m back along a look 24 degrees down.
        local north = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 1e-3)
        near(last_follow.alt - model.alt, 12 * math.cos(math.rad(66)), 1e-6)
        press("a")
        tick()
        near(last_follow.lon, model.lon, 1e-9)
        near(last_follow.alt, model.alt, 1e-9)
        assert(model.removed, "no drone drawn from its own camera")
    end)

    it("near the ground the drone camera looking up swings down and keeps it in view", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        releases = true
        choose("Drone")
        tick()
        press("J")
        ticks(400)
        release("J")
        press("(")
        ticks(40)
        release("(")
        ticks(2)
        near(model.alt, 1001.5, 1e-6)
        local north, east = offset(last_follow, model.lon, model.lat)
        local run, rise = math.sqrt(north * north + east * east), last_follow.alt - model.alt
        assert(last_follow.alt >= 1001 - 1e-9, "over the ground: " .. last_follow.alt)
        near(math.sqrt(run * run + rise * rise), 12, 1e-3)
        near(cam.pitch, math.deg(math.atan(run, rise)), 1e-3)
    end)

    it("e steps the drone speed and space stops it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        releases = true
        choose("Drone")
        tick()
        press("e")
        local from = at()
        press("k")
        ticks(10)
        local north = moved(from)
        near(north, 0.2 * 0.5 * 28 + 0.8 * 28, 0.05)
        press(" ")
        tick()
        local stopped = moved(from)
        ticks(5)
        near(moved(from), stopped, 1e-9)
    end)
end)
