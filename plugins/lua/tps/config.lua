error(
    "tps.config is gone: set opts.tps; drop config and write "
        .. '{ "Kohei-Wada/ttymap", opts = { tps = { default = "fighter" } } } in require("ttymap.pack").setup',
    0
)
