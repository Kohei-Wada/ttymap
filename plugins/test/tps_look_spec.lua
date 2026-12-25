-- The flight (plugins/lua/plugin/tps): looking around, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("looking around", function()
    it("a held look key swings the view round the plane and back once let go", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        press("f")
        ticks(5)
        near(off(), 0, 1e-6)
        press(">")
        ticks(2)
        near(off(), 5, 1e-6)
        ticks(10)
        near(off(), 95, 1e-6)
        for _ = 1, 10 do
            press(">")
        end
        ticks(30)
        near(off(), 95 + 270 - 360, 1e-6)
        near(model.roll, 0, 1e-6)
        release(">")
        local let_go = off()
        ticks(19)
        near(off(), let_go, 1e-6)
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
    end)

    it("a look tap is one small step the way the map turns", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        press("f")
        ticks(5)
        press("<")
        release("<")
        ticks(5)
        near(off(), -5, 1e-6)
        press(">")
        tick()
        release(">")
        ticks(3)
        near(off(), 0, 1e-6)
    end)

    it("without releases each look press is a step eased in", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        press("f")
        ticks(5)
        press(">")
        tick()
        local first = off()
        assert(first > 2 and first < 5, first)
        ticks(6)
        near(off(), 5, 1e-6)
        for _ = 1, 10 do
            press(">")
            tick()
        end
        assert(off() > 40 and off() < 55, off())
        ticks(19)
        assert(off() > 50, "holds the look a while: " .. off())
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
    end)

    it("with look back off the look stays where it was left", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ look_back = false })
        stub.look()
        press("f")
        ticks(5)
        for _ = 1, 6 do
            press("<")
        end
        press("(")
        press("(")
        ticks(10)
        near(off(), -30, 1e-6)
        local pitch = cam.pitch
        ticks(30)
        near(off(), -30, 1e-6)
        near(cam.pitch, pitch, 1e-6)
    end)

    it("the palette turns look back off and on", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        local said
        ttymap.notify = function(msg) said = msg end
        press("f")
        ticks(5)
        commands["Flight: look back"]()
        assert(said == "Flight: look back off", said)
        for _ = 1, 6 do
            press(">")
        end
        ticks(30)
        near(off(), 30, 1e-6)
        commands["Flight: look back"]()
        assert(said == "Flight: look back on", said)
        ticks(40)
        assert(math.abs(off()) < 1, "back behind: " .. off())
    end)

    it("v swings the look behind the plane at once on or off", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        press("f")
        ticks(5)
        for _ = 1, 6 do
            press(">")
        end
        ticks(10)
        near(off(), 30, 1e-6)
        assert(bound.v.id == "tps_look_back")
        press("v")
        ticks(15)
        assert(math.abs(off()) < 3, "back before the hold ends: " .. off())
        ticks(40)
        commands["Flight: look back"]()
        for _ = 1, 6 do
            press("<")
        end
        ticks(10)
        near(off(), -30, 1e-6)
        press("v")
        ticks(30)
        assert(math.abs(off()) < 1 and math.abs(cam.pitch - 75) < 1, "back behind: " .. off())
        local behind = off()
        for _ = 1, 6 do
            press("<")
        end
        ticks(40)
        near(off(), behind - 30, 1e-6)
    end)

    it("the plane turns and the view looks with their keys held together", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        press("f")
        ticks(5)
        for _ = 1, 3 do
            press("l")
        end
        press(">")
        ticks(10)
        assert(model.roll > 10, "the plane banks: " .. model.roll)
        local looking = off()
        assert(looking > 60, looking)
        release(">")
        ticks(10)
        near(off(), looking, 5)
        assert(model.roll > 30, "l still held: " .. model.roll)
        release("l")
        press("<")
        ticks(5)
        assert(off() < looking - 10, off())
        release("<")
        ticks(5)
        assert(model.roll < 30, "l let go: " .. model.roll)
    end)

    it("the look keys look in the cockpit", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        press("f")
        ticks(5)
        for _ = 1, 3 do
            press("a")
        end
        ticks(30)
        local behind = cam.heading
        press(">")
        ticks(4)
        release(">")
        tick()
        local by = (cam.heading - behind + 180) % 360 - 180
        assert(by > 10, "cockpit looks right: " .. by)
    end)

    it("the pitch keys look down and up past level and back", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        press("f")
        ticks(5)
        near(cam.pitch, 75, 1e-6)
        press(")")
        release(")")
        ticks(3)
        near(cam.pitch, 70, 1e-6)
        press("(")
        ticks(10)
        assert(last_follow.alt < model.alt, "below the plane, looking up at it")
        near(cam.pitch, 95, 1e-6)
        release("(")
        press(")")
        ticks(30)
        near(cam.pitch, 10, 1e-6)
        release(")")
        ticks(19)
        near(cam.pitch, 10, 1e-6)
        ticks(60)
        near(cam.pitch, 75, 1)
    end)

    it("tilting turns the camera round the plane which keeps its place on screen", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        releases = true
        view.eye = function() return { fov = 45, row = 0.5, min_look_down = -60 } end
        view.area_width = function() return 240 end
        view.area_height = function() return 67 end
        -- Degrees below the middle that three quarters down the map lies.
        local up = math.deg(math.atan(0.25 * 4 * 67, 240 / math.tan(math.rad(22.5))))
        local lowest, highest = math.huge, -math.huge
        local function check(ground)
            local d, look = sight()
            near(d, 120, 0.5)
            near(90 - cam.pitch + up, look, 1e-6)
            assert(cam.alt >= ground + 2 - 1e-6, "over the ground: " .. cam.alt)
            lowest, highest = math.min(lowest, look), math.max(highest, look)
        end
        choose("Fighter")
        press("z")
        ticks(5)
        press(")")
        for _ = 1, 40 do
            tick()
            check(1000)
        end
        release(")")
        press("(")
        for _ = 1, 60 do
            tick()
            check(1000)
        end
        near(highest, 80, 1e-6)
        near(lowest, -5, 1e-6)
        -- Looking up with a ridge behind and under it, it swings up round the plane.
        view.elevation = function(_, _, lat) return lat < model.lat - 1e-4 and model.alt + 10 or 1000 end
        tick()
        check(model.alt + 10)
        assert(select(2, sight()) > 0, "looks down at the plane from the ridge")
    end)

    it("looking level keeps the camera over the ground", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.look()
        -- A ridge behind the plane, which flies north.
        view.elevation = function(_, _, lat) return lat < 35.355 and 1600 or 1000 end
        press("f")
        ticks(5)
        for _ = 1, 4 do
            press("z")
        end
        mouse = follow_opts.on_mouse
        mouse({ turn = 0, tilt = 60 })
        tick()
        assert(last_follow.eye, "an eye")
        near(last_follow.alt, 1602, 1e-6)
        assert(cam.pitch < 90, "looks down at the plane from the ridge: " .. cam.pitch)
    end)

    it("f flies the last one flown at first the airliner", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        press("f")
        tick()
        assert(distance() == 120, "the airliner at first")
        press("f")
        choose("Fighter")
        tick()
        press("f")
        press("f")
        tick()
        assert(distance() == 60, "the fighter, flown last")
        press("f")
    end)
end)
