-- The shipped "Save this area" and "Saved areas" windows (runtime/lua/plugin/areas.lua).
---@diagnostic disable: duplicate-set-field
local t = require "ttymap.test"
local real_plan = ttymap.areas.plan

-- ttymap.areas without the disk or the network: what the window asked
-- for is in `calls`.
local function fake(opts)
    local calls = { saved = {}, renamed = {}, deleted = {} }
    local list = opts.list or {}
    local states = opts.states or { { state = "done", done = 10, total = 10, mb = 1, message = "" } }
    ttymap.areas.plan = function(_, id, refresh)
        calls.plan = { id = id, refresh = refresh }
        return opts.plan
    end
    ttymap.areas.save = function(o)
        calls.saved[#calls.saved + 1] = o
        local n = 0
        local dl = {
            progress = function()
                n = math.min(n + 1, #states)
                return states[n]
            end,
            cancel = function() calls.cancelled = true end,
        }
        return dl, o.id or "new"
    end
    ttymap.areas.list = function() return list end
    ttymap.areas.rename = function(id, name)
        calls.renamed[#calls.renamed + 1] = { id, name }
        for _, a in ipairs(list) do
            if a.id == id then a.name = name end
        end
    end
    ttymap.areas.delete = function(id)
        calls.deleted[#calls.deleted + 1] = id
        for i, a in ipairs(list) do
            if a.id == id then table.remove(list, i) end
        end
    end
    return calls
end

local PLAN =
    { tiles = 217, mb = 34.6, fetch = 208, fetch_mb = 33.9, parts = 1, by_bytes = false, max_tiles = 3000, max_mb = 50 }
local AREA = {
    id = "kamakura",
    name = "Kamakura",
    bounds = { west = 139.52, south = 35.30, east = 139.57, north = 35.33 },
    updated = 1798000000,
    complete = true,
    busy = false,
    mb = 33.2,
}

local function copy(t0)
    local c = {}
    for k, v in pairs(t0) do
        c[k] = v
    end
    return c
end

local function has(text) assert(t.screen():find(text, 1, true), "no «" .. text .. "» on\n" .. t.screen()) end
local function hasnt(text) assert(not t.screen():find(text, 1, true), "«" .. text .. "» on\n" .. t.screen()) end

describe("save this area", function()
    it("names the place, says the size and saves on Enter", function()
        local calls = fake { plan = PLAN }
        t.http("nominatim", '{"address":{"city":"Kamakura"}}')
        ttymap.map.set_camera { lon = 139.55, lat = 35.32, zoom = 13 }
        t.step()
        t.keys(":", "Save this area", "Enter")
        t.step(2)
        has "› Kamakura"
        has "217 tiles, about 35 MB"
        hasnt "downloads"
        has "Enter start   Esc cancel"
        t.keys("Enter")
        t.step(2)
        assert(calls.saved[1].name == "Kamakura" and not calls.saved[1].refresh)
        has "Saved Kamakura"
    end)

    it("says how many downloads and why, and starts each", function()
        local plan = copy(PLAN)
        plan.tiles, plan.parts, plan.by_bytes, plan.mb = 950, 3, true, 125
        local calls = fake {
            plan = plan,
            states = {
                { state = "running", done = 40, total = 950, mb = 12.5, message = "" },
                {
                    state = "part_done",
                    done = 300,
                    total = 950,
                    mb = 46,
                    message = "650 tiles left for the next download",
                },
            },
        }
        t.http("nominatim", '{"address":{"city":"Tokyo"}}')
        t.keys(":", "Save this area", "Enter")
        t.step(2)
        has "950 tiles, about 125 MB"
        has "3 downloads: at most 50 MB each"
        t.keys("Enter")
        has "download 1 of 3"
        has "x stop"
        t.step(2)
        has "650 tiles left for the next download"
        has "Enter starts download 2"
        t.keys("Enter")
        assert(#calls.saved == 2 and calls.saved[2].id == "new")
    end)

    it("stops on x", function()
        local calls = fake {
            plan = PLAN,
            states = { { state = "running", done = 1, total = 217, mb = 0.1, message = "" } },
        }
        t.http("nominatim", "{}")
        t.keys(":", "Save this area", "Enter", "Enter", "x")
        assert(calls.cancelled)
    end)
end)

describe("an area too large to save", function()
    it("says how large and what to do, and Enter does nothing", function()
        local calls = fake { plan = { tiles = 2143269, too_large = true, max_area_tiles = 30000 } }
        ttymap.map.set_camera { lon = 134.5, lat = 35, zoom = 5 }
        t.step()
        t.keys(":", "Save this area", "Enter")
        t.step(2)
        has "too large to save: about 2,100,000 tiles"
        has "zoom in and try again"
        hasnt "Enter start"
        t.keys("Enter", "x", "Enter")
        t.step(2)
        assert(#calls.saved == 0)
        hasnt "▏"
        hasnt "134.500x"
        t.keys("Esc")
        t.step()
        hasnt "too large"
    end)

    it("refuses a view wider than the earth the same way", function()
        local calls = fake {}
        ttymap.areas.plan = real_plan
        ttymap.map.set_camera { lon = 179.99, lat = 70, zoom = 0 }
        t.step()
        t.keys(":", "Save this area", "Enter")
        t.step(2)
        has "too large to save: about"
        t.keys("Enter")
        t.step(2)
        assert(#calls.saved == 0)
    end)
end)

describe("saved areas", function()
    it("lists them with their keys", function()
        fake { plan = PLAN, list = { copy(AREA) } }
        t.keys(":", "Saved areas", "Enter")
        has "Kamakura  33.2 MB"
        has "Enter go  u update  r rename  d d delete  Esc close"
    end)

    it("deletes on d d", function()
        local calls = fake { plan = PLAN, list = { copy(AREA) } }
        t.keys(":", "Saved areas", "Enter", "d")
        has "d again to delete"
        t.keys("d")
        assert(calls.deleted[1] == "kamakura")
        has "No saved areas yet"
    end)

    it("renames on r", function()
        local calls = fake { plan = PLAN, list = { copy(AREA) } }
        t.keys(":", "Saved areas", "Enter", "r", "C-u", "Kamakura old town", "Enter")
        assert(calls.renamed[1][1] == "kamakura" and calls.renamed[1][2] == "Kamakura old town")
        has "Kamakura old town  33.2 MB"
    end)

    it("refreshes a whole area on u, after showing its size", function()
        local calls = fake { plan = PLAN, list = { copy(AREA) } }
        t.keys(":", "Saved areas", "Enter", "u")
        assert(calls.plan.id == "kamakura" and calls.plan.refresh == true)
        has "217 tiles, about 35 MB"
        assert(#calls.saved == 0)
        t.keys("Enter")
        assert(calls.saved[1].id == "kamakura" and calls.saved[1].refresh == true)
    end)

    it("leaves an area another download fills alone", function()
        local area = copy(AREA)
        area.busy = true
        local calls = fake { plan = PLAN, list = { area } }
        t.keys(":", "Saved areas", "Enter")
        has "downloading"
        t.keys("u")
        has "Kamakura is downloading"
        assert(calls.plan == nil and #calls.saved == 0)
    end)

    it("goes on with a partial area on u", function()
        local area = copy(AREA)
        area.complete = false
        local calls = fake { plan = PLAN, list = { area } }
        t.keys(":", "Saved areas", "Enter")
        has "partial"
        t.keys("u", "Enter")
        assert(calls.saved[1].id == "kamakura" and calls.saved[1].refresh == false)
    end)
end)
