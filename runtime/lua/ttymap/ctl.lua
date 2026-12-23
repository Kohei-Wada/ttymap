-- ttymap.ctl — camera moves and captions for the control socket
-- (`ttymap --listen`, `ttymap ctl ...`). `setup()` registers `camera`,
-- `goto` and `say`; the bundled init.lua calls it. The host checks
-- each request against the params declared here. The camera handlers
-- fly with `ttymap.map.fly` and reply once the flight ends, with the
-- camera it reached; with `wait = true` the host answers only once the
-- view has settled too. `setup` is added to the host's `ttymap.ctl`
-- (`handle`): requiring this returns that same table.

local caption = require("ttymap.caption")
local place_search = require("ttymap.place_search")

-- _meta.lua declares `setup` too, for plugins.
---@diagnostic disable: duplicate-set-field
local M = ttymap.ctl

local CAMERA_DURATION = 1.0

local function camera_params(extra)
    local params = {
        lon = "number?",
        lat = "number?",
        zoom = "number?",
        heading = "number?",
        turn = "number?",
        pitch = "number?",
        mode = '"2d"|"3d"?',
        duration = "number?",
        wait = "boolean?",
    }
    for k, v in pairs(extra or {}) do
        params[k] = v
    end
    return params
end

---@class ttymap.ctl.Reached: ttymap.Camera
---@field found? { name: string, lon: number, lat: number }

local function fly(params, duration, reply, found)
    ttymap.map.fly({
        lon = params.lon,
        lat = params.lat,
        zoom = params.zoom,
        heading = params.heading,
        turn = params.turn,
        pitch = params.pitch,
        mode = params.mode,
    }, {
        duration = params.duration or duration,
        on_done = function()
            local cam = ttymap.map.camera() --[[@as ttymap.ctl.Reached]]
            cam.found = found and { name = found.name, lon = found.lon, lat = found.lat }
            reply(cam)
        end,
        on_cancel = function() reply(nil, "flight interrupted") end,
    })
end

function M.setup()
    ttymap.ctl.handle("camera", {
        doc = "Fly the camera; omitted fields keep their value. turn is degrees clockwise "
            .. "from the current heading, any amount (360 is a full turn). With wait, "
            .. "answer once the view has settled.",
        params = camera_params(),
    }, function(params, reply) fly(params, CAMERA_DURATION, reply) end)

    ttymap.ctl.handle("goto", {
        doc = "Fly to lon and lat, or to a place name (query) looked up with Nominatim "
            .. "(and Photon when no Nominatim hit has a name containing it); "
            .. "found says which place it took. Takes camera's fields too. Without "
            .. "duration the flight takes longer the farther it goes.",
        params = camera_params({ query = "string?" }),
    }, function(params, reply)
        if params.lon and params.lat then
            fly(params, nil, reply)
            return
        end
        if not params.query or params.query == "" then
            reply(nil, "give lon and lat, or a query")
            return
        end
        local job = place_search.start(params.query, ttymap.map.camera())
        local tick ---@type ttymap.Handle
        tick = ttymap.on_tick(function()
            local all, err = job:try_take()
            if not all and not err then return end
            tick:remove()
            if err then
                reply(nil, err)
                return
            end
            ---@cast all -nil
            local found = all[1]
            if not found then
                reply(nil, "no results for " .. params.query)
                return
            end
            params.lon, params.lat = found.lon, found.lat
            fly(params, nil, reply, found)
        end)
    end)

    ttymap.ctl.handle("say", {
        doc = "Show text as the caption, replacing the one before, for seconds or until "
            .. "the next; no or empty text clears it.",
        params = { text = "string?", seconds = "number?" },
    }, function(params, reply)
        if params.seconds ~= nil and params.seconds <= 0 then
            reply(nil, "seconds must be a positive number")
            return
        end
        caption.show(params.text, params.seconds)
        reply({ text = params.text or "", seconds = params.seconds })
    end)
end

return M
