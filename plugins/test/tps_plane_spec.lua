-- The flight (plugins/lua/plugin/tps): the flight model, against the stand-ins of tps_stub.
local stub = require "tps_stub"

describe("the flight model", function()
    it("it flies straight and level at its speed", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 100)
        fly(p, 10)
        local north, east = offset(p, 138.7, 35.3)
        near(north, 1000, 1)
        near(east, 0, 1e-3)
        near(p.alt, 1000)
        near(p.heading, 0)
    end)

    it("a bank turns it and it levels out once the presses stop", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 90)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        flight.press(p, "turn", 1)
        assert(p.bank_in == AIRLINER.max_bank)
        fly(p, 0.5)
        assert(p.bank > 30 and p.heading > 90, p.bank .. " " .. p.heading)
        fly(p, 8)
        assert(math.abs(p.bank) < 1, p.bank)
        local turned = p.heading
        fly(p, 2)
        near(p.heading, turned, 0.5)
        flight.press(p, "turn", -1)
        fly(p, 1)
        assert(p.heading < turned, "left turns left")
    end)

    it("up climbs down descends and neither holds", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 100)
        for _ = 1, 10 do
            flight.press(p, "climb", 1)
        end
        near(p.pitch_in, AIRLINER.max_pitch)
        fly(p, 1)
        assert(p.alt > 1020, p.alt)
        fly(p, 10)
        local top = p.alt
        assert(math.abs(p.pitch) < 1, p.pitch)
        fly(p, 2)
        near(p.alt, top, 5)
        flight.press(p, "climb", -1)
        fly(p, 1)
        assert(p.alt < top)
    end)

    it("the throttle moves the speed within its range", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 0, 0, 1000, 0, 80)
        for _ = 1, 100 do
            flight.press(p, "throttle", 1)
        end
        near(p.target_speed, AIRLINER.max_speed)
        fly(p, 20)
        near(p.speed, AIRLINER.max_speed, 1)
        for _ = 1, 100 do
            flight.press(p, "throttle", -1)
        end
        fly(p, 20)
        near(p.speed, AIRLINER.min_speed, 1)
    end)

    it("the throttle steps coarser above cruise", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 0, 0, 1000, 0, 240)
        local seen = {}
        for _ = 1, 3 do
            flight.press(p, "throttle", 1)
            seen[#seen + 1] = p.target_speed
        end
        for _ = 1, 3 do
            flight.press(p, "throttle", -1)
            seen[#seen + 1] = p.target_speed
        end
        assert(table.concat(seen, " ") == "250 300 350 300 250 240", table.concat(seen, " "))
    end)

    it("it climbs faster the faster it flies", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, AIRLINER.max_speed)
        for _ = 1, 10 do
            flight.press(p, "climb", 1)
        end
        fly(p, 1)
        assert(p.alt > 1300, p.alt)
    end)

    it("the ground pushes it up and it pulls up", function()
        stub.prelude()
        local p = flight.new(AIRLINER, 138.7, 35.3, 950, 0, 100)
        for _ = 1, 10 do
            flight.press(p, "climb", -1)
        end
        assert(fly(p, 20, 900), "pushed")
        assert(p.alt >= 900 + flight.CLEARANCE)
        assert(p.pitch >= 0)
        -- Unknown ground is the sea.
        local q = flight.new(AIRLINER, 0, 0, 10, 0, 100)
        flight.press(q, "climb", -1)
        fly(q, 5, nil)
        assert(q.alt >= flight.CLEARANCE)
    end)

    it("the airliner handles as it did", function()
        stub.prelude()
        local a = AIRLINER
        local got = {
            a.max_bank,
            a.bank_step,
            a.max_pitch,
            a.pitch_step,
            a.turn_rate,
            a.attitude_tau,
            a.speed_tau,
            a.start_speed,
        }
        assert(table.concat(got, " ") == "45 15 20 5 20 0.3 1.5 80", table.concat(got, " "))
        local p = flight.new(a, 138.7, 35.3, 1000, 0)
        assert(p.speed == 80 and p.target_speed == 80)
    end)

    it("the fighter banks steeper and turns faster", function()
        stub.prelude()
        local p = flight.new(FIGHTER, 138.7, 35.3, 1000, 0)
        for _ = 1, 3 do
            flight.press(p, "turn", 1)
        end
        near(p.bank_in, FIGHTER.max_bank)
        assert(FIGHTER.max_bank > AIRLINER.max_bank)
        local h
        for i = 1, 20 do
            if i == 11 then h = p.heading end
            flight.press(p, "turn", 1)
            fly(p, 0.1)
        end
        near(p.heading - h, FIGHTER.turn_rate, 0.5)
        assert(FIGHTER.turn_rate > 2 * AIRLINER.turn_rate)
    end)

    it("the fighter climbs steeper and its speed follows sooner", function()
        stub.prelude()
        local f = flight.new(FIGHTER, 138.7, 35.3, 1000, 0, 250)
        local a = flight.new(AIRLINER, 138.7, 35.3, 1000, 0, 250)
        for _ = 1, 10 do
            flight.press(f, "climb", 1)
            flight.press(a, "climb", 1)
        end
        near(f.pitch_in, FIGHTER.max_pitch)
        fly(f, 0.5)
        fly(a, 0.5)
        local fa, aa = f.alt, a.alt
        fly(f, 0.5)
        fly(a, 0.5)
        near((f.alt - fa) * 2, 250 * math.sin(math.rad(FIGHTER.max_pitch)), 3)
        assert(f.alt - fa > 1.8 * (a.alt - aa), (f.alt - fa) .. " " .. (a.alt - aa))
        for _ = 1, 10 do
            flight.press(f, "throttle", 1)
            flight.press(a, "throttle", 1)
        end
        fly(f, 1)
        fly(a, 1)
        assert(f.speed > 650 and a.speed < 550, f.speed .. " " .. a.speed)
        assert(flight.new(FIGHTER, 0, 0, 0, 0).speed == FIGHTER.start_speed)
    end)

    it("each plane climbs to its own ceiling", function()
        stub.prelude()
        for plane, top in pairs({ [AIRLINER] = 12000, [FIGHTER] = 15000 }) do
            assert(plane.ceiling == top)
            local p = flight.new(plane, 0, 0, top - 2000, 0, AIRLINER.max_speed)
            for _ = 1, 60 do
                flight.press(p, "climb", 1)
                fly(p, 0.5)
            end
            near(p.alt, top)
        end
    end)

    it("the shuttle climbs free past 1000 km in three minutes", function()
        stub.prelude()
        local p = flight.new(SHUTTLE, 139.78, 35.55, 15, 0)
        for _ = 1, 20 do
            flight.press(p, "throttle", 1)
        end
        -- K held: the terminal repeats it 25 times a second.
        local t = 0
        while p.alt < 1000000 and t < 180 do
            flight.press(p, "climb", 1)
            flight.step(p, 0.04)
            t = t + 0.04
            assert(not p.orbit, "free at " .. p.alt)
        end
        assert(p.alt > 1000000 and t < 180, p.alt)
    end)

    it("free it crosses 100 km both ways without a jump", function()
        stub.prelude()
        local p = flight.new(SHUTTLE, 139, 35, 99000, 90, 3000)
        p.pitch, p.pitch_in = 30, 30
        local function across(want)
            local crossed = false
            for _ = 1, 100 do
                local alt, speed, heading, pitch = p.alt, p.speed, p.heading, p.pitch
                flight.step(p, 0.1)
                assert(not p.orbit, "free at " .. p.alt)
                near(p.alt - alt, 300 * math.sin(math.rad(p.pitch)), 1)
                near(p.speed, speed, 1e-6)
                near(p.heading, heading, 1e-9)
                near(p.pitch, pitch, 1e-3)
                crossed = crossed or (alt - SHUTTLE.orbit_above) * (p.alt - SHUTTLE.orbit_above) < 0
            end
            assert(crossed and (p.alt > SHUTTLE.orbit_above) == want, p.alt)
        end
        across(true)
        for _ = 1, 6 do
            flight.press(p, "climb", -1)
        end
        fly(p, 2)
        across(false)
    end)

    it("far out held k brings the moon s distance minutes away and coming down slows it", function()
        stub.prelude()
        near(flight.top(SHUTTLE, 50000), SHUTTLE.max_speed)
        near(flight.top(SHUTTLE, SHUTTLE.orbit_above), SHUTTLE.max_speed)
        near(flight.top(SHUTTLE, SHUTTLE.orbit_above + SHUTTLE.speed_reach), 2 * SHUTTLE.max_speed)
        assert(flight.top(FIGHTER, 1e9) == FIGHTER.max_speed)
        local p = flight.new(SHUTTLE, 139.78, 35.55, 15, 0)
        local t = 0
        while p.alt < 384400000 and t < 600 do
            flight.press(p, "throttle", 1)
            flight.press(p, "climb", 1)
            flight.step(p, 0.04)
            t = t + 0.04
        end
        assert(t < 300, t)
        -- Nose down, no throttle: back to the ground, slower and slower.
        for _ = 1, 15 do
            flight.press(p, "climb", -1)
        end
        local marks, last = { 1e8, 1e7, 1e6, SHUTTLE.orbit_above }, math.huge
        t = 0
        for _, m in ipairs(marks) do
            while p.alt > m and t < 600 do
                flight.step(p, 0.04)
                t = t + 0.04
            end
            assert(p.speed < last and p.speed < flight.top(SHUTTLE, m) * 1.1, m .. ": " .. p.speed)
            last = p.speed
        end
        assert(t < 300 and not p.orbit, t)
        local landed = false
        t = 0
        while t < 600 and not landed do
            if p.alt < 15000 then flight.press(p, "throttle", -1) end
            flight.press(p, "climb", -1)
            landed = flight.step(p, 0.04, 0)
            t = t + 0.04
        end
        assert(landed and p.alt == flight.CLEARANCE, p.alt)
        fly(p, 30, 0)
        near(p.speed, SHUTTLE.min_speed, 1)
    end)

    it("above hold above the nose stays and below it levels out", function()
        stub.prelude()
        local p = flight.new(SHUTTLE, 0, 0, 50000, 0, 3000)
        for _ = 1, 3 do
            flight.press(p, "climb", -1)
        end
        fly(p, 5)
        near(p.pitch, -30, 0.1)
        local low = flight.new(SHUTTLE, 0, 0, 5000, 0, 300)
        for _ = 1, 3 do
            flight.press(low, "climb", -1)
        end
        fly(low, 8)
        assert(math.abs(low.pitch) < 1, low.pitch)
        -- Without hold_above, as the fighter, it levels out high up too.
        local f = flight.new(FIGHTER, 0, 0, 14000, 0, 250)
        for _ = 1, 3 do
            flight.press(f, "climb", -1)
        end
        fly(f, 8)
        assert(math.abs(f.pitch) < 1, f.pitch)
    end)

    it("high up the least speed rises with the height", function()
        stub.prelude()
        local tau = flight.HIGH_TAU
        for _, alt in ipairs({ 30000, 60000, 100000 }) do
            local p = flight.new(SHUTTLE, 0, 0, alt, 0, 3000)
            for _ = 1, 40 do
                flight.press(p, "throttle", -1)
            end
            near(p.target_speed, SHUTTLE.min_speed)
            fly(p, 20)
            near(p.speed, SHUTTLE.min_speed + (alt - SHUTTLE.hold_above) / tau, 1)
        end
        -- Under it the throttle has the say again.
        local low = flight.new(SHUTTLE, 0, 0, 10000, 0, 3000)
        for _ = 1, 40 do
            flight.press(low, "throttle", -1)
        end
        fly(low, 15)
        near(low.speed, SHUTTLE.min_speed, 1)
    end)

    it("beside the iss with no input the shuttle stays with it for a minute", function()
        stub.prelude()
        stub.iss()
        local p = beside_iss(T)
        local worst = 0
        for i = 1, 3600 do
            flight.step(p, 1 / 60)
            if i % 60 == 0 then worst = math.max(worst, apart(p, T + i / 60)) end
        end
        assert(worst < 100, worst)
        -- However long the frames: one long one, then a hitch.
        local q = beside_iss(T)
        flight.step(q, 0.01)
        flight.step(q, 3)
        assert(apart(q, T + 3.01) < 1, apart(q, T + 3.01))
    end)

    it("switched into orbit beside the iss it stays with it and switched out flies on free", function()
        stub.prelude()
        stub.iss()
        local p = beside_iss(T, true)
        flight.step(p, 1 / 60)
        assert(not p.orbit, "free until switched")
        assert(flight.toggle(p) == nil)
        local worst = 0
        for i = 1, 3600 do
            flight.step(p, 1 / 60)
            assert(p.orbit, "in orbit")
            if i % 60 == 0 then worst = math.max(worst, apart(p, T + 1 / 60 + i / 60)) end
        end
        assert(worst < 100, worst)
        -- Out of orbit: where it was, as fast, the same way, the nose where its path went.
        local function pose(q)
            return { q.lon, q.lat, q.alt, q.speed, q.heading, q.orbit and q.gamma + q.pitch or q.pitch }
        end
        local before = pose(p)
        assert(flight.toggle(p) == nil)
        assert(not p.orbit and not p.orbiting)
        local after = pose(p)
        for i = 1, 6 do
            near(after[i], before[i], 1e-9)
        end
        local alt = p.alt
        flight.step(p, 1 / 60)
        assert(not p.orbit, "stays free")
        near(p.speed, before[4], 1e-6)
        near(p.alt - alt, before[4] / 60 * math.sin(math.rad(before[6])), 1e-3)
        -- Not below 100 km.
        local low = flight.new(SHUTTLE, 0, 0, 90000, 0, 3000)
        assert(flight.toggle(low) == "orbit only over 100 km")
        flight.step(low, 0.1)
        assert(not low.orbit)
        assert(flight.toggle(flight.new(FIGHTER, 0, 0, 200000, 0)) == "no orbit for this aircraft")
    end)

    it("in orbit slower sinks faster climbs and each press pushes a fixed step", function()
        stub.prelude()
        stub.iss()
        local function after(seconds, ...)
            local p = beside_iss(T)
            flight.step(p, 0)
            for _, k in ipairs({ ... }) do
                flight.press(p, k[1], k[2])
            end
            for _ = 1, seconds * 60 do
                flight.step(p, 1 / 60)
            end
            local _, q = iss(T + seconds)
            return p, q
        end
        local slow, q = after(60, { "throttle", -1 })
        assert(slow.alt < q.alt - 30, slow.alt - q.alt)
        local fast = after(60, { "throttle", 1 })
        assert(fast.alt > q.alt + 30, fast.alt - q.alt)
        -- Against one flown with no press: m/s faster along, right of and over its path.
        local still = after(10)
        local o = still.orbit
        local function pushed(p)
            local l, f = math.rad(still.lon), math.rad(still.lat)
            local e = { -math.sin(l), math.cos(l), 0 }
            local n = { -math.sin(f) * math.cos(l), -math.sin(f) * math.sin(l), math.cos(f) }
            local u = { math.cos(f) * math.cos(l), math.cos(f) * math.sin(l), math.sin(f) }
            local function dot(x, y) return x[1] * y[1] + x[2] * y[2] + x[3] * y[3] end
            -- Its path in space, not over the turning ground.
            local w = 7.2921158553e-5
            local v = { o[4] - w * o[2], o[5] + w * o[1], o[6] }
            local ve, vn = dot(v, e), dot(v, n)
            local h = math.sqrt(ve * ve + vn * vn)
            local ahead, right = {}, {}
            for i = 1, 3 do
                ahead[i] = (ve * e[i] + vn * n[i]) / h
                right[i] = (vn * e[i] - ve * n[i]) / h
            end
            local d = { p.orbit[4] - o[4], p.orbit[5] - o[5], p.orbit[6] - o[6] }
            return dot(d, ahead), dot(d, right), dot(d, u)
        end
        local a, r, u = pushed(after(10, { "turn", 1 }))
        near(r, flight.NUDGE, 0.02)
        near(a, 0, 0.02)
        near(u, 0, 0.02)
        _, r = pushed(after(10, { "turn", -1 }, { "turn", -1 }, { "turn", -1 }))
        near(r, -3 * flight.NUDGE, 0.05)
        _, r, u = pushed(after(10, { "climb", 1 }))
        near(u, flight.NUDGE, 0.02)
        near(r, 0, 0.02)
        _, _, u = pushed(after(10, { "climb", -1 }, { "climb", 1 }, { "climb", -1 }))
        near(u, -flight.NUDGE, 0.02)
        a = pushed(after(10, { "throttle", 1 }))
        near(a, SHUTTLE.speed_step, 0.1)
        -- And it does not bank or pitch for it.
        local p = after(1, { "turn", 1 }, { "climb", 1 })
        assert(p.bank == 0 and p.pitch == 0, p.bank .. " " .. p.pitch)
    end)

    it("in orbit it tells how far the picked satellite is and how fast it closes", function()
        stub.prelude()
        stub.iss()
        local p = beside_iss(T)
        flight.step(p, 0)
        flight.press(p, "throttle", -1)
        local apart_at, r, c = {}, nil, nil
        for i = 1, 12 * 60 do
            flight.step(p, 1 / 60)
            if i % 60 == 0 then apart_at[i / 60] = apart(p, T + i / 60) end
            if i == 10 * 60 then
                r, c = flight.closing(p, ISS, T + 10)
            end
        end
        near(r, apart_at[10], 0.01)
        -- 20 m/s slower: it falls back at about that.
        near(c, -(apart_at[11] - apart_at[9]) / 2, 0.2)
        assert(c < -15 and c > -21, c)
        assert(flight.target_line(p, T + 12) == nil, "nothing picked")
        package.loaded["plugin.satellite"] = { target = function() return { name = "ISS", tle = ISS } end }
        local line = flight.target_line(p, T + 12)
        assert(
            line:find(
                string.format(
                    "^ISS %d m, .*, opening %.0f m/s$",
                    math.floor(apart_at[12] + 0.5),
                    select(2, flight.closing(p, ISS, T + 12)) * -1
                )
            ),
            line
        )
        -- One that stands still over the ground, now: a number, not NaN.
        local propagate = ttymap.sgp4.propagate
        ttymap.sgp4.propagate = function() return { lon = 0, lat = 0, alt = 35786000, speed = 0 } end
        local far, rate = flight.closing(p, ISS)
        ttymap.sgp4.propagate = propagate
        assert(far == far and rate == rate and far > 3e7, far .. " " .. rate)
        -- Under 100 km it says nothing.
        assert(flight.target_line(flight.new(SHUTTLE, 0, 0, 50000, 0), T) == nil)
    end)

    it("in orbit it tells whether the target is ahead above or right as its presses push", function()
        stub.prelude()
        stub.iss()
        -- Where the ISS is from a shuttle pushed once from beside it, 10 s on.
        local function after(what, sign)
            local p = beside_iss(T)
            flight.step(p, 0)
            for _ = 1, 3 do
                flight.press(p, what, sign)
            end
            for _ = 1, 600 do
                flight.step(p, 1 / 60)
            end
            local a, r, u = flight.offset(p, ISS, T + 10)
            near(math.sqrt(a * a + r * r + u * u), (flight.closing(p, ISS, T + 10)), 0.01)
            return a, r, u, p
        end
        local a, r, u = after("climb", 1)
        assert(u < -25 and math.abs(a) < 10 and math.abs(r) < 1, a .. " " .. r .. " " .. u)
        a, r, u = after("turn", 1)
        assert(r < -25 and math.abs(a) < 10 and math.abs(u) < 10, a .. " " .. r .. " " .. u)
        _, r = after("turn", -1)
        assert(r > 25, r)
        local p
        a, r, u, p = after("throttle", -1)
        assert(a > 500 and math.abs(r) < 1 and math.abs(u) < 50, a .. " " .. r .. " " .. u)
        package.loaded["plugin.satellite"] = { target = function() return { name = "ISS", tle = ISS } end }
        local function m(x) return math.floor(math.abs(x) + 0.5) end
        local line = flight.target_line(p, T + 10)
        local want = string.format(
            "ISS %d m, %d m ahead, %d m %s, %d m %s, opening ",
            m((flight.closing(p, ISS, T + 10))),
            m(a),
            m(u),
            u >= 0 and "above" or "below",
            m(r),
            r >= 0 and "right" or "left"
        )
        assert(line:sub(1, #want) == want, line .. " | " .. want)
        package.loaded["plugin.satellite"] = nil
        assert(flight.offset(flight.new(SHUTTLE, 0, 0, 50000, 0), ISS, T) == nil, "not in orbit")
    end)

    it("falling out of orbit it flies on as a plane", function()
        stub.prelude()
        local p = flight.new(SHUTTLE, 139, 35, 100500, 90, 3000)
        p.pitch = -10
        flight.toggle(p)
        flight.step(p, 0)
        assert(p.orbit)
        local before
        for _ = 1, 200 do
            before = p.alt
            flight.step(p, 0.1)
            if p.alt < SHUTTLE.orbit_above then break end
        end
        assert(p.alt < SHUTTLE.orbit_above and p.alt > before - 1000, p.alt)
        assert(not p.orbit and not p.orbiting)
        local speed, heading, pitch = p.speed, p.heading, p.pitch
        fly(p, 1)
        near(p.speed, speed, 1)
        near(p.heading, heading, 0.1)
        near(p.pitch, pitch, 0.1)
    end)

    it("a switch keeps where it flies and eases into the new limits", function()
        stub.prelude()
        local p = flight.new(FIGHTER, 138.7, 35.3, 14000, 90, 600)
        for _ = 1, 3 do
            flight.press(p, "turn", 1)
        end
        fly(p, 0.5)
        local lon, lat, alt, heading, bank = p.lon, p.lat, p.alt, p.heading, p.bank
        flight.switch(p, AIRLINER)
        assert(p.lon == lon and p.lat == lat and p.alt == alt and p.heading == heading)
        assert(p.speed == 600 and p.target_speed == 600 and p.bank == bank)
        assert(p.bank_in == AIRLINER.max_bank)
        local last = p.alt
        for _ = 1, 600 do
            fly(p, 0.1)
            assert(p.alt <= last and last - p.alt < 0.1 * 600, "sinks smoothly: " .. last .. " -> " .. p.alt)
            last = p.alt
        end
        near(p.alt, AIRLINER.ceiling)
        assert(p.bank <= AIRLINER.max_bank + 1e-6)
    end)
end)
