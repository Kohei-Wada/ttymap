//! UI layer — the single screen-rendering pass.
//!
//! No state of its own. App owns the latest [`MapFrame`] (drained
//! from the render thread each tick) and passes it through to
//! [`draw`] alongside the compositor. Built-in chrome
//! (info / scale_bar / attribution) all migrated to plugins, so this
//! module is now a thin layout + draw routine.

use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders};

use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::UserPolyline;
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
    pub overlay_sink: &'a mut Vec<UserPolyline>,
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
    let area = f.area();
    let map_inner = if show_ui {
        // World frame highlights when focus is on the map. The
        // colour rule mirrors the per-panel border in
        // `UiTheme::panel`: focused -> focus, otherwise muted.
        let map_border = if compositor.is_base_focused() {
            theme.focus
        } else {
            theme.muted_color
        };
        let mut map_block = Block::new()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(map_border))
            .title(" world ");
        if let Some(hint) = lua.frame_hint() {
            map_block = map_block.title_bottom(Line::from(format!(" {hint} ")).right_aligned());
        }
        let inner = map_block.inner(area);
        f.render_widget(map_block, area);
        inner
    } else {
        area
    };

    let mut top_right_rows = 0;
    let mut front = Vec::new();
    if let Some(map_frame) = map_frame {
        f.render_widget(
            ttymap_tui::frame_widget::MapFrameWidget(map_frame),
            map_inner,
        );

        // Lua per-frame overlays. Bundled chrome reads `show_ui`;
        // user/plugin map overlays can still paint in borderless mode.
        let mut api = MapApi::new_with_ui(
            f.buffer_mut(),
            map_inner,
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
        top_right_rows = api.top_right_rows();
        front = api.into_front();
    }

    ttymap_tui::compositor::render::paint(
        compositor,
        f,
        map_inner,
        top_right_rows,
        window_width,
        theme,
        ctx,
    );
    draw_front(&front, f.buffer_mut(), map_inner, theme);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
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

    /// The screen over a map of `.` that fills its border.
    fn screen(compositor: &Compositor) -> Vec<String> {
        screen_with(compositor, true, None)
    }

    /// `startup` runs as a `-c` chunk after the test init.lua.
    fn screen_with(compositor: &Compositor, show_ui: bool, startup: Option<&str>) -> Vec<String> {
        screen_of(compositor, show_ui, startup, None)
    }

    fn screen_of(
        compositor: &Compositor,
        show_ui: bool,
        startup: Option<&str>,
        credits: Option<&str>,
    ) -> Vec<String> {
        use_test_runtime();
        let (w, h) = (80, 24);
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
            cols: w - 2,
            rows: h - 2,
            center: LonLat { lon: 0.0, lat: 0.0 },
            zoom: 1.0,
            view3d: None,
            credits: credits.map(str::to_string),
        };
        let theme = UiTheme::from_palette(&DARK);
        let ctx = Context {
            theme_id: ThemeId::Dark,
            cursor: None,
        };
        let mut sink = Vec::new();
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|f| {
                draw(
                    f,
                    DrawInputs {
                        map_frame: Some(&frame),
                        compositor,
                        lua: &lua.handle,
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
    fn bottom_border_shows_the_frame_hint() {
        let mut c = Compositor::new();
        c.push(Box::new(Base));
        c.push(Box::new(Card));
        let set = Some(r#"ttymap.api.frame.set_hint("? Toggle help")"#);
        let bottom = screen_with(&c, true, set)[23].clone();
        assert!(bottom.starts_with("└──"), "{bottom}");
        assert!(bottom.ends_with("── ? Toggle help ┘"), "{bottom}");

        let cleared = Some(r#"ttymap.api.frame.set_hint("x"); ttymap.api.frame.set_hint(nil)"#);
        let none = screen_with(&c, true, cleared)[23].clone();
        assert_eq!(none, format!("└{}┘", "─".repeat(78)));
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
        let line = |credits| screen_of(&c, true, Some(&startup), credits)[22].clone();
        assert!(line(None).contains("© OSM"), "{}", line(None));
        assert!(!line(None).contains("Terrain"), "{}", line(None));
        let with = line(Some("Terrain © X"));
        assert!(with.contains("© OSM · Terrain © X"), "{with}");
    }

    #[test]
    fn front_text_is_drawn_over_windows() {
        let mut compositor = Compositor::new();
        compositor.push(Box::new(Base));
        let before = screen(&compositor);
        assert!(before[3].contains("behind"));
        assert!(before[4].contains("front"));
        compositor.push(Box::new(Card));
        let after = screen(&compositor);
        assert!(!after[3].contains("behind"), "{}", after[3]);
        assert!(after[4].contains("front"), "{}", after[4]);
    }

    #[test]
    fn opening_a_window_keeps_the_canvas() {
        let mut compositor = Compositor::new();
        compositor.push(Box::new(Base));
        let before = screen(&compositor);
        compositor.push(Box::new(Card));
        let after = screen(&compositor);
        let rows = 1..23;
        assert!(after.iter().any(|r| r.contains(&"#".repeat(40))));
        for y in rows {
            for (b, a) in before[y].chars().zip(after[y].chars()) {
                assert!(a == b || a == '#', "row {y}: {b:?} became {a:?}");
            }
        }
    }
}
