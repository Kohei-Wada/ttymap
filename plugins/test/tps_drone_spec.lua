-- The flight (plugins/lua/plugin/tps): the drone, against the stand-ins of tps_stub.
local stub = require "tps_stub"

-- The presses of a terminal that sends no releases, for keys held
-- `{ key, from, to }`: each key's press, then its repeats after 0.5 s
-- every 33 ms while it is held and is the last key pressed.
local function terminal(holds)
    local presses = {}
    for _, h in ipairs(holds) do
        local stop = h[3]
        for _, o in ipairs(holds) do
            if o[2] > h[2] and o[2] < stop then stop = o[2] end
        end
        presses[#presses + 1] = { h[1], h[2] }
        local t = h[2] + 0.5
        while t < stop do
            presses[#presses + 1] = { h[1], t }
            t = t + 0.033
        end
    end
    table.sort(presses, function(a, b) return a[2] < b[2] end)
    return presses
end

-- Flies the drone at 60 Hz to `seconds` on the presses of
-- `terminal(holds)`; `each(t, go)` is called every frame, `go` its speeds
-- then: `fwd` and `up` in m/s, `turn` in degrees a second.
local function replay(holds, seconds, each)
    stub.prelude()
    stub.plugin()
    tps.setup({})
    stub.drone()
    choose("Drone")
    tick()
    local presses, i, t0 = terminal(holds), 1, clock
    while clock - t0 < seconds do
        local from = at()
        tick(1 / 60)
        local north, east = moved(from)
        local h = math.rad(from.heading)
        each(clock - t0, {
            fwd = (north * math.cos(h) + east * math.sin(h)) * 60,
            up = (model.alt - from.alt) * 60,
            turn = ((model.heading - from.heading + 180) % 360 - 180) * 60,
        })
        while presses[i] and presses[i][2] <= clock - t0 do
            press(presses[i][1])
            i = i + 1
        end
    end
end

-- Asserts from `from` to `to` seconds that `go[axis]` is past half of
-- `want` (m/s or degrees a second), or near nought where `want` is 0.
local function flies(t, go, axis, want, from, to)
    if t < from or t > to then return end
    local v = go[axis]
    local ok = want == 0 and math.abs(v) < 0.2 or want ~= 0 and v / want > 0.5
    assert(ok, axis .. " at " .. v .. ", not " .. want .. ", at " .. t)
end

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

    describe("without releases, the drone flown forward and turned", function()
        it("goes on while the turn is held, and a second after its repeats stop", function()
            replay({ { "k", 0, 6 }, { ">", 2, 3 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 3.9)
                flies(t, go, "fwd", 0, 4.4, 6)
                flies(t, go, "turn", 70, 2.6, 3)
                flies(t, go, "turn", 0, 3.3, 6)
            end)
        end)

        it("goes on through the wait after a tapped turn, and a second more", function()
            replay({ { "k", 0, 6 }, { ">", 2, 2.05 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 3.5)
                flies(t, go, "fwd", 0, 3.9, 6)
                flies(t, go, "turn", 0, 2.25, 6)
            end)
        end)

        it("goes on from turning left to turning right", function()
            replay({ { "k", 0, 6 }, { "<", 2, 3.1 }, { ">", 3, 4 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 4.9)
                flies(t, go, "fwd", 0, 5.4, 6)
                flies(t, go, "turn", -70, 2.6, 2.98)
                flies(t, go, "turn", 70, 3.6, 4)
            end)
        end)

        it("stops at once for back pressed while it goes on", function()
            replay({ { "k", 0, 6 }, { ">", 2, 3.5 }, { "j", 2.8, 2.85 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 2.79)
                flies(t, go, "fwd", -8, 3, 3.4)
                flies(t, go, "fwd", 0, 3.6, 6)
            end)
        end)

        it("stops a second after both keys are let go", function()
            replay({ { "k", 0, 3 }, { ">", 2, 3 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 3.9)
                flies(t, go, "fwd", 0, 4.4, 6)
            end)
        end)

        it("goes on when forward is pressed again, then stops as soon as without a turn", function()
            replay({ { "k", 0, 6 }, { ">", 2, 3 }, { "k", 3.3, 5 } }, 6, function(t, go)
                flies(t, go, "fwd", 8, 0.3, 5)
                flies(t, go, "fwd", 0, 5.35, 6)
                flies(t, go, "turn", 0, 3.3, 6)
            end)
        end)

        it("climbs on through a tapped turn the same", function()
            replay({ { "K", 0, 6 }, { ">", 2, 2.05 } }, 6, function(t, go)
                flies(t, go, "up", 4, 0.3, 3.5)
                flies(t, go, "up", 0, 3.9, 6)
            end)
        end)

        it("a turn held before stops as its own repeats would, with no second more", function()
            replay({ { ">", 0, 3 }, { "k", 2, 3 } }, 6, function(t, go)
                flies(t, go, "turn", 70, 0.55, 3)
                flies(t, go, "turn", 0, 3.4, 6)
            end)
        end)
    end)
end)
