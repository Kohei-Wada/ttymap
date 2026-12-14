-- ttymap.pack.defaults — the plugins ttymap fetches from its own
-- repository unless the user's init.lua declares that repository.

return {
    id = "github.com/Kohei-Wada/ttymap",
    source = "Kohei-Wada/ttymap",
    root = "plugins",
    name = "ttymap plugins",
    plugins = {
        "aircraft",
        "geo_quiz",
        "geohash",
        "quake",
        "satellite",
        "terminator",
        "tps",
        "wiki",
    },
}
