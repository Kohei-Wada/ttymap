-- ttymap.options — a plugin's options over its defaults.
--
--   local DEFAULTS = { greeting = "hello", times = false }
--   function M.setup(opts)
--       local o = require("ttymap.options").merge(DEFAULTS, opts)
--   end

local M = {}

-- merge(defaults, opts) -> a new table with each option of `opts`, else
-- of `defaults`. A table option replaces the default whole. A name that
-- `defaults` does not have is an error that lists those it has, so an
-- option without a default value is given `false` there.
function M.merge(defaults, opts)
    if opts == nil then opts = {} end
    if type(opts) ~= "table" then error("options must be a table", 0) end
    local out = {}
    for name, value in pairs(defaults) do
        out[name] = value
    end
    for name, value in pairs(opts) do
        if defaults[name] == nil then
            local names = {}
            for known in pairs(defaults) do
                names[#names + 1] = tostring(known)
            end
            table.sort(names)
            error(("unknown option %s; the options: %s"):format(tostring(name), table.concat(names, ", ")), 0)
        end
        out[name] = value
    end
    return out
end

return M
