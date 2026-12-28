//! Notifications as `ttymap.toast` draws them.

use ttymap_engine::map::render::overlay::Overlays;
use ttymap_shared::event::{Event, Level};

use crate::MapApi;
use crate::test_support::{Vm, fixture};

/// The rows a 40x18 map shows after `messages` were notified.
fn notified(setup: &str, messages: &[&str]) -> Vec<String> {
    let vm = Vm::new();
    vm.exec(setup);
    for message in messages {
        vm.bus.publish(Event::Notify {
            message: message.to_string(),
            level: Level::Info,
        });
    }
    // Tall enough for the nine rows kept free under the popups.
    let (mut buf, area, frame, theme) = fixture(40, 18);
    let mut sink = Overlays::default();
    let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
    vm.ticks.dispatch(&mut api);
    let front = api.into_front();
    crate::map_api::draw_front(&front, &mut buf.grid, area, &theme);
    buf.show();
    let wide = |x: u16, y: u16| {
        x > 0 && unicode_width::UnicodeWidthStr::width(buf[(x - 1, y)].symbol()) == 2
    };
    (0..18)
        .map(|y| {
            (0..40)
                .filter(|&x| !wide(x, y))
                .map(|x| buf[(x, y)].symbol())
                .collect()
        })
        .collect()
}

const NOTIFY: &str = r#"require("ttymap.toast").setup()"#;

#[test]
fn notification_borders_line_up() {
    let rows = notified(NOTIFY, &["first", "書写山 ok"]);
    let popup: Vec<&str> = rows[6..9].iter().map(|r| r.trim()).collect();
    assert_eq!(popup, ["╭───────────╮", "│ 書写山 ok │", "╰───────────╯"]);
    for row in &rows[6..9] {
        assert_eq!(unicode_width::UnicodeWidthStr::width(row.as_str()), 40);
        assert!(!row.ends_with(' '), "{row:?}");
    }
    assert!(rows[3].contains("│ first │"), "older ones are above");
    assert!(rows[9..].iter().all(|r| r.trim().is_empty()));
}

#[test]
fn long_notification_wraps_and_shows_its_end() {
    let narrow = r#"require("ttymap.toast").setup({ max_text_width = 10 })"#;
    let rows = notified(narrow, &["ttymap.opt.cache.memory_mb: got 256.5"]);
    let popup: Vec<&str> = rows[3..9].iter().map(|r| r.trim()).collect();
    assert_eq!(
        popup,
        [
            "╭────────────╮",
            "│ ttymap.opt │",
            "│ .cache.mem │",
            "│ ory_mb:    │",
            "│ got 256.5  │",
            "╰────────────╯",
        ]
    );
    let rows = notified(narrow, &["書写山円教寺"]);
    assert!(rows[6].contains("│ 書写山円教 │"), "{:?}", rows[6]);
    assert!(rows[7].contains("│ 寺         │"), "{:?}", rows[7]);
}

#[test]
fn long_notification_wraps_within_a_narrow_map() {
    let rows = notified(NOTIFY, &["word ".repeat(20).trim()]);
    let popup: Vec<&str> = rows
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty())
        .collect();
    assert_eq!(
        popup.first(),
        Some(&format!("╭{}╮", "─".repeat(36)).as_str())
    );
    assert_eq!(popup.len(), 2 + 3, "{popup:?}");
    assert_eq!(popup.iter().filter(|r| r.contains("word")).count(), 3);
}

#[test]
fn notification_of_several_lines_stays_on_one_row() {
    let rows = notified(NOTIFY, &["a\nb\tc"]);
    assert!(rows[7].contains("│ a b c │"), "{:?}", rows[7]);
    assert!(rows[6].contains(&format!("╭{}╮", "─".repeat(7))));
}

#[test]
fn ttl_secs_sets_how_long_a_popup_stays() {
    let shown = |setup: &str| {
        notified(setup, &["hello"])
            .iter()
            .any(|r| r.contains("hello"))
    };
    assert!(shown(NOTIFY));
    assert!(!shown(r#"require("ttymap.toast").setup({ ttl_secs = 0 })"#));
}

#[test]
fn a_popup_goes_when_the_clock_passes_its_ttl() {
    let vm = Vm::new();
    vm.exec(r#"require("ttymap.toast").setup({ ttl_secs = 4 })"#);
    let t0 = std::time::Instant::now() + std::time::Duration::from_secs(10);
    vm.ticks.set_now(t0);
    vm.bus.publish(Event::Notify {
        message: "hello".to_string(),
        level: Level::Info,
    });
    let shown_at = |secs: u64| {
        vm.ticks.set_now(t0 + std::time::Duration::from_secs(secs));
        let (mut buf, area, frame, theme) = fixture(40, 18);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        vm.ticks.dispatch(&mut api);
        let front = api.into_front();
        crate::map_api::draw_front(&front, &mut buf.grid, area, &theme);
        buf.show();
        (0..18).any(|y| {
            (0..40)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .contains("hello")
        })
    };
    assert!(shown_at(3));
    assert!(!shown_at(5));
}

#[test]
fn a_hidden_popup_waits_its_turn_to_be_shown() {
    let vm = Vm::new();
    vm.exec(r#"require("ttymap.toast").setup({ ttl_secs = 4 })"#);
    let t0 = std::time::Instant::now() + std::time::Duration::from_secs(10);
    vm.ticks.set_now(t0);
    for message in ["oldest", "b", "c", "d"] {
        vm.bus.publish(Event::Notify {
            message: message.to_string(),
            level: Level::Info,
        });
    }
    let screen_at = |secs: u64| {
        vm.ticks.set_now(t0 + std::time::Duration::from_secs(secs));
        let (mut buf, area, frame, theme) = fixture(40, 30);
        let mut sink = Overlays::default();
        let mut api = MapApi::new(&mut buf.grid, area, &frame, &theme, None, &mut sink);
        vm.ticks.dispatch(&mut api);
        let front = api.into_front();
        crate::map_api::draw_front(&front, &mut buf.grid, area, &theme);
        buf.show();
        (0..30)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<String>()
    };
    let first = screen_at(0);
    assert!(first.contains("+1 more") && !first.contains("oldest"));
    assert!(!screen_at(3).contains("oldest"));
    let later = screen_at(5);
    assert!(later.contains("│ oldest │") && !later.contains("│ d │"));
    assert!(!screen_at(10).contains("oldest"));
}
