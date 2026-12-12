//! When the info plugin asks Nominatim for the place name.

struct Info {
    lua: mlua::Lua,
}

impl Info {
    fn new() -> Self {
        crate::runtimepath::ensure_runtime_path_for_tests();
        let lua = crate::new_lua();
        lua.load(
            r#"
            now, fetches, tick = 100, 0, nil
            os.time = function() return now end
            package.loaded["ttymap.location"] = {
                get = function() end,
                cached = function() end,
            }
            local function job(body)
                return { try_take = function() return body end }
            end
            ttymap = {
                api = { frame = {
                    on_tick = function(fn) tick = fn end,
                    tick_stats = function()
                        return { total = { avg_ms = 0 }, budget_ms = 8, subscribers = {} }
                    end,
                } },
                http = { fetch = function(_, _)
                    fetches = fetches + 1
                    return job('{"address":{"city":"Berlin","country":"DE"}}')
                end },
                json = { parse = function(_, _)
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
        Self { lua }
    }

    fn run(&self, code: &str) {
        self.lua.load(code).exec().expect(code);
    }

    fn fetches(&self) -> i64 {
        self.lua.globals().get("fetches").unwrap()
    }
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
