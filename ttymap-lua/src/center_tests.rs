//! The `center` plugin: `c` marks the map's center and leaves it readable.

const PRELUDE: &str = r##"
on_tick = nil
ttymap.on_tick = function(fn)
    on_tick = fn
    return { remove = function() on_tick = nil end }
end
ttymap.register_palette_command = function(s) assert(s.key == "c"); toggle = s.invoke end

require "plugin.center"

marks = {}
at = { 60, 20 }
map = {
    camera = function() return { lon = 139.767, lat = 35.681 } end,
    project = function(_, lon, lat)
        assert(lon == 139.767 and lat == 35.681)
        return at[1], at[2]
    end,
    text_at = function(_, col, row, text, color, opts)
        -- ttymap takes cells as u16
        assert(col >= 0 and row >= 0, "off the map at " .. col .. "," .. row)
        marks[#marks + 1] = { col = col, row = row, text = text, color = color }
    end,
}

function tick() marks = {}; if on_tick then on_tick(map) end end

-- The cells each mark covers, keyed "col,row".
function cells()
    local out = {}
    for _, m in ipairs(marks) do
        for i = 0, utf8.len(m.text) - 1 do out[(m.col + i) .. "," .. m.row] = true end
    end
    return out
end
"##;

#[test]
fn the_mark_has_four_arms_around_the_center_and_leaves_its_middle_open() {
    crate::test_support::run(
        PRELUDE,
        r#"
        toggle()
        tick()
        local c = cells()
        local left, right, up, down = false, false, false, false
        for k in pairs(c) do
            local col, row = k:match("(-?%d+),(-?%d+)")
            col, row = tonumber(col) - 60, tonumber(row) - 20
            assert(not (math.abs(col) <= 2 and math.abs(row) <= 1), "covers the middle at " .. k)
            assert(c[(60 - col) .. "," .. (20 - row)], "not symmetric at " .. k)
            if row == 0 and col < 0 then left = true end
            if row == 0 and col > 0 then right = true end
            if col == 0 and row < 0 then up = true end
            if col == 0 and row > 0 then down = true end
        end
        assert(left and right and up and down, "an arm is missing")
        for _, m in ipairs(marks) do assert(m.color == "accent", m.color) end
        toggle()
        tick()
        assert(#marks == 0)
        "#,
    );
}

#[test]
fn near_the_top_left_corner_only_the_arms_on_the_map_are_drawn() {
    crate::test_support::run(
        PRELUDE,
        r#"
        toggle()
        at = { 1, 0 }
        tick()
        assert(#marks > 0)
        at = { nil, nil }
        tick()
        assert(#marks == 0)
        "#,
    );
}
