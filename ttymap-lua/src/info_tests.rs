//! What the info plugin asks Nominatim and the geoip service, and when.

struct Info {
    lua: mlua::Lua,
}

impl Info {
    fn new() -> Self {
        Self::with("")
    }

    /// `init` runs after the plugin loads, as the user's init.lua does.
    fn with(init: &str) -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        lua.load(
            r#"
            now, fetches, urls, ticks = 100, 0, {}, {}
            os.time = function() return now end
            function tick(frame)
                for _, fn in ipairs(ticks) do fn(frame) end
            end
            local function job(body)
                return { try_take = function() return body end }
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
                text_anchored = function() end,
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
fn a_fresh_start_asks_only_for_the_place() {
    let info = Info::new();
    info.run("for s = 100, 160 do now = s; tick(map) end");
    let urls = info.urls();
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        urls[0].starts_with("https://nominatim.openstreetmap.org/reverse"),
        "{urls:?}"
    );
}

#[test]
fn place_false_asks_nothing() {
    let info = Info::with(r#"require("plugin.info").setup({ place = false })"#);
    info.run("for s = 100, 160 do now = s; center = { s / 100, 50 }; tick(map) end");
    assert_eq!(info.urls(), Vec::<String>::new());
}

#[test]
fn locate_asks_the_endpoint_init_lua_set() {
    let info = Info::with(
        r#"
        require("plugin.info").setup({ locate = true, place = false })
        require("ttymap.here").endpoint = "https://geoip.example/json"
        "#,
    );
    info.run("for s = 100, 160 do now = s; tick(map) end");
    assert_eq!(info.urls(), vec!["https://geoip.example/json".to_string()]);
}

#[test]
fn an_idle_map_is_geocoded_once() {
    let info = Info::new();
    info.run("for s = 100, 700 do now = s; tick(map) end");
    assert_eq!(info.fetches(), 1);
}

#[test]
fn a_moved_map_is_geocoded_again_after_the_throttle() {
    let info = Info::new();
    info.run("tick(map); center = { 2.35, 48.85 }; now = 101; tick(map)");
    assert_eq!(info.fetches(), 1, "throttled");
    info.run("now = 105; tick(map)");
    assert_eq!(info.fetches(), 2);
}
