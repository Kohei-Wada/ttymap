//! When the wiki and satellite plugins ask again by themselves.

use crate::test_support::fetched_plugins;
use crate::vm::prepend_package_path;

/// The wiki window open for `seconds` seconds of one frame each, every
/// fetch answered with `answer` (`nil` for an error); the fetches.
fn fetches_while_open(answer: &str, seconds: u32) -> i64 {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = crate::new_lua();
    prepend_package_path(&lua, &fetched_plugins());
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
fn a_place_without_articles_is_asked_once() {
    assert_eq!(fetches_while_open("{ query = { geosearch = {} } }", 600), 1);
}

#[test]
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
            notify = function() end,
            window = { open = function() return { close = function() end } end },
            map = { fly = function() end },
            http = {
                fetch_cached = function()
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
            notify = function() end,
            window = { open = function(spec) items = spec.items return { close = function() end } end },
            map = { fly = function() end },
            http = {
                fetch_cached = function()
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
