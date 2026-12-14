-- ttymap.ctl — camera moves and captions for the control socket
-- (`ttymap --listen`, `ttymap ctl ...`). `setup()` registers `camera`,
-- `goto` and `say`; the bundled init.lua calls it. The host checks
-- each request against the params declared here. The camera handlers
-- fly with `ttymap.animation` and reply once the flight ends, with the
-- camera it reached; with `wait = true` the host answers only once the
-- view has settled too.

local anim = require("ttymap.animation")
local caption = require("ttymap.caption")
local nominatim = require("ttymap.nominatim")

local M = {}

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
    for k, v in pairs(extra or {}) do params[k] = v end
    return params
end

local function fly(params, duration, reply, found)
    anim.fly_to({
        lon = params.lon,
        lat = params.lat,
        zoom = params.zoom,
        heading = params.heading,
        turn = params.turn,
        pitch = params.pitch,
        mode = params.mode,
    }, {
        duration = params.duration or duration,
        -- The last step shows in `camera()` only from the next tick on.
        on_done = function()
            local after
            after = ttymap.api.frame.on_tick(function()
                after:remove()
                local cam = ttymap.map:camera()
                cam.found = found
                reply(cam)
            end)
        end,
        on_cancel = function() reply(nil, "flight interrupted") end,
    })
end

function M.setup()
    ttymap.api.ctl.handle("camera", {
        doc = "Fly the camera; omitted fields keep their value. turn is degrees clockwise "
            .. "from the current heading, any amount (360 is a full turn). With wait, "
            .. "answer once the view has settled.",
        params = camera_params(),
    }, function(params, reply)
        fly(params, CAMERA_DURATION, reply)
    end)

    ttymap.api.ctl.handle("goto", {
        doc = "Fly to lon and lat, or to a place name (query) looked up with Nominatim; "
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
        local job = ttymap.http:fetch(nominatim.url(params.query))
        local tick
        tick = ttymap.api.frame.on_tick(function()
            local body, err = job:try_take()
            if not body and not err then return end
            tick:remove()
            if err then
                reply(nil, "Nominatim fetch failed (" .. err .. ")")
                return
            end
            local found = nominatim.parse(ttymap.json:parse(body))[1]
            if not found then
                reply(nil, "no results for " .. params.query)
                return
            end
            params.lon, params.lat = found.lon, found.lat
            fly(params, nil, reply, found)
        end)
    end)

    ttymap.api.ctl.handle("say", {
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
