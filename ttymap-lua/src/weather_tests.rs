//! `ttymap.map.set_weather` and its handle.

use ttymap_engine::config::Weather;
use ttymap_shared::UserCommand;
use ttymap_tui::compositor::op::Op;

/// Run `body`; the weathers it sent.
fn run(body: &str) -> Vec<Weather> {
    let ops = crate::test_support::run("", body).ops;
    ops.borrow()
        .iter()
        .filter_map(|op| match op {
            Op::Command(UserCommand::SetWeather(w)) => Some(*w),
            _ => None,
        })
        .collect()
}

#[test]
fn the_handle_takes_the_weather_back_once() {
    let sent = run(r#"
        local h = ttymap.map.set_weather{ cloud = 0.25, visibility = 900 }
        h:remove()
        h:remove()
    "#);
    let set = Weather {
        cloud: 0.25,
        visibility: Some(900.0),
        ..Weather::default()
    };
    assert_eq!(sent, [set, Weather::default()]);
}

#[test]
fn a_second_weather_takes_over_and_the_first_handle_does_nothing() {
    let sent = run(r#"
        local first = ttymap.map.set_weather{ cloud = 1 }
        local second = ttymap.map.set_weather{}
        first:remove()
        assert(second)
    "#);
    assert_eq!(sent.len(), 2);
}

#[test]
fn a_wrong_amount_is_an_error_and_sends_nothing() {
    let sent = run(r#"
        for _, bad in ipairs({
            { cloud = 1.5 }, { cloud = -1 }, { cloud = 0/0 }, { visibility = -1 },
            { visibility = 1/0 }, { cloud = "gray" }, { clouds = 1 }, { rain = -1 }, { snow = "a bit" }, { thunder = 1 },
        }) do
            assert(not pcall(ttymap.map.set_weather, bad))
        end
        assert(not pcall(ttymap.map.set_weather))
    "#);
    assert_eq!(sent, []);
}
