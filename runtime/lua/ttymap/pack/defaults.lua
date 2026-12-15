-- ttymap.pack.defaults — the plugins ttymap fetches by default: those in
-- its own repository, unless the user's init.lua declares it, and those
-- kept in repositories of their own.

return {
    id = "github.com/Kohei-Wada/ttymap",
    source = "Kohei-Wada/ttymap",
    root = "plugins",
    name = "ttymap plugins",
    plugins = {
        "aircraft",
        "geohash",
        "quake",
        "satellite",
        "terminator",
        "tps",
        "wiki",
    },
    -- Default plugins kept in their own repositories, at the tag that
    -- this ttymap was tested with.
    others = {
        { "ttymap/ttymap-geo-quiz", version = "v1.0.0", plugins = { "geo_quiz" } },
    },
}
