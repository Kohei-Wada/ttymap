-- The flight (plugins/lua/plugin/tps): the flight, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("the flight", function()
    it("the map keys fly the plane only while it flies", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        assert(flight_keys() == 0 and bound.f.id == "tps")
        choose("Airliner")
        tick()
        local want = {
            h = "tps_left",
            Left = "tps_left",
            ["<"] = "tps_look_left",
            l = "tps_right",
            Right = "tps_right",
            [">"] = "tps_look_right",
            ["("] = "tps_look_up",
            [")"] = "tps_look_down",
            K = "tps_climb",
            J = "tps_descend",
            k = "tps_faster",
            Up = "tps_faster",
            j = "tps_slower",
            Down = "tps_slower",
            a = "tps_closer",
            ["+"] = "tps_closer",
            z = "tps_farther",
            ["-"] = "tps_farther",
        }
        for key, id in pairs(want) do
            assert(bound[key] and bound[key].id == id, key)
        end
        assert(bound.n == nil, "n keeps its map meaning")
        assert(bound.K.on_release and bound.J.on_release)
        local heading = cam.heading
        for _ = 1, 3 do
            press("l")
        end
        for _ = 1, 20 do
            tick()
        end
        local turned = (cam.heading - heading + 180) % 360 - 180
        assert(turned > 1, "l turns right: " .. turned)
        choose("Airliner")
        assert(flight_keys() == 0 and bound.f)
    end)

    it("the shuttle help names what its turn and climb keys do in orbit", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Fighter")
        assert(bound.h.label == "Flight: turn left" and bound.K.label == "Flight: nose up")
        assert(bound.o == nil, "only the shuttle has o")
        choose("Shuttle")
        assert(bound.o.label == "Flight: orbit on / off, over 100 km", bound.o.label)
        assert(utf8.len(bound.o.label) <= 36)
        assert(bound.h.label == "Flight: turn left / push in orbit", bound.h.label)
        assert(bound.l.label == "Flight: turn right / push in orbit")
        assert(bound.K.label == "Flight: nose up / push in orbit")
        assert(bound.J.label == "Flight: nose down / push in orbit")
        assert(bound.k.label == "Flight: speed up" and bound.K.on_release)
    end)

    it("the flight takes the keys the map was given", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        map_keys[1].keys = { "y" }
        choose("Airliner")
        assert(bound.y.id == "tps_left")
        assert(bound.h == nil and bound.Left == nil)
    end)

    it("zooming steps the chase camera and in past the nearest enters the cockpit", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Airliner")
        tick()
        assert(distance() == 120 and math.abs(cam.pitch - 75) < 1e-9, distance())
        press("z")
        tick()
        assert(distance() == 250)
        for _ = 1, 5 do
            press("-")
        end
        tick()
        assert(distance() == 1000)
        for _ = 1, 4 do
            press("a")
        end
        tick()
        assert(distance() == 60 and math.abs(cam.pitch - 75) < 1e-9)
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        -- An eye at the nose, the line 15 degrees down three quarters down the view.
        local up = math.deg(math.atan(0.25 * 4 * 50, 200 / math.tan(math.rad(22.5))))
        press("+")
        tick()
        assert(last_follow.eye and model.removed, "an eye, no airliner drawn")
        local at = tps.current()
        near(last_follow.alt, at.alt + 2, 1e-9)
        near(select(1, offset(last_follow, at.lon, at.lat)), 19, 1e-6)
        near(cam.pitch, 75 + up, 1e-9)
        press("+")
        tick()
        near(cam.pitch, 75 + up, 1e-9)
        press("z")
        tick()
        assert(distance() == 60 and math.abs(select(2, sight()) - 15) < 1e-9)
    end)

    it("f flies the airliner and stops whatever flies", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        press("f")
        tick()
        assert(distance() == 120, distance())
        press("f")
        assert(flight_keys() == 0)
        choose("Fighter")
        tick()
        assert(distance() == 60, distance())
        press("f")
        assert(flight_keys() == 0)
    end)

    it("the palette switches the plane in flight and stops the one flying", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Airliner")
        tick()
        local airliner = model.segments
        for _ = 1, 10 do
            press("k")
        end
        press("l")
        for _ = 1, 20 do
            tick()
        end
        local before = { cam.lon, cam.lat, cam.alt, cam.heading }
        choose("Fighter")
        assert(flight_keys() > 0, "still flying")
        tick()
        assert(model.segments ~= airliner)
        assert(distance() == 60, distance())
        near(cam.lon, before[1], 1e-3)
        near(cam.lat, before[2], 1e-3)
        near(cam.alt, before[3], 50)
        near(cam.heading, before[4], 10)
        choose("Airliner")
        assert(flight_keys() > 0, "still flying")
        tick()
        assert(model.segments == airliner and distance() == 120)
        choose("Airliner")
        assert(flight_keys() == 0)
    end)

    it("the follower releases to zoom 16 and f comes back to it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        press("f")
        tick()
        local release = follow_opts.release
        assert(release.alt == false and release.zoom == 16, tostring(release.zoom))
        last_set = nil
        follow_opts.on_cancel()
        assert(flight_keys() == 0, "stopped")
        assert(last_set == nil, "the release, set before the other move, is enough")
        press("f")
        tick()
        press("f")
        assert(last_set.alt == false and last_set.zoom == 16, tostring(last_set.zoom))
    end)

    it("the wheel steps the camera once a swipe and a drag looks around", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Airliner")
        tick()
        local mouse = follow_opts.on_mouse
        for _ = 1, 30 do
            mouse({ wheel = -1 })
        end
        tick()
        assert(distance() == 250, "one swipe, one step: " .. distance())
        for _ = 1, 3 do
            tick()
        end
        mouse({ wheel = 1 })
        tick()
        assert(distance() == 120, distance())
        local behind = cam.heading
        mouse({ turn = -40, tilt = 2 })
        mouse({ turn = -50, tilt = -12 })
        tick()
        local off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off + 90) < 1, "looks 90 degrees left: " .. off)
        assert(math.abs(cam.pitch - 65) < 1e-9, cam.pitch)
        for _ = 1, 15 do
            tick()
        end
        off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off + 90) < 1, "holds the look a while: " .. off)
        for _ = 1, 40 do
            tick()
        end
        off = (cam.heading - behind + 180) % 360 - 180
        assert(math.abs(off) < 1 and math.abs(cam.pitch - 75) < 1, "back behind: " .. off)
    end)

    it("the fighter camera goes no farther than 500 m", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Fighter")
        for _ = 1, 10 do
            press("z")
        end
        tick()
        assert(distance() == 500, distance())
    end)

    it("the chase camera looks lower to keep a banked plane on screen", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.eye = function() return { fov = 45, row = 0.75, min_look_down = 12 } end
        view.area_height = function() return 50 end
        -- Degrees the view looks lower than puts the plane three quarters down.
        local up = math.deg(math.atan(0.25 * 4 * 50, 200 / math.tan(math.rad(22.5))))
        local function lower()
            local _, look = sight()
            return 90 - cam.pitch - (look - up)
        end
        choose("Fighter")
        for _ = 1, 20 do
            tick()
        end
        near(lower(), 0)
        local drop, most = 0, 0
        for _ = 1, 20 do
            press("l")
            tick()
            local now = lower()
            assert(math.abs(now - drop) < 1.5, "no jump: " .. drop .. " -> " .. now)
            drop, most = now, math.max(most, now)
        end
        assert(most > 1, most)
        for _ = 1, 60 do
            tick()
        end
        near(lower(), 0, 0.1)
    end)

    it("it starts 500 m over the ground the finer terrain shows", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local ground = 656
        view.elevation = function() return ground end
        choose("Airliner")
        for _ = 1, 10 do
            tick()
        end
        near(model.alt, 1156)
        ground = 3700
        for _ = 1, 10 do
            tick()
        end
        near(model.alt, 4200)
        choose("Airliner")

        -- Not known before the plane starts, then known.
        ground = nil
        choose("Airliner")
        for _ = 1, 40 do
            tick()
        end
        near(model.alt, 500)
        ground = 2000
        tick()
        near(model.alt, 2500)
    end)

    it("the shuttle starts at a runway height", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Shuttle")
        for _ = 1, 5 do
            tick()
        end
        near(model.alt, 1015, 1)
    end)

    it("high up the chase camera looks past the horizon", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.shuttle_up()
        local function dip(m) return math.deg(math.acos(6371000 / (6371000 + m))) end
        local lowest = 90
        climb_shuttle(160, function() lowest = math.min(lowest, cam.pitch) end)
        local high = model.alt - 1000
        assert(high > 900000, high)
        near(cam.pitch, 90 - (dip(high) + 10), 0.5)
        assert(cam.pitch < 90 - dip(high), "past the dip: " .. cam.pitch)
        -- A look up from there still turns it, no further than it could.
        for _ = 1, 4 do
            press("(")
        end
        for _ = 1, 3 do
            tick(0.2)
        end
        assert(cam.pitch > 90 - (dip(high) + 10) + 5, cam.pitch)
        -- Low down it looks down as before.
        press("f")
        tick()
        choose("Fighter")
        for _ = 1, 10 do
            tick()
        end
        near(cam.pitch, 75, 0.5)
    end)

    it("the speed dial runs from still to each aircraft s top speed", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local dials = require("plugin.tps.dials")
        for _, id in ipairs({ "airliner", "fighter", "drone", "shuttle" }) do
            local top = dials.top_kmh(require("plugin.tps.aircraft." .. id))
            assert(dials.speed_frac(0, top) == 0, id)
            near(dials.speed_frac(top, top), 1)
            assert(dials.speed_frac(top * 1.5, top) == 1, id)
            local last = 0
            for i = 1, 1000 do
                local f = dials.speed_frac(top * i / 1000, top)
                assert(f > last, id .. " at " .. i)
                last = f
            end
        end
        near(dials.top_kmh(require("plugin.tps.aircraft.airliner")), AIRLINER.max_speed * 3.6)
        near(dials.top_kmh(require("plugin.tps.aircraft.drone")), 28 * 3.6)
        near(dials.top_kmh({ handling = { max_speed = 160 } }), 576)
        assert(dials.top_kmh({}) == 1000)
    end)

    it("the dials read km high up and fit", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        stub.shuttle_up()
        ui(160, 45)
        drawn, lines, line_colors = {}, {}, {}
        climb_shuttle(30)
        for _ = 1, 5 do
            look(0.2)
        end
        local l = labels()
        assert(l[1]:find("^ +%d+ km/h +$") and l[2]:find("^ +%d+ km high *$"), l[1] .. "|" .. l[2])
        assert(utf8.len(l[2]) <= 13, "within the dial's width: " .. l[2])
        local km = tonumber(l[2]:match("%d+"))
        assert(math.abs(km - (model.alt - 1000) / 1000) < 20, km .. " " .. model.alt)
        assert(tonumber(l[1]:match("%d+")) > 27000, l[1])
        for _, d in ipairs(drawn) do
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.text)
        end
    end)

    it("o puts the shuttle in orbit and out over 100 km and the line says which", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        local said
        ttymap.notify = function(msg) said = msg end
        ui(160, 45)
        local function line()
            for _ = 1, 5 do
                look(0.1)
            end
            return lines["bottom-left1"] or ""
        end
        choose("Shuttle")
        assert(not line():find("free flight") and not line():find("orbit"))
        press("o")
        assert(said == "Flight: orbit only over 100 km", said)
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660 })
        assert(line():find("^free flight"), line())
        press("o")
        assert(line():find("^in orbit"), line())
        press("o")
        assert(line():find("^free flight"), line())
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660, orbit = true })
        assert(line():find("^in orbit"), line())
    end)

    it("far out the chase camera keeps the earth in view", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        local half = math.deg(math.atan(2 * 50, 200 / math.tan(math.rad(22.5))))
        for _, alt in ipairs({ 100000000, 384400000 }) do
            tps.fly("shuttle", { lon = 140, lat = 36, alt = alt, heading = 60 })
            for _ = 1, 20 do
                tick()
            end
            -- The earth's middle lies straight down, cam.pitch from the view's middle.
            assert(cam.pitch < half, alt .. ": " .. cam.pitch .. " " .. half)
        end
    end)

    it("far out the cockpit looks down at the earth in the middle of the view", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        for _, alt in ipairs({ 20000000, 100000000 }) do
            tps.fly("shuttle", { lon = 140, lat = 36, alt = alt, heading = 60 })
            tick()
            for _ = 1, 8 do
                press("a")
            end
            for _ = 1, 5 do
                tick()
            end
            assert(model.removed, "in the cockpit")
            near(cam.pitch, 90 - 86, 1e-9)
        end
    end)

    it("far out the dials read km s and km and fit", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 384400000, heading = 60, speed = 14000000 })
        for _ = 1, 5 do
            look(0.1)
        end
        local l = labels()
        assert(l[1]:find("^ *%d+ km/s *$") and l[2]:find("^ *%d+ km *$"), l[1] .. "|" .. l[2])
        local kms, km = tonumber(l[1]:match("%d+")), tonumber(l[2]:match("%d+"))
        assert(math.abs(kms - 14000) < 200, kms)
        assert(math.abs(km - (model.alt - 1000) / 1000) < 20, km .. " " .. model.alt)
        for _, d in ipairs(drawn) do
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.text)
            assert(utf8.len(d.text) <= 13 or d.row ~= rows - 2, "within the dial's width: " .. d.text)
        end
    end)

    it("the start height follows no slope and yields to the pilot", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local base = 1000
        view.elevation = function(_, _, lat) return base + (lat - 35.36) * 10000 end
        choose("Airliner")
        for _ = 1, 50 do
            tick()
        end
        near(model.alt, 1500)
        press("K")
        for _ = 1, 30 do
            tick()
        end
        local alt = model.alt
        base = 1100
        tick()
        near(model.alt, alt, 5)
    end)

    it("a held key holds the bank and letting go levels out at once", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        for _ = 1, 3 do
            flight.press(p, "turn", 1)
        end
        flight.hold(p, "turn", 1, true)
        fly(p, 3)
        near(p.bank_in, AIRLINER.max_bank)
        flight.hold(p, "turn", 1, false)
        fly(p, 0.5)
        assert(p.bank_in < 0.7 * AIRLINER.max_bank, p.bank_in)
    end)

    it("a tap still holds for a moment", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        flight.press(p, "turn", 1)
        flight.hold(p, "turn", 1, true)
        fly(p, 0.1)
        flight.hold(p, "turn", 1, false)
        fly(p, 0.2)
        near(p.bank_in, AIRLINER.bank_step)
        fly(p, 1)
        assert(p.bank_in < AIRLINER.bank_step, p.bank_in)
        assert(p.heading > 91, p.heading)
    end)

    it("letting go of one key leaves the other held", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        for _ = 1, 4 do
            flight.press(p, "climb", 1)
        end
        flight.hold(p, "climb", 1, true)
        flight.press(p, "turn", 1)
        flight.hold(p, "turn", 1, true)
        flight.press(p, "turn", -1)
        flight.hold(p, "turn", -1, true)
        fly(p, 1)
        flight.hold(p, "turn", 1, false)
        fly(p, 2)
        near(p.pitch_in, 4 * AIRLINER.pitch_step)
        flight.hold(p, "turn", -1, false)
        flight.hold(p, "climb", 1, false)
        fly(p, 3)
        assert(p.pitch_in < 2, p.pitch_in)
    end)

    it("the plane turns while a key is held where releases come", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        releases = true
        press("f")
        tick()
        for _ = 1, 3 do
            press("l")
        end
        for _ = 1, 30 do
            tick()
        end
        local plane_bank = model.roll
        assert(plane_bank > 30, plane_bank)
        release("l")
        for _ = 1, 10 do
            tick()
        end
        assert(model.roll < 0.5 * plane_bank, model.roll)
    end)

    it("without releases the plane flies as before", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        press("f")
        tick()
        for _ = 1, 3 do
            press("l")
        end
        for _ = 1, 3 do
            tick()
        end
        local bank = model.roll
        release("l")
        for _ = 1, 4 do
            tick()
        end
        assert(model.roll > bank, model.roll .. " " .. bank)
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

    it("f flies the default aircraft whichever flew last", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ default = "airliner" })
        choose("Fighter")
        tick()
        press("f")
        press("f")
        tick()
        assert(distance() == 120, "the default one")
        press("f")
    end)

    it("each aircraft flies in its paint and a color from the settings is all of it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ colors = { fighter = "#ff8800" } })
        press("f")
        tick()
        assert(model.color == "accent_alt", model.color)
        assert(#model.face_colors == #model.faces and model.face_colors[1] == "#ffffff")
        local fin = model.face_colors[#model.faces]
        assert(fin ~= "#ffffff", "the fin is not the fuselage's white")
        choose("Drone")
        tick()
        assert(#model.faces == 5 and #model.face_colors == 5)
        assert(model.face_colors[1] ~= model.face_colors[2], "the body and a rotor")
        choose("Fighter")
        tick()
        assert(model.color == "#ff8800" and model.faces and model.face_colors == nil)
        press("f")
    end)

    it("the aircraft casts the engine's shadow", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        press("f")
        tick()
        assert(model.shadow == true)
        press("f")
    end)

    it("the fighter flame grows with its speed and follows it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.flame()
        choose("Fighter")
        tick()
        assert(not flame.removed and flame.sea)
        near(flame.segments[1][2], -8.5 - 1.6)
        local cruise, diamonds = flame_at(250)
        local slow, one = flame_at(40, "j")
        local fast, five = flame_at(1400, "k")
        assert(slow < 2 and slow < cruise and cruise < fast and fast > 12, slow .. " " .. cruise .. " " .. fast)
        assert(one == 1 and diamonds > 1 and five == 5, one .. " " .. diamonds .. " " .. five)
        assert(#flame.face_colors == #flame.faces and flame.face_colors[1] == "#ffd34d")
        local f = tps.current()
        assert(flame.lon == f.lon and flame.lat == f.lat and flame.alt == f.alt, "the pose drawn this frame")
        assert(flame.heading == model.heading and flame.pitch == model.pitch and flame.roll == model.roll)
    end)

    it("the flame flickers and is drawn again only when it changes", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        choose("Fighter")
        tick(0.01)
        local first = flame
        tick(0.01)
        assert(flame == first and not first.removed, "the same model within a flicker frame")
        assert(first.lat == tps.current().lat, "moved with the aircraft")
        tick(0.08)
        assert(flame ~= first and first.removed and not flame.removed, "the next flicker frame")
    end)

    it("the flame goes with the flight the fighter and its drawing", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ colors = { fighter = "#00ff00" } })
        choose("Airliner")
        tick()
        assert(flame == nil, "the airliner has none")
        choose("Fighter")
        tick()
        assert(model.color == "#00ff00" and flame.face_colors[1] == "#ffd34d", "the flame keeps its colors")
        local seen = flame
        choose("Drone")
        assert(seen.removed, "gone at the switch")
        tick()
        assert(flame == seen, "the drone has none")
        choose("Fighter")
        tick()
        assert(not flame.removed)
        for _ = 1, 3 do
            press("a")
        end
        tick()
        assert(flame.removed and model.removed, "none from the cockpit")
        press("z")
        tick()
        assert(not flame.removed)
        press("f")
        assert(flame.removed, "gone when the flight ends")
        choose("Fighter")
        tick()
        seen = flame
        follow_opts.on_cancel()
        assert(seen.removed, "gone when the map takes the camera")
    end)

    it("the afterburner option turns the flame off", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ afterburner = false })
        choose("Fighter")
        tick()
        tick()
        assert(flame == nil and model and not model.removed)
    end)

    it("a wrong option name is an error that lists the options", function()
        stub.prelude()
        stub.plugin()
        local ok, err = pcall(tps.setup, { defualt = "fighter" })
        assert(
            not ok
                and err
                    == "unknown option defualt; the options: afterburner, aircraft, colors, default, dials, leave_out, look_back",
            err
        )
    end)

    it("the list shows each aircraft and marks which flies", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        commands["Fly"]()
        local rows = palette.items()
        assert(#rows == 4, #rows)
        assert(rows[1].label == "Airliner" and rows[1].hint == "f")
        assert(rows[2].label == "Fighter" and rows[2].hint == "")
        assert(rows[3].label == "Drone")
        assert(rows[4].label == "Shuttle")
        palette.execute(2)
        commands["Fly"]()
        assert(palette.items()[2].hint == "flying")
        palette.filter("FIG")
        rows = palette.items()
        assert(#rows == 1 and rows[1].label == "Fighter")
    end)

    it("a broken aircraft module is left out with a warning", function()
        stub.prelude()
        stub.plugin()
        tps.setup({
            aircraft = {
                "plugin.tps.aircraft.airliner",
                "plugin.tps.aircraft.fighter",
                "plugin.tps.aircraft.drone",
                "no_wings",
                "not_there",
            },
        })
        local said = {}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["no_wings"] = function() return { name = "No wings" } end
        commands["Fly"]()
        assert(#palette.items() == 3)
        assert(said[1]:find("no_wings: its ", 1, true), said[1])
        assert(said[2]:find("not_there", 1, true), said[2])
        commands["Fly"]()
        assert(#said == 2, "warned once")
    end)

    it("another plugin sees each step with the time the aircraft moved by", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local seen = {}
        local h = tps.on_step(function(f, frame)
            seen[#seen + 1] = f
            assert(frame == view)
        end)
        assert(tps.current() == nil)
        choose("Fighter")
        tick(0.1)
        assert(#seen == 1)
        near(seen[1].speed, 250, 1)
        for _, dt in ipairs({ 0.016, 0.02, 0.033 }) do
            local before = seen[#seen]
            tick(dt)
            local f = seen[#seen]
            assert(f.dt == dt, f.dt)
            assert(f.lon == model.lon and f.lat == model.lat and f.alt == model.alt, "the pose drawn this frame")
            assert(f.heading == model.heading and f.pitch == model.pitch and f.roll == model.roll)
            near(f.speed, 250, 1)
            local north, east = offset(f, before.lon, before.lat)
            near(math.sqrt(north * north + east * east), 250 * dt, 0.5)
        end
        local f = tps.current()
        assert(f == seen[#seen] and f.id == "fighter" and f.name == "Fighter")
        near(f.span, 11, 1e-9)
        h:remove()
        h:remove()
        tick()
        assert(#seen == 4, "removed")
    end)

    it("another plugin is told when a flight starts switches and ends", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local told = {}
        tps.on_change(function(f) told[#told + 1] = f and f.id or "end" end)
        choose("Airliner")
        assert(#told == 0, "not before it flies")
        tick()
        tick()
        choose("Fighter")
        tick()
        press("f")
        assert(tps.current() == nil)
        choose("Drone")
        tick()
        near(tps.current().span, 2 * (0.45 + 0.22) * 1.5, 1e-9)
        follow_opts.on_cancel()
        assert(table.concat(told, " ") == "airliner fighter end drone end", table.concat(told, " "))
    end)

    it("another plugin starts a flight where how high and how fast it says", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7350 })
        tick(0.1)
        local f = tps.current()
        assert(f.id == "shuttle")
        near(f.lat, 36, 0.01)
        near(f.alt, 420000, 10)
        near(f.heading, 60, 0.1)
        near(f.speed, 7350, 10)
        tps.fly("fighter", { lon = 139, lat = 35 })
        tick(0.1)
        f = tps.current()
        assert(f.id == "fighter")
        near(f.speed, 250, 1)
        assert(not pcall(tps.fly, "glider", { lon = 0, lat = 0 }))
    end)

    it("a watcher that fails is dropped and the flight flies on", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local said
        ttymap.notify = function(msg) said = msg end
        local n = 0
        tps.on_step(function()
            n = n + 1
            error("boom")
        end)
        press("f")
        tick()
        tick()
        assert(n == 1 and said:find("boom", 1, true), tostring(said))
        assert(tps.current() and flight_keys() > 0, "still flying")
        local ok = pcall(tps.on_step, "nope")
        assert(not ok)
    end)

    it("the glider in the docs flies with the settings there", function()
        stub.prelude()
        stub.plugin()
        package.preload["glider"] = load(stub.doc_block("flight-api.md", "~/.config/ttymap/lua/glider.lua"))
        package.loaded["ttymap.pack"] = { setup = function(list) tps.setup(list[1].opts.tps) end }
        load(stub.doc_block("flight.md", "tps = {"))()
        press("f")
        tick()
        assert(distance() == 60, "f flies the fighter")
        press("f")
        local lon, lat = cam.lon, cam.lat
        choose("Glider")
        for _ = 1, 10 do
            tick()
        end
        assert(distance() == 30 and model.color == "#e0e0e0", distance())
        near(offset(model, lon, lat), 25, 0.1)
        choose("Airliner")
        tick()
        assert(model.color == "#ff8800", model.color)
    end)

    it("the shadow in the docs follows the aircraft and goes when it stops", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        local marks
        ttymap.map.add_marks = function(list)
            marks = list
            return { set = function(_, l) marks = l end }
        end
        load(stub.doc_block("flight-api.md", "plugin/shadow.lua"))()
        press("f")
        tick()
        tick()
        assert(#marks == 1 and marks[1].lon == model.lon and marks[1].lat == model.lat)
        press("f")
        assert(#marks == 0)
    end)

    -- A stand-in car of another plugin: 30 m/s top, `v` m/s north, put
    -- `hop` metres north in one step and stood still when set. Returns
    -- the cars it starts; `seen` is the last step another plugin saw.
    local function car()
        local crafts = {}
        package.preload["car"] = function()
            local a = {}
            for k, v in pairs(require("plugin.tps.aircraft.airliner")) do
                a[k] = v
            end
            a.name, a.handling, a.keys = "Car", { max_speed = 30 }, {}
            a.start = function(at)
                crafts[#crafts + 1] = { lon = at.lon, lat = at.lat, alt = at.ground, v = 20 }
                return crafts[#crafts]
            end
            a.step = function(c, dt)
                local m = c.hop or c.v * dt
                if c.hop then
                    c.hop, c.v = nil, 0
                end
                c.lat = c.lat + math.deg(m / 6378137)
            end
            a.pose = function(c) return { lon = c.lon, lat = c.lat, alt = c.alt, heading = 0, pitch = 0, roll = 0 } end
            a.hud = function() return "" end
            return a
        end
        tps.on_step(function(f) seen = f end)
        return crafts
    end

    it("a car put back on the road shows no speed it never had", function()
        stub.prelude()
        stub.plugin()
        local crafts = car()
        tps.setup({ aircraft = { "car" } })
        tps.fly("car", { lon = 139.77, lat = 35.63 })
        for _ = 1, 5 do
            tick(0.033)
        end
        near(seen.speed, 20, 0.01)
        crafts[1].hop = 300
        tick(0.033)
        assert(seen.speed <= 20 + 0.01, "the jump: " .. seen.speed)
        tick(0.033)
        near(seen.speed, 0)
        crafts[1].v = 20
        for _, dt in ipairs({ 0.033, 0.2, 0.25 }) do
            tick(dt)
            near(seen.speed, 20, 0.01)
        end
    end)

    it("a long pause between two frames keeps the speed", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        tps.fly("fighter", { lon = 139.77, lat = 35.63, alt = 3000, speed = 250 })
        for _ = 1, 5 do
            tick(0.033)
        end
        tick(3)
        near(tps.current().speed, 250, 1)
        tick(0.033)
        near(tps.current().speed, 250, 1)
    end)

    it("switching from the shuttle in orbit to a car shows the car s speed", function()
        stub.prelude()
        stub.plugin()
        car()
        tps.setup({ aircraft = { "plugin.tps.aircraft.shuttle", "car" } })
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660, orbit = true })
        tick(0.033)
        tick(0.033)
        assert(seen.speed > 7000, seen.speed)
        choose("Car")
        tick(0.033)
        assert(seen.id == "car")
        near(seen.speed, 20, 0.01)
    end)

    it("the shuttle in orbit and a fast plane read right at a low frame rate", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        tps.fly("shuttle", { lon = 140, lat = 36, alt = 420000, heading = 60, speed = 7660, orbit = true })
        for _ = 1, 4 do
            tick(0.25)
            near(tps.current().speed, 7660, 400)
        end
        tps.fly("fighter", { lon = 139.77, lat = 35.63, alt = 3000, speed = 1300 })
        for _ = 1, 4 do
            tick(0.2)
            near(tps.current().speed, 1300, 5)
        end
    end)
end)
