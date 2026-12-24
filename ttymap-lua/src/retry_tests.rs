//! When the wiki and satellite plugins ask again by themselves.

use crate::test_support::{fetched_plugins, org_plugin};
use crate::vm::prepend_package_path;

/// The wiki window open for `seconds` seconds of one frame each, every
/// fetch answered with `answer` (`nil` for an error); the fetches.
fn fetches_while_open(answer: &str, seconds: u32) -> i64 {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &org_plugin("ttymap-wiki"));
    lua.load(format!(
        r#"
        now, fetches, ticks, answer = 100, 0, {{}}, {answer}
        os.time = function() return now end
        ttymap = {{
            on_tick = function(fn)
                ticks[#ticks + 1] = fn
                return {{ remove = function() end }}
            end,
            notify = function() end,
            register_palette_command = function(c) toggle = c.invoke end,
            window = {{ open = function() return {{ close = function() end }} end }},
            map = {{
                camera = function() return {{ lon = -30, lat = 0, zoom = 10 }} end,
                fly = function() end,
            }},
            http = {{
                url_encode = function(s) return s end,
                fetch = function()
                    fetches = fetches + 1
                    return {{ try_take = function()
                        if answer then return "{{}}" end
                        return nil, "HTTP 503"
                    end }}
                end,
            }},
            json = {{ parse = function() return answer end }},
        }}
        require "plugin.wiki"
        toggle()
        for s = 100, 100 + {seconds} do
            now = s
            for _, fn in ipairs(ticks) do fn({{ point = function() end }}) end
        end
        "#
    ))
    .exec()
    .expect("run wiki");
    lua.globals().get("fetches").unwrap()
}

#[test]
#[ignore = "needs TTYMAP_ORG_PLUGINS, set by CI's org-plugins job"]
fn a_place_without_articles_is_asked_once() {
    assert_eq!(fetches_while_open("{ query = { geosearch = {} } }", 600), 1);
}

#[test]
#[ignore = "needs TTYMAP_ORG_PLUGINS, set by CI's org-plugins job"]
fn failures_back_off_from_a_minute_doubling_to_an_hour() {
    // Asked at 100, then 160, 280, 520, 1000, 1960, 3880, 7480.
    assert_eq!(fetches_while_open("nil", 7500), 8);
}

#[test]
fn satellite_failures_back_off_from_a_minute_doubling_to_an_hour() {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &fetched_plugins());
    lua.load(
        r#"
        now, fetches, ticks = 100, 0, {}
        os.time = function() return now end
        ttymap = {
            on_tick = function(fn)
                ticks[#ticks + 1] = fn
                return { remove = function() end }
            end,
            now = function() return now end,
            notify = function() end,
            window = { open = function() return { close = function() end } end },
            map = { fly = function() end },
            http = {
                fetch_cached = function(_, _, opts)
                    if opts and opts.cache_only then
                        return { try_take = function() return nil, "not cached" end }
                    end
                    fetches = fetches + 1
                    return { try_take = function() return nil, "HTTP 403" end }
                end,
            },
        }
        frame = {
            point = function() end,
            camera = function() return { zoom = 3 } end,
        }
        require("plugin.satellite.satellites").make({ { display = "ISS", norad_id = 25544 } }).open()
        for s = 100, 7600 do
            now = s
            for _, fn in ipairs(ticks) do fn(frame) end
        end
        "#,
    )
    .exec()
    .expect("run satellite");
    // Asked at 100, then 160, 280, 520, 1000, 1960, 3880, 7480.
    assert_eq!(lua.globals().get::<i64>("fetches").unwrap(), 8);
}

#[test]
fn a_satellite_celestrak_does_not_know_reads_no_data_and_backs_off() {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &fetched_plugins());
    lua.load(
        r#"
        now, fetches, ticks = 100, 0, {}
        os.time = function() return now end
        ttymap = {
            on_tick = function(fn)
                ticks[#ticks + 1] = fn
                return { remove = function() end }
            end,
            now = function() return now end,
            notify = function() end,
            window = { open = function(spec) items = spec.items return { close = function() end } end },
            map = { fly = function() end },
            http = {
                fetch_cached = function(_, _, opts)
                    if opts and opts.cache_only then
                        return { try_take = function() return nil, "not cached" end }
                    end
                    fetches = fetches + 1
                    return { try_take = function() return nil, "http 404" end }
                end,
            },
        }
        frame = {
            point = function() end,
            camera = function() return { zoom = 3 } end,
        }
        require("plugin.satellite.satellites").make({ { display = "Gone", norad_id = 1 } }).open()
        for s = 100, 7600 do
            now = s
            for _, fn in ipairs(ticks) do fn(frame) end
        end
        row = items()[1][1]
        "#,
    )
    .exec()
    .expect("run satellite");
    let row: String = lua.globals().get("row").unwrap();
    assert!(row.ends_with("(no data)"), "{row}");
    assert_eq!(lua.globals().get::<i64>("fetches").unwrap(), 8);
}

/// Three satellites open for `seconds`, a frame every `dt` seconds,
/// all in the disk cache if `cached`, each request answered by the Lua
/// function `answer(age)` (`nil` while in flight). Globals: `asked`
/// (times), `most` (most requests in flight at once) and `rows()`.
fn satellites(cached: bool, answer: &str, seconds: f64, dt: f64) -> mlua::Lua {
    satellites_at(cached, answer, seconds, dt, 1.0)
}

/// [`satellites`] with `ttymap.now()` running `speed` times the real clock.
fn satellites_at(cached: bool, answer: &str, seconds: f64, dt: f64, speed: f64) -> mlua::Lua {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &fetched_plugins());
    lua.load(format!(
        r#"
        now, asked, flying, most, ticks, cached = 100, {{}}, 0, 0, {{}}, {cached}
        answer = {answer}
        os.time = function() return math.floor(now) end
        ttymap = {{
            now = function() return now * {speed} end,
            clock = function() return now end,
            on_tick = function(fn)
                ticks[#ticks + 1] = fn
                return {{ remove = function() end }}
            end,
            notify = function() end,
            window = {{ open = function(spec) items = spec.items return {{ close = function() end }} end }},
            map = {{ fly = function() end }},
            sgp4 = {{
                parse_tle = function() return {{}} end,
                propagate = function() return {{ lon = 1, lat = 2, alt = 400000 }} end,
            }},
            http = {{
                fetch_cached = function(_, _, opts)
                    if opts and opts.cache_only then
                        return {{ try_take = function()
                            if cached then return 'tle' end
                            return nil, "not cached"
                        end }}
                    end
                    local at = now
                    asked[#asked + 1] = at
                    flying = flying + 1
                    most = math.max(most, flying)
                    return {{ try_take = function()
                        local body, err = answer(now - at)
                        if body or err then flying = flying - 1 end
                        return body, err
                    end }}
                end,
            }},
        }}
        frame = {{
            point = function() end,
            label = function() end,
            camera = function() return {{ zoom = 3 }} end,
        }}
        require("plugin.satellite.satellites").make({{
            {{ display = "A", norad_id = 1 }},
            {{ display = "B", norad_id = 2 }},
            {{ display = "C", norad_id = 3 }},
        }}).open()
        local stop = now + {seconds}
        while now < stop do
            for _, fn in ipairs(ticks) do fn(frame) end
            now = now + {dt}
        end
        function rows()
            local out = {{}}
            for _, item in ipairs(items()) do out[#out + 1] = item[1] end
            return table.concat(out, "\n")
        end
        "#
    ))
    .exec()
    .expect("run satellite");
    lua
}

fn rows(lua: &mlua::Lua) -> String {
    lua.load("rows()").eval().unwrap()
}

#[test]
fn satellites_are_asked_one_at_a_time_with_a_pause() {
    let lua = satellites(
        false,
        "function(age) if age >= 0.5 then return 'tle' end end",
        10.0,
        0.0625,
    );
    assert_eq!(lua.globals().get::<i64>("most").unwrap(), 1);
    let asked: Vec<f64> = lua.globals().get("asked").unwrap();
    assert_eq!(asked.len(), 3, "{asked:?}");
    for pair in asked.windows(2) {
        assert!(pair[1] - pair[0] >= 1.5, "{asked:?}");
    }
    assert!(!rows(&lua).contains('('), "{}", rows(&lua));
}

#[test]
fn a_fast_clock_does_not_shorten_the_pause_between_requests() {
    let lua = satellites_at(
        false,
        "function(age) if age >= 0.5 then return 'tle' end end",
        10.0,
        0.0625,
        10.0,
    );
    let asked: Vec<f64> = lua.globals().get("asked").unwrap();
    assert_eq!(asked.len(), 3, "{asked:?}");
    for pair in asked.windows(2) {
        assert!(pair[1] - pair[0] >= 1.5, "{asked:?}");
    }
}

#[test]
fn satellites_in_the_cache_are_shown_at_once() {
    let lua = satellites(true, "function() return 'tle' end", 0.125, 0.0625);
    assert_eq!(
        lua.globals().get::<Vec<f64>>("asked").unwrap(),
        Vec::<f64>::new()
    );
    assert!(!rows(&lua).contains('('), "{}", rows(&lua));
}

#[test]
fn a_server_error_stops_every_request_for_a_quarter_hour() {
    let lua = satellites(false, "function() return nil, 'http 500' end", 899.0, 1.0);
    assert_eq!(lua.globals().get::<Vec<f64>>("asked").unwrap(), vec![101.0]);
    let rows = rows(&lua);
    assert!(
        rows.lines().next().unwrap().ends_with("(failed, retrying)"),
        "{rows}"
    );
    assert!(
        rows.lines().nth(1).unwrap().ends_with("(awaiting…)"),
        "{rows}"
    );
    let lua = satellites(false, "function() return nil, 'http 500' end", 903.0, 1.0);
    assert_eq!(
        lua.globals().get::<Vec<f64>>("asked").unwrap(),
        vec![101.0, 1002.0]
    );
}
