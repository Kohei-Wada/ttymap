-- The flight (plugins/lua/plugin/tps): buildings, against the stand-ins of tps_stub.
local stub = require "tps_stub"

-- The airliner, or aircraft `id` with `change`, standing still 500 m over
-- the ground, heading north.
local function parked(id, change)
    stub.prelude()
    stub.plugin()
    tps.setup({})
    stub.drone()
    stub.tower()
    local a = require("plugin.tps.aircraft." .. (id or "airliner"))
    for k, v in pairs(change or {}) do
        a[k] = v
    end
    local pose = { lon = cam.lon, lat = cam.lat, alt = 1500, heading = 0, pitch = 0, roll = 0 }
    a.step = function() end
    a.pose = function() return pose end
    choose(a.name)
    tick()
    return pose
end

-- Metres ahead, right and up of `p` the chase camera stands.
local function from_pose(p)
    local north, east = offset(last_follow, p.lon, p.lat)
    return north, east, last_follow.alt - p.alt
end

-- A tower `north`, `east` m from `p`, as `tower` makes it.
local function tower_at(p, north, east, r, top)
    local lon, lat = cam.lon, cam.lat
    cam.lon, cam.lat = p.lon, p.lat
    tower(north, east, r, top)
    cam.lon, cam.lat = lon, lat
end

local function no_wall()
    view.wall = function() return false end
    view.roof = function() return false end
end

-- Whether the camera stands in the box round the airliner's drawing.
local function in_airliner(p)
    local y, x, z = from_pose(p)
    return y > -20.5 and y < 19 and math.abs(x) < 17 and z > -0.6 and z < 11.5
end

describe("buildings", function()
    it("a plane passing beside a tower flies on as it was", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        tower(1500, 100, 20, 1800)
        press("f")
        for _ = 1, 300 do
            tick()
            assert(model.roll == 0 and model.pitch == 0, model.roll)
        end
    end)

    it("the pilot turning clear of a tower keeps the turn", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        tower(1500, 0, 40, 1800)
        press("f")
        tick()
        for _ = 1, 60 do
            press("h")
            tick()
        end
        assert(model.heading > 180 and model.heading < 350, "turned left: " .. model.heading)
    end)

    it("the drone stops at a wall and slides along it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        releases = true
        local away = tower(60, 5, 30, 2000)
        choose("Drone")
        tick()
        local from = at()
        press("e")
        press("k")
        for _ = 1, 100 do
            tick()
            assert(away() >= 30 + 1.4, away())
        end
        local north, east = moved(from)
        assert(north > 25, "went as far as the wall: " .. north)
        assert(math.abs(east) > 10, "slid round it: " .. east)
    end)

    it("the drone stands on a roof and starts out of a building", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        releases = true
        tower(0, 0, 100, 1300)
        choose("Drone")
        tick()
        near(model.alt, 1301.5, 1e-6)
        tower(0, 0, 100, 1050)
        press("J")
        ticks(1000)
        release("J")
        ticks(3)
        near(model.alt, 1051.5, 1e-6)
    end)

    it("the drone stands on a deck and flies on under one", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.deck()
        releases = true
        deck(1100)
        choose("Drone")
        tick()
        near(model.alt, 1150, 1e-6)
        press("J")
        ticks(1000)
        release("J")
        ticks(3)
        near(model.alt, 1101.5, 1e-6)
        deck(1130)
        press("K")
        ticks(1000)
        release("K")
        ticks(3)
        near(model.alt, 1130 - 2 - 0.5, 1e-6)
        local from = at()
        press("k")
        ticks(20)
        release("k")
        assert(moved(from) > 10, "flew on under it")
    end)

    it("a plane stays over a deck below it and under one above it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.deck()
        choose("Airliner")
        for _ = 1, 5 do
            tick()
        end
        local alt = model.alt
        deck(alt - 20)
        for _ = 1, 100 do
            press("J")
            tick()
            assert(model.alt >= alt - 20 + 2.5 - 1e-6, model.alt)
        end
        near(model.alt, alt - 20 + 2.5, 1e-6)
        deck(alt + 10)
        for _ = 1, 100 do
            press("K")
            tick()
            assert(model.alt <= alt + 10 - 2 - 2.5 + 1e-6, model.alt)
        end
        near(model.alt, alt + 10 - 4.5, 1e-6)
    end)

    it("a deck too low to skim under puts the plane on it never in the water", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.deck()
        stub.lowest()
        view.elevation = function() return 0 end
        view.water = function() return true end
        choose("Fighter")
        tick()
        for _ = 1, 100 do
            press("J")
            tick()
        end
        assert(model.alt < 3, "skimming: " .. model.alt)
        -- Its slab reaches from 1 m to 3 m: no room under it over the water.
        deck(3)
        for _ = 1, 100 do
            press("J")
            tick()
            assert(lowest(model) > 0, "never in the water: " .. lowest(model))
        end
        near(model.alt, 3 + 2.5, 1e-6)
    end)

    it("the chase camera stays over a deck rising steeply behind", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.ramp()
        choose("Drone")
        tick()
        local height = ramp(model.alt - 1.5, 0.4)
        ticks(50)
        assert(last_follow.alt >= height(last_follow.lat), last_follow.alt - height(last_follow.lat))
    end)

    it("the chase camera does not stand on a roof over the deck behind", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.behind()
        choose("Drone")
        tick()
        behind(model.alt - 1.5, model.alt + 15)
        ticks(50)
        assert(last_follow.alt < model.alt + 10, last_follow.alt - model.alt)
    end)

    it("the chase camera stays back past a deck a little higher behind", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.behind()
        choose("Drone")
        tick()
        behind(model.alt + 1)
        ticks(50)
        local north = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 0.01)
        assert(last_follow.alt >= model.alt + 1, last_follow.alt - model.alt)
    end)

    it("the chase camera stays back over the deck climbing behind its aircraft", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.ramp()
        choose("Drone")
        tick()
        ramp(model.alt - 1.5, 0.3)
        ticks(50)
        local north = offset(last_follow, model.lon, model.lat)
        near(-north, 12 * math.sin(math.rad(66)), 0.01)
    end)

    it("in a tunnel the chase camera stays in its bore, not on the hill behind", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        choose("Drone")
        tick()
        local floor, lat0 = model.alt - 1.5, model.lat
        -- The hill rises behind; the bore, as `ttymap.world.tunnel` answers, runs on under it.
        view.elevation = function(_, _, lat) return lat < lat0 - 1e-5 and floor + 60 or 1000 end
        view.tunnel = function(_, _, _, alt) return alt >= floor and alt <= floor + 5 and floor or false end
        ticks(50)
        assert(last_follow.alt > floor and last_follow.alt <= floor + 5 - 0.5 + 1e-6, last_follow.alt - floor)
    end)

    it("under a low deck the chase camera stays under its slab", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.deck()
        choose("Drone")
        tick()
        deck(model.alt + 4)
        ticks(5)
        assert(last_follow.alt <= model.alt + 4 - 2 - 0.5 + 1e-6, last_follow.alt - model.alt)
    end)

    it("out from under a low deck the chase camera keeps under it and rises without a jump", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.deck()
        choose("Drone")
        tick()
        deck(model.alt + 4)
        ticks(5)
        local under = last_follow.alt
        local function smooth(n)
            local before = last_follow.alt
            for _ = 1, n do
                tick(1 / 60)
                assert(math.abs(last_follow.alt - before) < 0.5, last_follow.alt - before)
                before = last_follow.alt
            end
        end
        -- Out from under it, the camera behind still under it stays there.
        stub.behind()
        behind(model.alt + 4)
        smooth(10)
        assert(last_follow.alt <= model.alt + 4 - 2 - 0.5 + 1e-6, last_follow.alt - model.alt)
        view.deck = function() return false end
        smooth(30)
        ticks(30)
        assert(last_follow.alt > under + 2, last_follow.alt - under)
    end)

    it("the chase camera comes in short of a tower behind and goes back out", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        tower(-70, 0, 20, 1800)
        press("f")
        tick()
        tick()
        assert(distance() < 80, distance())
        ticks(100)
        near(distance(), 120, 1)
    end)

    it("a plane meeting a wall slides along it and turns with it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        local away = tower(1500, 30, 40, 1800)
        press("f")
        tick()
        for _ = 1, 300 do
            tick()
            assert(away() >= 40 + 2 + 2, "in the wall at " .. away())
        end
        local h = (model.heading + 180) % 360 - 180
        assert(math.abs(h) > 10, "turned along it: " .. model.heading)
        assert(model.alt < 1800, "went round, not over: " .. model.alt)
    end)

    it("a plane meeting a wall head on climbs its face at its own speed", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        local away = tower(1500, 0, 300, 1700)
        press("f")
        tick()
        local last = at()
        for _ = 1, 300 do
            tick()
            assert(away() >= 300 + 2 + 2 or model.alt >= 1700 + 2.5 - 1e-6, "inside at " .. away() .. " " .. model.alt)
            local north, east = moved(last)
            local up = model.alt - last.alt
            assert(math.sqrt(north * north + east * east + up * up) <= 80 * 0.1 + 0.5, "jumped " .. up)
            last = at()
        end
        assert(model.alt > 1510, "climbed its face: " .. model.alt)
        assert(math.abs((model.heading + 180) % 360 - 180) > 30, "turned along it: " .. model.heading)
    end)

    it("a plane keeps over a roof it dives at", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        tower(0, 0, 3000, 1450)
        press("f")
        tick()
        local lowest = math.huge
        for _ = 1, 300 do
            press("J")
            tick()
            lowest = math.min(lowest, model.alt)
        end
        near(lowest, 1452.5, 1e-6)
    end)

    it("a plane started in a building starts over it", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        tower(0, 0, 100, 1600)
        press("f")
        tick()
        near(model.alt, 1602.5, 1e-6)
    end)

    it("a plane flies as before where no building is met", function()
        stub.prelude()
        stub.plugin()
        tps.setup({})
        stub.drone()
        stub.tower()
        local start = { lon = cam.lon, lat = cam.lat, heading = cam.heading }
        press("f")
        tick()
        for _ = 1, 100 do
            press("l")
            press("K")
            tick()
        end
        local free = at()
        press("f")
        tick()
        cam.lon, cam.lat, cam.heading = start.lon, start.lat, start.heading
        tower(-3000, -3000, 20, 1800)
        press("f")
        tick()
        for _ = 1, 100 do
            press("l")
            press("K")
            tick()
        end
        near(model.lon, free.lon, 1e-9)
        near(model.lat, free.lat, 1e-9)
        near(model.alt, free.alt, 1e-6)
        near(model.heading, free.heading, 1e-6)
    end)

    it("a wall close behind takes the chase camera to the cockpit, the aircraft not drawn, and back", function()
        local p = parked()
        near(distance(), 120, 1)
        tower_at(p, -22, 0, 20, 5000)
        ticks(30)
        assert(model.removed, "no airliner drawn from its cockpit")
        local ahead, right, up = from_pose(p)
        near(ahead, 19, 1e-6)
        near(right, 0, 1e-6)
        near(up, 2, 1e-6)
        no_wall()
        ticks(100)
        near(distance(), 120, 1)
        assert(not model.removed, "drawn again")
    end)

    it("the chase camera never stands in the aircraft while it comes in and goes out", function()
        local p = parked()
        for round = 1, 3 do
            tower_at(p, -22 - round, 0, 20, 5000)
            for _ = 1, 30 do
                tick(1 / 30)
                assert(model.removed or not in_airliner(p), "inside, coming in")
            end
            no_wall()
            for _ = 1, 60 do
                tick(1 / 30)
                assert(model.removed or not in_airliner(p), "inside, going out")
            end
        end
    end)

    it("room behind hovering about the aircraft's length does not flicker the cockpit", function()
        local p = parked()
        local switches, was = 0, false
        for i = 1, 600 do
            tower_at(p, -20 - 26.2 - math.sin(i / 10), 0, 20, 5000)
            tick(1 / 30)
            local now = model.removed or false
            if now ~= was then switches = switches + 1 end
            was = now
        end
        assert(switches <= 1, "switched " .. switches .. " times")
    end)

    it("in a wood the chase camera keeps its distance", function()
        local p = parked()
        no_wall()
        ticks(300)
        local far = from_pose(p)
        tower_at(p, -10, 0, 3, 3000)
        local meets = view.wall
        view.wall = function(self, lon, lat, alt, heading, dist, opts)
            if opts and opts.trees == false then return false end
            return meets(self, lon, lat, alt, heading, dist, opts)
        end
        view.roof = function() return false end
        ticks(300)
        near(from_pose(p), far, 1e-6)
    end)

    it("in the cockpit by a wall the look keys and the camera steps still work", function()
        local p = parked()
        tower_at(p, -22, 0, 20, 5000)
        ticks(30)
        assert(model.removed)
        local pitch = cam.pitch
        press(">")
        press("(")
        ticks(10)
        near(cam.heading, 5, 1e-3)
        near(cam.pitch, pitch + 5, 1e-3)
        assert(model.removed, "still in the cockpit")
        press("z")
        press("z")
        ticks(10)
        assert(not model.removed and distance() == 50, distance())
        press("a")
        press("a")
        ticks(10)
        assert(model.removed, "back in the cockpit")
        no_wall()
        ticks(100)
        near(distance(), 120, 1)
        press("<")
        ticks(10)
        near((cam.heading + 180) % 360 - 180, -5, 1e-3)
    end)

    it("how far the aircraft reaches is its own, toward where the camera stands", function()
        local p = parked()
        -- Room for the camera 19 m out: past the wing, short of the tail.
        tower_at(p, -20 - 22.35, 0, 20, 5000)
        ticks(30)
        assert(model.removed, "the tail reaches past 19 m behind")
        no_wall()
        ticks(100)
        follow_opts.on_mouse({ turn = 90, tilt = 0 })
        tower_at(p, 0, -20 - 22.35, 20, 5000)
        ticks(30)
        assert(not model.removed, "the wing does not reach 19 m to the side")
        local _, right = from_pose(p)
        assert(-right > 17 and -right < 22, "out past the wing tip, short of the tail: " .. right)
    end)

    it("an aircraft with its eye at its origin looks from there by a wall", function()
        local p = parked("fighter", { eye = { 0, 0 } })
        tower_at(p, -22, 0, 20, 5000)
        ticks(30)
        assert(model.removed)
        local ahead, right, up = from_pose(p)
        near(ahead, 0, 1e-6)
        near(right, 0, 1e-6)
        near(up, 0, 1e-6)
    end)
end)
