-- The flight (plugins/lua/plugin/tps): over water, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("over water", function()
    it("pressed on the water it throws up spray no higher than it flies", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.skim()
        local slow, most, ahead, over, span = skim("Fighter", 0, true, "j", 2)
        assert(slow > 0 and most > 0, "spray: " .. slow .. " " .. most)
        assert(ahead < span * 0.1 and over <= 0, "none ahead of it or over it: " .. ahead .. " " .. over)
        local fast, most_fast, ahead_fast, over_fast, _, behind, colors = skim("Fighter", 0, true, "k", 2)
        assert(fast < span * 0.2, "low and flat, about the fuselage's height: " .. fast)
        assert(most_fast >= 60 and most_fast <= 300, "a mass of faces, few enough to draw fast: " .. most_fast)
        assert(behind > 150, "the band on the water reaches far back: " .. behind)
        assert(colors["#e6f2ff"] and colors.river, "near white where it starts, the water's color far back")
        assert(
            ahead_fast < span * 0.1 and over_fast <= 0,
            "none ahead or over it fast: " .. ahead_fast .. " " .. over_fast
        )
        local airliner, _, ahead_air, over_air, aspan = skim("Airliner", 0, true, nil, 2)
        assert(airliner > slow, "the airliner flies higher, its plume too: " .. airliner .. " " .. slow)
        assert(airliner < flight.CLEARANCE / 3 + 1, "a third of its height at most: " .. airliner)
        assert(ahead_air < aspan * 0.1 and over_air <= 0, ahead_air .. " " .. over_air)
    end)

    it("over water it flies as low as its own shape lets it and never in it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.lowest()
        view.elevation = function() return 0 end
        view.water = function() return true end
        local level = {}
        for _, name in ipairs({ "Fighter", "Airliner" }) do
            choose(name)
            tick()
            local least = math.huge
            for i = 1, 600 do
                press("J")
                -- Banked as far as it goes in the second half.
                if i > 300 then press("l") end
                tick()
                least = math.min(least, lowest(model))
                if i == 300 then level[name] = model.alt end
            end
            assert(least > 0.5, name .. " never in the water: " .. least)
            assert(model.alt > level[name] + 1, name .. " banked, its wing lifts it: " .. model.alt)
            choose(name)
        end
        assert(level.Fighter < 4, "the fighter skims the water: " .. level.Fighter)
        assert(level.Airliner > level.Fighter, "each by its own size: " .. level.Airliner .. " " .. level.Fighter)
        assert(level.Airliner < flight.CLEARANCE / 2, "the airliner too: " .. level.Airliner)
    end)

    it("held down over water it skims level without a bounce", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.elevation = function() return 0 end
        view.water = function() return true end
        tps.fly("airliner", { lon = cam.lon, lat = cam.lat, alt = 8, heading = 0 })
        tick()
        -- Coming down nose first, it touches without dropping faster than it flies down.
        local last, drop = model.alt, 0
        for _ = 1, 100 do
            press("J")
            tick()
            drop, last = math.max(drop, last - model.alt), model.alt
        end
        assert(drop <= tps.current().speed * 0.1 * math.sin(math.rad(20)) + 0.01, "no drop on touching: " .. drop)
        local floor, most, nose = model.alt, 0, -math.huge
        for _ = 1, 100 do
            press("J")
            tick()
            most = math.max(most, model.alt - floor)
            nose = math.max(nose, model.pitch)
        end
        assert(most < 0.5, "it stays down: " .. most)
        assert(nose < 1, "its nose is not thrown up: " .. nose)
        -- Let go, it flies on low and level.
        for _ = 1, 50 do
            tick()
        end
        assert(model.alt - floor < 2, "no climb of its own: " .. model.alt - floor)
        choose("Airliner")
    end)

    it("an empty or odd shape keeps the least gap over water", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.elevation = function() return 0 end
        view.water = function() return true end
        local odd = {
            { shape = {} },
            { shape = { { 1, 2 } }, faces = { {}, { 1, 2, 3, 4 } } },
            { shape = { { 0, 0, -3, 0, 1, -3 } }, faces = { { "x", 0, 0 } } },
        }
        for i, o in ipairs(odd) do
            local a = flight.aircraft({
                name = "Odd",
                shape = o.shape,
                faces = o.faces,
                chase = { 10 },
                eye = { 0, 0 },
                handling = FIGHTER,
            })
            local p = a.start({ lon = 139.8, lat = 35.5, heading = 0, ground = 0, alt = 30 })
            for _ = 1, 100 do
                flight.press(p, "climb", -1)
                a.step(p, 0.1, function() return 0 end)
            end
            local want = i == 3 and 3 + flight.WATER_GAP or flight.WATER_GAP
            near(p.alt, want, 0.05)
        end
    end)

    it("over_water keeps a shape's lowest point, as it is posed, a gap over the water", function()
        stub.prelude()
        local gap = flight.WATER_GAP
        -- A keel 2 m down, a nose 10 m ahead and a wingtip 10 m right.
        local floor = flight.over_water({ { { 0, 0, -2, 0, 10, 0 } }, { { 10, 0, 0, "x", 0, 0 } } })
        near(floor(nil, 0), 2 + gap)
        near(floor(10, 0, 0), 12 + gap)
        near(floor(-5, 0), 2 + gap)
        near(floor(0, -30), 5 + gap)
        near(floor(0, 0, 30), 5 + gap)
        near(flight.over_water({})(3, 20, 40), 3 + gap)
    end)

    it("a plane flies as low as over_water lets its own shape", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.elevation = function() return 0 end
        view.water = function() return true end
        local a = require("plugin.tps.aircraft.fighter")
        local floor = flight.over_water({ a.shape, a.faces or {} })
        local p = a.start({ lon = 139.8, lat = 35.5, heading = 0, ground = 0, alt = 30 })
        for i = 1, 200 do
            flight.press(p, "climb", -1)
            if i > 100 then flight.press(p, "turn", 1) end
            a.step(p, 0.1, function() return 0 end)
        end
        near(p.alt, floor(0, p.pitch, p.bank), 0.05)
    end)

    it("from the water onto land it climbs to its floor there without a jump", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Fighter")
        tick()
        local lat0 = tps.current().lat
        choose("Fighter")
        -- Water to 3 km north of the start, then land 2 m high.
        local function wet(lat) return lat < lat0 + 3000 / 111320 end
        view.water = function(_, _, lat) return wet(lat) end
        view.elevation = function(_, _, lat) return wet(lat) and 0 or 2 end
        choose("Fighter")
        tick()
        local last, most, ashore = model.alt, 0, nil
        for _ = 1, 400 do
            press("J")
            tick()
            local f = tps.current()
            if not wet(f.lat) then
                ashore = ashore or clock
                most = math.max(most, model.alt - last)
            end
            last = model.alt
        end
        assert(ashore, "it crossed the shore")
        assert(model.alt >= 2 + flight.CLEARANCE - 0.01, "over land at its floor there: " .. model.alt)
        local f = tps.current()
        assert(most < f.speed * 0.1 * 0.3, "a climb, not a jump: " .. most .. " m in a tick")
    end)

    it("pressed on the water the camera stays where it is over land", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.elevation = function() return 0 end
        local function settle(wet)
            view.water = function() return wet end
            choose("Fighter")
            tick()
            for _ = 1, 60 do
                press("k")
            end
            for _ = 1, 300 do
                press("J")
                tick()
            end
            local far, down = sight()
            local drop = cam.pitch
            choose("Fighter")
            return far, down, drop
        end
        local far, down, pitch = settle(false)
        local wet_far, wet_down, wet_pitch = settle(true)
        assert(math.abs(wet_far - far) < 1, "as far back: " .. far .. " " .. wet_far)
        assert(math.abs(wet_down - down) < 0.5, "looking down at it as much: " .. down .. " " .. wet_down)
        assert(math.abs(wet_pitch - pitch) < 0.5, "the view tilted as much: " .. pitch .. " " .. wet_pitch)
    end)

    it("along a shore the spray stays on the water", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.skim()
        -- How far left of the line the fighter starts on, along its heading,
        -- the spray reached, with the shore `shore` m left of it or none.
        local function leftmost(shore)
            choose("Fighter")
            tick()
            local f = tps.current()
            local lon0, lat0, h = f.lon, f.lat, math.rad(f.heading)
            choose("Fighter")
            local m = 6378137 * math.pi / 180
            local function side(lon, lat)
                local e, n = (lon - lon0) * m * math.cos(math.rad(lat0)), (lat - lat0) * m
                return e * math.cos(h) - n * math.sin(h)
            end
            local most = 0
            view.elevation = function() return 0 end
            view.water = function(_, lon, lat) return not shore or side(lon, lat) > -shore end
            splashes = {}
            choose("Fighter")
            tick()
            for _ = 1, 60 do
                press("k")
            end
            for _ = 1, 400 do
                press("J")
                tick()
                for _, s in ipairs(splashes) do
                    if not s.removed then
                        for _, face in ipairs(s.faces) do
                            for i = 1, #face, 3 do
                                local lon = s.lon + face[i] / (m * math.cos(math.rad(s.lat)))
                                local lat = s.lat + face[i + 1] / m
                                most = math.min(most, side(lon, lat))
                            end
                        end
                    end
                end
            end
            choose("Fighter")
            return most
        end
        local open = leftmost(nil)
        assert(open < -20, "on open water it spreads: " .. open)
        local shore = leftmost(5)
        assert(shore > -9, "to the shore 5 m off and no farther: " .. shore)
    end)

    it("no spray on land where water is unknown or from a drone hovering low", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.skim()
        skim("Fighter", 0, false, "k", 2)
        assert(#splashes == 0, "none on land")
        skim("Fighter", 0, nil, "k", 2)
        assert(#splashes == 0, "none where water is not known")
        skim("Drone", 0, true, nil, 3)
        assert(#splashes == 0, "none from a drone that stops low")
    end)

    it("a splash is cleared when the flight stops", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.skim()
        view.elevation = function() return 0 end
        view.water = function() return true end
        choose("Fighter")
        tick()
        for _ = 1, 1200 do
            press("J")
            tick()
            if live() > 0 then break end
        end
        assert(live() > 0, "it splashed")
        press("f")
        assert(live() == 0, "cleared with the flight")
    end)
end)
