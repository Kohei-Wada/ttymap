-- ttymap.fmt — formatting helpers shared across bundled plugins.
--
-- Resolved from the runtime path like every `ttymap.<name>` lib
-- (`install_builtin_searcher` in ttymap-lua/src/vm.rs). Bundled and
-- user plugins alike do `local fmt = require "ttymap.fmt"`.

local M = {}

--- Format a distance in metres as a short human-readable string.
--- < 1 km → integer metres ("823m"); ≥ 1 km → one-decimal kilometres
--- ("1.2km").
function M.distance(meters)
    if meters < 1000 then
        return string.format("%dm", math.floor(meters + 0.5))
    end
    return string.format("%.1fkm", meters / 1000)
end

return M
