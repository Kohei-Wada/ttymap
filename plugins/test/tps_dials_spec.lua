-- The flight (plugins/lua/plugin/tps): the dials, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("the dials", function()
    it("the dials take the place of the line the info and the compass", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        choose("Airliner")
        for _ = 1, 40 do
            look(0.1)
        end
        local l = labels()
        assert(#l == 4, #l)
        assert(l[1]:find("^ +%d+ km/h +$") and l[2]:find("^ +%d+ m high +$"), l[1] .. "|" .. l[2])
        assert(l[3]:find("°") and l[4]:find("%u+ +%d+°"), l[3] .. "|" .. l[4])
        local colors = {}
        for _, d in ipairs(drawn) do
            if d.row == 45 - 2 then colors[#colors + 1] = d.color end
        end
        assert(table.concat(colors, " ") == "body body muted muted", table.concat(colors, " "))
        assert(held.info and held.compass)
        assert(lines["bottom-left1"] == nil, "the camera's note is gone after a few seconds")
        for _, d in ipairs(drawn) do
            assert(d.row >= 45 - 8 and d.row <= 45 - 2, "above the scale bar: " .. d.row)
            assert(d.col >= 0 and d.col + utf8.len(d.text) <= 160, d.col)
        end
    end)

    it("the place shows above the dials in the numbers color on their ground", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        view.place = function() return "Nishi-Shinjuku, Shinjuku" end
        choose("Airliner")
        look(0.1)
        local at
        for k, v in pairs(lines) do
            if v:find("Nishi") then at = k end
        end
        assert(at and at:find("^bottom%-right"), tostring(at))
        assert(lines[at] == " Nishi-Shinjuku, Shinjuku ", lines[at])
        assert(line_colors[at] == "body", tostring(line_colors[at]))
    end)

    it("the camera shows for a few seconds where the line was", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        choose("Airliner")
        look(0.1)
        assert(lines["bottom-left1"]:find("^cam %d+ m$"), lines["bottom-left1"])
        for _ = 1, 31 do
            look(0.1)
        end
        assert(lines["bottom-left1"] == nil)
        press("a")
        look(0.1)
        assert(lines["bottom-left1"] and not lines["bottom-left1"]:find("km/h"), tostring(lines["bottom-left1"]))
    end)

    it("the drone has no attitude dial and notes its speed and look", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        choose("Drone")
        look(0.1)
        assert(lines["bottom-left1"]:find("^town  look [-+]%d+  cam %d+ m$"), lines["bottom-left1"])
        for _ = 1, 31 do
            look(0.1)
        end
        assert(#labels() == 3, #labels())
        assert(lines["bottom-left1"] == nil)
        press("e")
        look(0.1)
        assert(lines["bottom-left1"]:find("^fast  look"), tostring(lines["bottom-left1"]))
    end)

    it("an aircraft with a title says it in place of flight", function()
        stub.prelude()
        stub.plugin()
        stub.kart()
        local said = {}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["broken"] = function() return { name = "Broken" } end
        tps.setup({ aircraft = { "plugin.tps.aircraft.airliner", "kart", "broken" } })
        commands["Fly"]()
        assert(said[1]:find("^Flight: broken: "), said[1])
        said = {}
        choose("Kart")
        tick()
        assert(said[1] == "Drive: go", said[1])
        say = "hit a wall"
        tick()
        assert(said[2] == "Drive: hit a wall", tostring(said[2]))
        choose("Airliner")
        assert(said[3] == "Flight: Airliner", said[3])
        tick()
        choose("Kart")
        assert(said[4] == "Drive: Kart", said[4])
        tick()
        choose("Kart")
        assert(said[5] == "Drive: off", said[5])
        choose("Kart")
        tick()
        stop_kart = "crashed"
        tick()
        assert(said[#said] == "Drive: crashed", said[#said])
        stop_kart = nil
        choose("Airliner")
        tick()
        choose("Airliner")
        assert(said[#said] == "Flight: off", said[#said])
    end)

    it("an aircraft without height leaves out its dial and the others close up", function()
        stub.prelude()
        stub.plugin()
        stub.ui()
        stub.kart()
        tps.setup({ aircraft = { "kart" } })
        ui(160, 45)
        choose("Kart")
        for _ = 1, 40 do
            look(0.1)
        end
        local l = labels()
        assert(#l == 3, #l)
        assert(l[1]:find("km/h") and l[2]:find("°") and l[3]:find("%u+ +%d+°"), table.concat(l, "|"))
        for _, d in ipairs(drawn) do
            assert(not d.text:find("high"), d.text)
        end
        local cols = {}
        for _, d in ipairs(drawn) do
            if d.row == rows - 2 then cols[#cols + 1] = d.col end
        end
        assert(cols[2] - cols[1] == cols[3] - cols[2], "closed up")
    end)

    it("a level aircraft s cockpit looks along its nose with the horizon in the middle", function()
        stub.prelude()
        stub.plugin()
        stub.look()
        local kart = stub.kart()
        kart.level = true
        local pose = kart.pose
        kart.pose = function(craft)
            local p = pose(craft)
            p.pitch = hill
            return p
        end
        local said = {}
        ttymap.notify = function(msg) said[#said + 1] = msg end
        package.preload["tilted"] = function()
            local t = {}
            for k, v in pairs(kart) do
                t[k] = v
            end
            t.name, t.level = "Tilted", "yes"
            return t
        end
        tps.setup({ aircraft = { "kart", "tilted" } })
        commands["Fly"]()
        assert(said[1]:find("its level is not a boolean"), said[1])
        releases = true
        view.eye = function() return { fov = 45 } end
        view.area_height = function() return 50 end
        hill = 0
        choose("Kart")
        ticks(5)
        for _ = 1, 8 do
            press("+")
        end
        ticks(5)
        assert(last_follow.eye and model.removed, "in the cockpit")
        near(cam.pitch, 90, 1e-9)
        -- Up and down a hill it looks along the nose.
        hill = 6
        ticks(5)
        near(cam.pitch, 96, 1e-9)
        hill = -6
        ticks(5)
        near(cam.pitch, 84, 1e-9)
        hill = 0
        ticks(5)
        press("(")
        ticks(10)
        release("(")
        assert(cam.pitch > 95, "looks up: " .. cam.pitch)
        ticks(80)
        near(cam.pitch, 90, 1)
    end)

    it("an aircraft with its own line keeps it beside the dials", function()
        stub.prelude()
        stub.plugin()
        stub.ui()
        local tug = {}
        for k, v in pairs(require("plugin.tps.aircraft.airliner")) do
            tug[k] = v
        end
        tug.name, tug.note = "Tug", nil
        tug.hud = function() return "towing" end
        package.preload["tug"] = function() return tug end
        tps.setup({ aircraft = { "tug" } })
        ui(160, 45)
        choose("Tug")
        for _ = 1, 40 do
            look(0.1)
        end
        assert(lines["bottom-left1"] == "towing", tostring(lines["bottom-left1"]))
        assert(#labels() == 4)
    end)

    it("the attitude dial gives way first and below three dials the line comes back", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        choose("Airliner")
        for _, c in ipairs({
            { 160, 45, 4 },
            { 81, 30, 4 },
            { 80, 30, 3 },
            { 67, 30, 3 },
            { 66, 30, 0 },
            { 160, 19, 0 },
        }) do
            ui(c[1], c[2])
            look(0.1)
            local l = labels()
            assert(#l == c[3], c[1] .. "x" .. c[2] .. ": " .. #l)
            if c[3] == 3 then assert(l[1]:find("km/h") and l[2]:find("high") and l[3]:find("%u+ +%d+°"), l[3]) end
            if c[3] == 0 then
                assert(lines["bottom-left1"]:find("km/h") and not held.info and not held.compass, c[1])
            end
        end
    end)

    it("without the ui the line stays", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        view.show_ui = function() return false end
        choose("Airliner")
        look(0.1)
        assert(#drawn == 0 and lines["bottom-left1"]:find("km/h") and not held.compass)
    end)

    it("without the dials option the line stays", function()
        stub.prelude()
        stub.plugin()
        tps.setup({ dials = false })
        stub.ui()
        ui(160, 45)
        choose("Airliner")
        look(0.1)
        assert(#drawn == 0 and lines["bottom-left1"]:find("km/h") and not held.compass)
    end)

    it("the numbers change four times a second and the needles every frame", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(160, 45)
        choose("Fighter")
        look(0.1)
        for _ = 1, 3 do
            press("l")
        end
        local said, art, said_n, art_n = nil, nil, 0, 0
        for _ = 1, 60 do
            look(1 / 60)
            local l = labels()[4]
            local a = {}
            for _, d in ipairs(drawn) do
                if d.col >= 160 - 13 and d.row < 45 - 2 then a[#a + 1] = d.row .. ":" .. d.col .. d.text end
            end
            a = table.concat(a, "|")
            if l ~= said then
                said, said_n = l, said_n + 1
            end
            if a ~= art then
                art, art_n = a, art_n + 1
            end
            assert(utf8.len(l) == 13)
        end
        assert(said_n <= 5, "numbers: " .. said_n)
        assert(art_n > said_n, "needle: " .. art_n .. " numbers: " .. said_n)
    end)

    it("the attitude dial keeps the horizon inside and the aircraft apart", function()
        stub.prelude()
        local dial = require "ttymap.dial"
        local function sky(pitch)
            local d = dial.new()
            d:ring()
            d:horizon(0, pitch, "body", "water")
            local n = 0
            for _, row in ipairs(d:cells()) do
                for _, c in ipairs(row) do
                    if c[2] == "water" then n = n + 1 end
                end
            end
            return n
        end
        local level, climb, steep, dive = sky(0), sky(30), sky(80), sky(-80)
        assert(level < climb and climb < steep, level .. " " .. climb .. " " .. steep)
        assert(dive > 0 and steep < sky(1000) + 1, "held at the edge: " .. dive)
        -- The horizon's line still shows in a 30 degree climb.
        local d = dial.new()
        d:horizon(0, 30, "line", "water")
        local line = 0
        for _, row in ipairs(d:cells()) do
            for _, c in ipairs(row) do
                if c[2] == "line" then line = line + 1 end
            end
        end
        assert(line >= 3, line)
        -- A solo colour shows alone in its cells.
        d = dial.new()
        d:horizon(90, 0, "body", "water")
        d:dot(d.ox, d.oy, "accent", true)
        local mid = d:cells()[4]
        local c = math.floor(d.ox + 0.5) // 2 + 1 -- the dot at x 13, y 12
        assert(mid[c][2] == "accent" and mid[c][1] == utf8.char(0x2800 + 0x08), mid[c][1])
    end)

    it("a needle shows alone where it crosses a tick", function()
        stub.prelude()
        local dial = require "ttymap.dial"
        local plain, solo = dial.new(), dial.new()
        -- Height at 70 m: the needle at -10 degrees beside the long tick of 100.
        for _, d in ipairs({ plain, solo }) do
            d:tick(0, 3)
        end
        plain:needle(-10, "red")
        solo:needle(-10, "red", { solo = true })
        local function bits(d)
            local n = 0
            for _, row in ipairs(d:cells()) do
                for _, c in ipairs(row) do
                    if c[2] == "red" then n = n + utf8.codepoint(c[1]) - 0x2800 end
                end
            end
            return n
        end
        local needle = dial.new()
        needle:needle(-10, "red")
        assert(bits(solo) == bits(needle) and bits(plain) > bits(needle), bits(solo) .. " " .. bits(plain))
    end)

    it("the flight compass takes the compass needle color", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        require("ttymap.dial").compass_needle = "accent_alt"
        ui(160, 45)
        choose("Airliner")
        look(0.1)
        local found = false
        for _, d in ipairs(drawn) do
            if d.color == "accent_alt" then found = true end
        end
        require("ttymap.dial").compass_needle = nil
        assert(found)
    end)

    it("the first frame shows the speed and height it starts at", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        for _, case in ipairs({ { "Airliner", 288, 500 }, { "Fighter", 900, 500 }, { "Drone", 0, 150 } }) do
            ui(160, 45)
            choose(case[1])
            look(1 / 60)
            local l = labels()
            assert(l[1]:find("^ +" .. case[2] .. " km/h +$"), case[1] .. ": " .. l[1])
            assert(l[2]:find("^ +" .. case[3] .. " m high +$"), case[1] .. ": " .. l[2])
            choose(case[1])
        end
    end)

    it("the minimap follows the aircraft and the camera once it lands", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.ui()
        ui(200, 56)
        view.inset = function(_, spec) asked = spec end
        view.draw_inset = function() return true end
        local keep, minimap_tick = ttymap.on_tick, nil
        ttymap.on_tick = function(fn) minimap_tick = fn end
        package.loaded["plugin.minimap"] = nil -- ttymap loaded it already, on the real on_tick
        require "plugin.minimap"
        ttymap.on_tick = keep
        choose("Airliner")
        for _ = 1, 10 do
            look(0.1)
        end
        local f = tps.current()
        minimap_tick(view)
        assert(asked.lon == f.lon and asked.lat == f.lat and asked.heading == f.heading, "the aircraft")
        choose("Airliner")
        assert(tps.current() == nil)
        minimap_tick(view)
        assert(asked.lon == cam.lon and asked.lat == cam.lat and asked.heading == cam.heading, "the camera")
    end)
end)
