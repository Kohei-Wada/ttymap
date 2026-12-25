//! What the info plugin asks the geoip service, and when, and where its
//! street and place lines come from.

struct Info {
    lua: mlua::Lua,
}

impl Info {
    /// `init` runs after the plugin loads, as the user's init.lua does.
    fn with(init: &str) -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        lua.load(
            r#"
            now, urls, ticks, rows, driver = 100, {}, {}, {}, "user"
            os.time = function() return now end
            function tick(frame)
                for _, fn in ipairs(ticks) do fn(frame) end
            end
            local function job(body, err)
                return { try_take = function() return body, err end }
            end
            ttymap = {
                on_tick = function(fn)
                    ticks[#ticks + 1] = fn
                    return { remove = function() end }
                end,
                notify = function() end,
                now = function() return now end,
                clock = function() return now end,
                frame = {
                    tick_stats = function()
                        return { total = { avg_ms = 0 }, budget_ms = 8, subscribers = {} }
                    end,
                },
                http = { fetch = function(url)
                    urls[#urls + 1] = url
                    return job('{}')
                end },
                json = { parse = function() return {} end },
                map = { camera = function() return { driver = driver } end },
                world = { place = function(lon, lat)
                    if lon == 13.4 and lat == 52.5 then return "Mitte, Berlin" end
                end },
                log = { warn = function() end },
            }
            center, number = { 13.4, 52.5 }, "77"
            map = {
                show_ui = function() return true end,
                camera = function()
                    return { lon = center[1], lat = center[2], zoom = 10,
                             heading = 0, pitch = 0, mode = "2d" }
                end,
                cursor = function() end,
                eye = function() return eye end,
                meters_per_cell = function() return mpc end,
                street = function()
                    if center[1] == 13.4 then return "Unter den Linden", number end
                end,
                text_anchored = function(_, _, row, text) rows[row] = text end,
            }
            require "plugin.info"
            "#,
        )
        .exec()
        .expect("load info");
        lua.load(init).exec().expect(init);
        Self { lua }
    }

    fn run(&self, code: &str) {
        self.lua.load(code).exec().expect(code);
    }

    fn urls(&self) -> Vec<String> {
        self.lua.globals().get("urls").unwrap()
    }
}

#[test]
fn a_fresh_start_asks_nothing_and_names_the_place_from_the_tiles() {
    let info = Info::with("");
    info.run("tick(map)");
    let place: String = info.lua.load("return rows[8]").eval().unwrap();
    assert_eq!(place, " place: Mitte, Berlin ");
    info.run("for s = 100, 160 do now = s; center = { s / 100, 50 }; tick(map) end");
    assert_eq!(info.urls(), Vec::<String>::new());
}

#[test]
fn no_name_draws_no_street_or_place_line_and_leaves_the_rows_below_in_place() {
    let info = Info::with("");
    info.run("center = { 0, 0 }; rows = {}; tick(map)");
    let lines: (Option<String>, Option<String>) =
        info.lua.load("return rows[7], rows[8]").eval().unwrap();
    assert_eq!(lines, (None, None));
    let here: String = info.lua.load("return rows[10]").eval().unwrap();
    assert_eq!(here, " from here: unknown ");
}

#[test]
fn the_street_goes_above_the_place_with_its_number_if_it_has_one() {
    let info = Info::with("");
    let street = |code: &str| -> String {
        info.run(code);
        info.lua.load("return rows[7]").eval().unwrap()
    };
    assert_eq!(street("tick(map)"), " street: Unter den Linden 77 ");
    assert_eq!(
        street("number = nil; tick(map)"),
        " street: Unter den Linden "
    );
}

#[test]
fn number_first_writes_the_number_before_the_street() {
    let info = Info::with(r#"require("plugin.info").setup({ number_first = true })"#);
    let street = |code: &str| -> String {
        info.run(code);
        info.lua.load("return rows[7]").eval().unwrap()
    };
    assert_eq!(street("tick(map)"), " street: 77 Unter den Linden ");
    assert_eq!(
        street("number = nil; tick(map)"),
        " street: Unter den Linden "
    );
}

#[test]
fn street_false_and_place_false_drop_their_lines() {
    let info = Info::with(r#"require("plugin.info").setup({ street = false, place = false })"#);
    info.run("tick(map)");
    let lines: (Option<String>, Option<String>) =
        info.lua.load("return rows[7], rows[8]").eval().unwrap();
    assert_eq!(lines, (None, None));
}

#[test]
fn locate_asks_the_endpoint_init_lua_set() {
    let info = Info::with(
        r#"
        require("plugin.info").setup({ locate = true })
        require("ttymap.here").endpoint = "https://geoip.example/json"
        "#,
    );
    info.run("for s = 100, 160 do now = s; tick(map) end");
    assert_eq!(info.urls(), vec!["https://geoip.example/json".to_string()]);
}

#[test]
fn a_flight_reads_idle_and_its_jump_is_not_a_speed() {
    let info = Info::with("");
    let speed = || -> String { info.lua.load("return rows[4]").eval().unwrap() };
    info.run("tick(map); now = 101; center = { 13.41, 52.5 }; tick(map)");
    assert_eq!(speed(), " speed: 678 m/s E ");
    info.run(r#"driver = "flight"; now = 102; center = { 100, 30 }; tick(map)"#);
    assert_eq!(speed(), " speed: idle ");
    info.run(r#"driver = "user"; now = 103; center = { 135.77, 35.01 }; tick(map)"#);
    assert_eq!(speed(), " speed: idle ");
    info.run("now = 104; tick(map)");
    assert_eq!(speed(), " speed: idle ");
}

#[test]
fn an_eye_put_high_shows_the_zoom_of_the_ground_it_sees_and_none_over_the_sky() {
    let info = Info::with("");
    let zoom = || -> Option<String> { info.lua.load("return rows[2]").eval().unwrap() };
    info.run("tick(map)");
    assert_eq!(zoom().as_deref(), Some(" zoom: 10.0 "));
    // An eye 400 km over Berlin looking down: the flat map at zoom 6.0
    // has this scale there.
    info.run(
        "eye = { min_look_down = -60 }
         mpc = math.pi * 6378137 * math.cos(math.rad(52.5)) / (64 * 2 ^ 6)
         rows = {}; tick(map)",
    );
    assert_eq!(zoom().as_deref(), Some(" zoom: 6.0 "));
    info.run("mpc = nil; rows = {}; tick(map)");
    assert_eq!(zoom(), None);
    // A camera circling a point keeps its own zoom.
    info.run("eye = { min_look_down = 10 }; mpc = 1; rows = {}; tick(map)");
    assert_eq!(zoom().as_deref(), Some(" zoom: 10.0 "));
}

#[test]
fn a_world_clock_far_out_of_range_still_draws_a_solar_time() {
    let info = Info::with("");
    let solar = || -> String { info.lua.load("return rows[6]").eval().unwrap() };
    info.run("tick(map)");
    assert_eq!(solar(), " solar: 00:55 ", "the clock at 100 s, at 13.4°E");
    for clock in ["1e300", "-1e300", "1.7e308", "math.huge", "-math.huge"] {
        info.run(&format!(
            "ttymap.clock = function() return {clock} end; tick(map)"
        ));
        let got = solar();
        assert!(got.starts_with(" solar: "), "{clock}: {got}");
    }
}
