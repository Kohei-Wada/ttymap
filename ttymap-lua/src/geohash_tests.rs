//! The geohash plugin's algorithm.

use mlua::Lua;

use crate::test_support::fetched_plugins;
use crate::vm::{install_builtin_searcher, prepend_package_path};

/// Evaluate `code` where `require "plugin.geohash.algorithm"` resolves.
fn eval(code: &str) -> String {
    crate::runtimepath::ensure_runtime_path_for_tests();
    let lua = Lua::new();
    install_builtin_searcher(&lua).expect("install searcher");
    prepend_package_path(&lua, &fetched_plugins());
    lua.load(code).eval().expect("geohash algorithm")
}

#[test]
fn geohash_algorithm_matches_published_points() {
    // Expected points from xkcd #426, the wiki's 30W compliance table,
    // and geohashing.site expedition pages (DJIA values from geo.crox.net).
    let out = eval(
        r#"
        local a = require "plugin.geohash.algorithm"
        local cases = {
            { "2005-05-26", "10458.68", 37.5, -122.5 },
            { "2008-05-27", "12479.63", 68.5, -30.5 },
            { "2008-05-27", "12620.90", 68.5, -29.5 },
            { "2026-10-02", "51241.18", 41.5, -87.5 },
            { "2026-10-02", "51008.36", -36.5, 144.5 },
            { "2026-10-08", "51406.44", 51.5, -0.5 },
        }
        local out = {}
        for _, c in ipairs(cases) do
            local lat, lon = a.compute(c[1], c[2], a.graticule_of(c[3]), a.graticule_of(c[4]))
            out[#out + 1] = string.format("%.5f,%.5f", lat, lon)
        end
        return table.concat(out, " ")
        "#,
    );
    assert_eq!(
        out,
        "37.85771,-122.54454 68.20968,-30.10144 68.12537,-29.57711 \
         41.87718,-87.97394 -36.87241,144.51703 51.47908,-0.15883"
    );
}

#[test]
fn geohash_djia_date_follows_30w_rule() {
    let out = eval(
        r#"
        local a = require "plugin.geohash.algorithm"
        local g = a.graticule_of
        return table.concat({
            a.djia_date("2008-05-27", g(-30.0)),
            a.djia_date("2008-05-27", g(-29.5)),
            a.djia_date("2008-05-26", g(10.5)),
            a.djia_date("2026-03-01", g(139.7)),
            a.djia_date("2026-10-08", g(-0.2)),
            a.graticule_label(g(-0.5)),
            a.graticule_label(g(0.5)),
        }, " ")
        "#,
    );
    assert_eq!(
        out,
        "2008-05-27 2008-05-26 2008-05-26 2026-02-28 2026-10-07 -0 0"
    );
}
