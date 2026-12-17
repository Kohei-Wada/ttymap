//! What the info plugin asks Nominatim and the geoip service, and when.

struct Info {
    lua: mlua::Lua,
}

impl Info {
    fn place_on() -> Self {
        Self::with(r#"require("plugin.info").setup({ place = true })"#)
    }

    /// `init` runs after the plugin loads, as the user's init.lua does.
    fn with(init: &str) -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        lua.load(
            r#"
            now, fetches, urls, ticks, rows, fail = 100, 0, {}, {}, {}, false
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
                frame = {
                    tick_stats = function()
                        return { total = { avg_ms = 0 }, budget_ms = 8, subscribers = {} }
                    end,
                },
                http = { fetch = function(url)
                    urls[#urls + 1] = url
                    if url:find("nominatim", 1, true) then fetches = fetches + 1 end
                    if fail then return job(nil, "HTTP 629") end
                    return job('{"address":{"city":"Berlin","country":"DE"}}')
                end },
                json = { parse = function()
                    return { address = { city = "Berlin", country = "DE" } }
                end },
                log = { warn = function() end },
            }
            center = { 13.4, 52.5 }
            map = {
                show_ui = function() return true end,
                camera = function()
                    return { lon = center[1], lat = center[2], zoom = 10,
                             heading = 0, pitch = 0, mode = "2d" }
                end,
                cursor = function() end,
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

    fn fetches(&self) -> i64 {
        self.lua.globals().get("fetches").unwrap()
    }

    fn urls(&self) -> Vec<String> {
        self.lua.globals().get("urls").unwrap()
    }
}

#[test]
fn a_fresh_start_asks_nothing_and_shows_no_place() {
    let info = Info::with("");
    info.run("for s = 100, 160 do now = s; center = { s / 100, 50 }; tick(map) end");
    assert_eq!(info.urls(), Vec::<String>::new());
    let place: Option<String> = info.lua.load("return rows[7]").eval().unwrap();
    assert_eq!(place, None);
}

#[test]
fn place_true_shows_the_place() {
    let info = Info::place_on();
    info.run("tick(map); tick(map)");
    let place: String = info.lua.load("return rows[7]").eval().unwrap();
    assert_eq!(place, " place: Berlin, DE ");
    let urls = info.urls();
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        urls[0].starts_with("https://nominatim.openstreetmap.org/reverse"),
        "{urls:?}"
    );
}

#[test]
fn an_idle_map_is_geocoded_once() {
    let info = Info::place_on();
    info.run("for s = 100, 700 do now = s; tick(map) end");
    assert_eq!(info.fetches(), 1);
}

#[test]
fn a_moved_map_is_geocoded_again_after_the_throttle() {
    let info = Info::place_on();
    info.run("tick(map); center = { 2.35, 48.85 }; now = 101; tick(map)");
    assert_eq!(info.fetches(), 1, "throttled");
    info.run("now = 105; tick(map)");
    assert_eq!(info.fetches(), 2);
}

#[test]
fn a_failure_is_not_asked_again_while_the_map_stands_still() {
    let info = Info::place_on();
    info.run("fail = true; for s = 100, 4000 do now = s; tick(map) end");
    assert_eq!(info.fetches(), 1);
}

#[test]
fn failures_back_off_from_a_minute_doubling_to_an_hour() {
    let info = Info::place_on();
    // Moving every second: asked at 100, 160, 280, 520, 1000, 1960, 3880, 7480, 11080.
    info.run(
        "fail = true; for s = 100, 11320 do now = s; center = { s / 1000, 50 }; tick(map) end",
    );
    assert_eq!(info.fetches(), 9);
    info.run("fail = false; now = 14920; tick(map); center = { 1, 1 }; now = 14925; tick(map)");
    assert_eq!(info.fetches(), 11, "an answer resets the wait");
}

#[test]
fn a_place_asked_before_is_not_asked_again() {
    let info = Info::place_on();
    info.run("tick(map); center = { 2.35, 48.85 }; now = 105; tick(map)");
    info.run("center = { 13.4, 52.5 }; now = 110; tick(map)");
    assert_eq!(info.fetches(), 2);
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
