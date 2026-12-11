-- ttymap.pack.defaults — the plugins ttymap fetches from its own
-- repository unless the user's init.lua declares that repository.

return {
    id = "github.com/Kohei-Wada/ttymap",
    source = "Kohei-Wada/ttymap",
    root = "plugins",
    name = "ttymap plugins",
    plugins = {
        "aircraft",
        "antipode",
        "autospin",
        "geo_quiz",
        "geohash",
        "ping_simulation",
        "quake",
        "satellite",
        "terminator",
        "traceroute",
        "travel",
        "wiki",
    },
}
