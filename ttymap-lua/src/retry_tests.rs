//! When the wiki plugin asks again by itself.

use crate::test_support::org_plugin;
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
