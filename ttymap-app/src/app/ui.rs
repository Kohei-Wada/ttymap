//! UI layer — the single screen-rendering pass.
//!
//! No state of its own. App owns the latest [`MapFrame`] (drained
//! from the render thread each tick) and passes it through to
//! [`draw`] alongside the compositor. Built-in chrome
//! (info / scale_bar / attribution) all migrated to plugins, so this
//! module is now a thin layout + draw routine.

use ratatui::Frame;

use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::Overlays;
use ttymap_lua::{LuaHandle, MapApi, map_api::draw_front};
use ttymap_tui::compositor::{Compositor, Context};
use ttymap_tui::theme::UiTheme;

/// Draw the full screen. Caller passes the latest map snapshot
/// (or `None` if the render thread hasn't produced one yet) plus
/// the compositor; world-space overlays (wiki markers etc., painted
/// by Lua plugins through `LuaHandle::tick`) and on-top
/// panels (via `Component::render`) go through the same draw pass
/// as the map.
/// Per-frame inputs collected by [`App::render_into`]. Bundled
/// to keep [`draw`] under clippy's argument-count threshold and to
/// give related fields a single place to grow.
pub struct DrawInputs<'a> {
    pub map_frame: Option<&'a MapFrame>,
    pub compositor: &'a Compositor,
    pub lua: &'a LuaHandle,
    pub theme: &'a UiTheme,
    pub ctx: &'a Context,
    pub overlay_sink: &'a mut Overlays,
    /// Width of the windows at the left and right.
    pub window_width: u16,
    pub show_ui: bool,
}

pub fn draw(f: &mut Frame, inputs: DrawInputs<'_>) {
    let DrawInputs {
        map_frame,
        compositor,
        lua,
        theme,
        ctx,
        overlay_sink,
        window_width,
        show_ui,
    } = inputs;
    let map_area = f.area();

    let api = if let Some(map_frame) = map_frame {
        f.render_widget(
            ttymap_tui::frame_widget::MapFrameWidget(map_frame),
            map_area,
        );

        // Lua per-frame overlays. Bundled chrome reads `show_ui`;
        // user/plugin map overlays still paint when it is off.
        let mut api = MapApi::new_with_ui(
            f.buffer_mut(),
            map_area,
            map_frame,
            theme,
            ctx.cursor,
            overlay_sink,
            show_ui,
        );
        // Fire the per-frame `"tick"` event on the Lua subsystem
        // against the live MapApi. This is the only per-frame
        // map-paint hook for plugins.
        lua.tick(&mut api);
        if show_ui && let Some(hint) = lua.frame_hint() {
            api.draw_hint(&hint);
        }
        api
    } else {
        // Notifications must show while the map is still loading.
        let mut api = MapApi::without_frame(f.buffer_mut(), map_area, theme, overlay_sink, show_ui);
        lua.tick_before_map(&mut api);
        api
    };
    let top_right_rows = api.top_right_rows();
    let front = api.into_front();

    ttymap_tui::compositor::render::paint(
        compositor,
        f,
        map_area,
        top_right_rows,
        window_width,
        theme,
        ctx,
    );
    draw_front(&front, f.buffer_mut(), map_area, theme);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::text::Line;
    use ratatui::widgets::Paragraph;
    use ttymap_engine::geo::LonLat;
    use ttymap_engine::map::render::frame::MapCell;
    use ttymap_tui::compositor::{Component, Placement, window::RenderWindow};
    use ttymap_tui::theme::{DARK, ThemeId};

    /// Fills its window with `#`.
    struct Card;

    impl Component for Card {
        fn measure(&self, _width: u16) -> Option<u16> {
            Some(5)
        }
        fn render(&self, win: &mut RenderWindow) {
            let area = win.area();
            let rows = vec![Line::from("#".repeat(area.width.into())); area.height.into()];
            win.frame().render_widget(Paragraph::new(rows), area);
        }
        fn placement(&self) -> Placement {
            Placement::Window
        }
    }

    struct Base;
    impl Component for Base {}

    /// A runtime whose only plugin writes on the map every frame.
    pub(crate) fn use_test_runtime() {
        static DIR: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("ttymap-ui-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("init.lua"),
                r#"ttymap.api.frame.on_tick(function(map)
                       map:text_anchored("top-left", 2, "     behind")
                       map:text_anchored("top-left", 3, "     front", "accent", { front = true })
                   end)"#,
            )
            .unwrap();
            ttymap_lua::set_runtime_path(vec![dir]);
        });
    }

    /// The screen over a map of `.`.
    fn screen(compositor: &Compositor) -> Vec<String> {
        screen_with(compositor, true, None)
    }

    /// `startup` runs as a `-c` chunk after the test init.lua.
    fn screen_with(compositor: &Compositor, show_ui: bool, startup: Option<&str>) -> Vec<String> {
        screen_of(compositor, show_ui, startup, None)
    }

    const W: u16 = 80;
    const H: u16 = 24;

    fn screen_of(
        compositor: &Compositor,
        show_ui: bool,
        startup: Option<&str>,
        credits: Option<&str>,
    ) -> Vec<String> {
        use_test_runtime();
        let (w, h) = (W, H);
        let (lua, ..) =
            ttymap_lua::build_subsystem(ttymap_config::Config::default(), startup).expect("build");
        lua.handle.set_attribution(Some("© OSM".to_string()));
        let frame = MapFrame {
            cells: vec![
                MapCell {
                    ch: '.',
                    fg: 7,
                    bg: 0
                };
                usize::from(w) * usize::from(h)
            ],
            cols: w,
            rows: h,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 1.0,
            heading: 0.0,
            view3d: None,
            credits: credits.map(str::to_string),
        };
        render(&lua.handle, compositor, show_ui, Some(&frame))
    }

    fn render(
        lua: &LuaHandle,
        compositor: &Compositor,
        show_ui: bool,
        map_frame: Option<&MapFrame>,
    ) -> Vec<String> {
        let (w, h) = (W, H);
        let theme = UiTheme::from_palette(&DARK);
        let ctx = Context {
            theme_id: ThemeId::Dark,
            cursor: None,
        };
        let mut sink = Overlays::default();
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|f| {
                draw(
                    f,
                    DrawInputs {
                        map_frame,
                        compositor,
                        lua,
                        theme: &theme,
                        ctx: &ctx,
                        overlay_sink: &mut sink,
                        window_width: 40,
                        show_ui,
                    },
                )
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn map_fills_the_screen() {
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        let rows = screen(&c);
        assert_eq!(rows[0], ".".repeat(80));
        assert_eq!(rows[23], ".".repeat(80));
    }

    #[test]
    fn last_row_shows_the_frame_hint() {
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        c.push(Box::new(Card));
        let set = Some(r#"ttymap.api.frame.set_hint("? Toggle help")"#);
        let bottom = screen_with(&c, true, set)[23].clone();
        assert!(bottom.starts_with("...."), "{bottom}");
        assert!(bottom.ends_with(".? Toggle help"), "{bottom}");

        let cleared = Some(r#"ttymap.api.frame.set_hint("x"); ttymap.api.frame.set_hint(nil)"#);
        let none = screen_with(&c, true, cleared)[23].clone();
        assert_eq!(none, ".".repeat(80));
        assert!(
            !screen_with(&c, false, set)
                .iter()
                .any(|r| r.contains("Toggle help"))
        );
    }

    #[test]
    fn attribution_adds_the_frames_credits() {
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        let plugin = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../runtime/lua/plugin/attribution.lua"
        );
        let startup = format!("dofile({plugin:?})");
        let line = |credits| screen_of(&c, true, Some(&startup), credits)[23].clone();
        assert!(line(None).contains("© OSM"), "{}", line(None));
        assert!(!line(None).contains("Terrain"), "{}", line(None));
        let with = line(Some("Terrain © X"));
        assert!(with.contains("© OSM · Terrain © X"), "{with}");
    }

    #[test]
    fn a_notify_shows_before_the_first_map_frame() {
        use_test_runtime();
        let notify = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../runtime/lua/ttymap/notify.lua"
        );
        let startup = format!("dofile({notify:?}).setup()");
        let (lua, ..) =
            ttymap_lua::build_subsystem(ttymap_config::Config::default(), Some(&startup))
                .expect("build");
        lua.bus.publish(ttymap_shared::event::Event::Notify {
            message: "Engine died".to_string(),
            level: ttymap_shared::event::Level::Error,
        });
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        let rows = render(&lua.handle, &c, true, None);
        assert!(
            rows[H as usize - 5].ends_with("│ Engine died │"),
            "{rows:#?}"
        );
        assert!(
            !rows
                .iter()
                .any(|r| r.contains("behind") || r.contains("front")),
            "map-only ticks must wait for a frame: {rows:#?}"
        );
    }

    #[test]
    fn front_text_is_drawn_over_windows() {
        let mut compositor = Compositor::new();
        compositor.push(Box::new(Base));
        let before = screen(&compositor);
        assert!(before[2].contains("behind"));
        assert!(before[3].contains("front"));
        compositor.push(Box::new(Card));
        let after = screen(&compositor);
        assert!(!after[2].contains("behind"), "{}", after[2]);
        assert!(after[3].contains("front"), "{}", after[3]);
    }

    #[test]
    fn opening_a_window_keeps_the_canvas() {
        let mut compositor = Compositor::new();
        compositor.push(Box::new(Base));
        let before = screen(&compositor);
        compositor.push(Box::new(Card));
        let after = screen(&compositor);
        let rows = 0..24;
        assert!(after.iter().any(|r| r.contains(&"#".repeat(40))));
        for y in rows {
            for (b, a) in before[y].chars().zip(after[y].chars()) {
                assert!(a == b || a == '#', "row {y}: {b:?} became {a:?}");
            }
        }
    }
}
