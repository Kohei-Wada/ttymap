-- ttymap.pack.defaults — the repositories whose plugins ttymap loads
-- unless the user's init.lua says otherwise. A declaration of one of
-- them changes only the fields it gives. Without `version`, one follows
-- the running ttymap's tag; give one to each repository other than
-- ttymap's own, which holds one plugin:
--
--   { id = "github.com/ttymap/ttymap-x", source = "ttymap/ttymap-x",
--     version = "v1.0.0", plugins = { "x" } },

return {
    {
        id = "github.com/Kohei-Wada/ttymap",
        source = "Kohei-Wada/ttymap",
        root = "plugins",
        name = "ttymap plugins",
        plugins = {
            "aircraft",
            "quake",
            "satellite",
            "tps",
        },
    },
    {
        id = "github.com/ttymap/ttymap-geo-quiz",
        source = "ttymap/ttymap-geo-quiz",
        version = "v2.1.0",
        plugins = { "geo_quiz" },
    },
    {
        id = "github.com/ttymap/ttymap-geohash",
        source = "ttymap/ttymap-geohash",
        version = "v1.0.0",
        plugins = { "geohash" },
    },
    {
        id = "github.com/ttymap/ttymap-terminator",
        source = "ttymap/ttymap-terminator",
        version = "v1.0.0",
        plugins = { "terminator" },
    },
    {
        id = "github.com/ttymap/ttymap-wiki",
        source = "ttymap/ttymap-wiki",
        version = "v1.0.0",
        plugins = { "wiki" },
    },
}
