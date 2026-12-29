-- ttymap.pack.defaults — the repositories whose plugins ttymap loads
-- unless the user's init.lua says otherwise. A declaration of one of
-- them changes only the fields it gives. Without `version`, one follows
-- the running ttymap's tag; give one to each repository other than
-- ttymap's own, which holds one plugin, found as for any declaration,
-- and the full commit of that tag, which is what gets fetched:
--
--   { id = "github.com/ttymap/ttymap-x", source = "ttymap/ttymap-x",
--     version = "v1.0.0", commit = "<full commit of v1.0.0>" },
--
-- To raise a pin, set `version` and `commit` here and the same commit in
-- .github/org-plugins.txt: `git ls-remote --tags <url> <tag> '<tag>^{}'`, last line.

return {
    {
        id = "github.com/Kohei-Wada/ttymap",
        source = "Kohei-Wada/ttymap",
        root = "plugins",
        name = "ttymap plugins",
        plugins = {
            "tps",
        },
    },
    {
        id = "github.com/ttymap/ttymap-aircraft",
        source = "ttymap/ttymap-aircraft",
        version = "v1.1.0",
        commit = "99cca5367a4889efacbf72272f86b84ca5493e8e",
    },
    {
        id = "github.com/ttymap/ttymap-geo-quiz",
        source = "ttymap/ttymap-geo-quiz",
        version = "v2.2.0",
        commit = "5d4893631a88a930a6be85e30fef3c523868c0b9",
    },
    {
        id = "github.com/ttymap/ttymap-geohash",
        source = "ttymap/ttymap-geohash",
        version = "v1.1.0",
        commit = "8c695cfaf682405271d5d61ec9019bcd76afe63c",
    },
    {
        id = "github.com/ttymap/ttymap-quake",
        source = "ttymap/ttymap-quake",
        version = "v1.1.0",
        commit = "848d308fc685cec7f61f3d4ac00cfe5a73c49ad6",
    },
    {
        id = "github.com/ttymap/ttymap-satellite",
        source = "ttymap/ttymap-satellite",
        version = "v1.0.0",
        commit = "445b0b073426afeb0783a69b3619d3cc45013a0b",
    },
    {
        id = "github.com/ttymap/ttymap-terminator",
        source = "ttymap/ttymap-terminator",
        version = "v1.1.0",
        commit = "840c0de3891973d5f98ac46a52aacabf89721e00",
    },
    {
        id = "github.com/ttymap/ttymap-wiki",
        source = "ttymap/ttymap-wiki",
        version = "v1.0.2",
        commit = "2e4d1077b87f83f950ead865c136491651da5582",
    },
}
