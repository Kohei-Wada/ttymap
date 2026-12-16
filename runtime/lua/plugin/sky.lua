-- sky — the "Sky" palette command: hold the 3D view's sky at morning,
-- noon, evening or night, let it follow the time again, or turn it off,
-- for the session (`ttymap.map.set_sky`). Moving through the list shows
-- each on the map; Escape puts the old one back. No key by default.

local CHOICES = {
    { label = "Follow the time", value = true },
    { label = "Morning", value = "morning" },
    { label = "Noon", value = "noon" },
    { label = "Evening", value = "evening" },
    { label = "Night", value = "night" },
    { label = "Off", value = false },
}

-- Why the sky would not show now, or nil.
local function hidden()
    if ttymap.opt.render.style == "bright" then return "the bright style draws no sky" end
    if ttymap.map.camera().mode ~= "3d" then return "the sky shows in the 3D view" end
end

local function open()
    local before = ttymap.map.sky()
    local chosen = false
    ttymap.palette.open({
        -- A time from the option is not in the list: name it here.
        prompt = type(before) == "string" and before:find(":") and ("sky (now " .. before .. "): ") or "sky: ",

        items = function()
            local out = {}
            for i, c in ipairs(CHOICES) do
                out[i] = { label = c.label, hint = c.value == before and "current" or "" }
            end
            return out
        end,

        select = function(idx)
            local c = idx and CHOICES[idx]
            if c then ttymap.map.set_sky(c.value) end
        end,

        execute = function(idx)
            local c = CHOICES[idx]
            if not c then return end
            chosen = true
            ttymap.map.set_sky(c.value)
            local why = c.value ~= false and hidden()
            if why then ttymap.notify("Sky: " .. c.label:lower() .. "; " .. why) end
        end,

        cancel = function()
            if not chosen then ttymap.map.set_sky(before) end
        end,
    })
end

ttymap.register_palette_command({ id = "sky", label = "Sky", invoke = open })
