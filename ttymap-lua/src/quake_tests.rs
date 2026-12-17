//! The quake plugin's marks over a real `MapApi`.

use ratatui::buffer::Buffer;
use ttymap_engine::geo::LonLat;
use ttymap_engine::map::render::overlay::Overlays;

use crate::map_api::MapApi;
use crate::test_support::{Vm, fetched_plugins, fixture};

/// The plugin with its feed on, fed `features` (USGS GeoJSON features).
fn quake(features: &str) -> Vm {
    let vm = Vm::new();
    crate::vm::prepend_package_path(&vm.lua, &fetched_plugins());
    vm.exec(&format!(
        r#"
        local body = '{{"features":[{features}]}}'
        ttymap.http.fetch = function()
            return {{ try_take = function() return body end }}
        end
        ttymap.map.fly = function() end
        local commands = {{}}
        ttymap.register_palette_command = function(c) commands[c.label] = c.invoke end
        require "plugin.quake"
        commands["Toggle quakes"]()
        "#
    ));
    vm
}

/// Two ticks over a flat map at `center`, zoom 3: the first fetches,
/// the second draws what came back.
fn draw(vm: &Vm, center: LonLat) -> Buffer {
    let (mut buf, area, mut frame, theme) = fixture(40, 20);
    frame.center = center;
    frame.zoom = 3.0;
    for _ in 0..2 {
        let mut sink = Overlays::default();
        vm.ticks.dispatch(&mut MapApi::new(
            &mut buf.grid,
            area,
            &frame,
            &theme,
            None,
            &mut sink,
        ));
    }
    buf.show();
    buf.map
}

fn feature(lon: f64, lat: f64, mag: f64) -> String {
    format!(r#"{{"geometry":{{"coordinates":[{lon},{lat}]}},"properties":{{"mag":{mag}}}}}"#)
}

#[test]
fn the_larger_quake_is_drawn_over_a_smaller_one_in_its_cell() {
    // Rat Islands, a day of USGS's feed: an M5.7 and an M4.3 50 km apart.
    let vm = quake(&[feature(178.2, 52.354, 5.7), feature(178.248, 51.943, 4.3)].join(","));
    let buf = draw(
        &vm,
        LonLat {
            lon: 178.2,
            lat: 52.354,
        },
    );
    let glyphs: String = buf
        .content()
        .iter()
        .map(|c| c.symbol())
        .filter(|s| *s == "✸" || *s == "·")
        .collect();
    assert_eq!(glyphs, "✸");
}
