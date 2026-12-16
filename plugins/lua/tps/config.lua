-- tps.config — settings of the `tps` flight plugin. Set them in the
-- `config` function of the ttymap repository's entry in
-- `require("ttymap.pack").setup`, where this module can be required.
return {
    -- The id of the aircraft `f` flies, the last part of its module name
    -- ("fighter"); nil flies the one flown last, at first the airliner.
    default = nil,
    -- Modules that each return an aircraft, in the order `:` Fly lists
    -- them. Add your own module's name here.
    aircraft = { "plugin.tps.aircraft.airliner", "plugin.tps.aircraft.fighter", "plugin.tps.aircraft.drone" },
    -- Colors by aircraft id over the aircraft's own, as `frame:point`
    -- takes them: `colors.airliner = "#ff8800"`.
    colors = {},
}
