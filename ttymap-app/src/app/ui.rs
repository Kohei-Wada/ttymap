//! UI layer — the single screen-rendering pass.
//!
//! No state of its own. App owns the latest [`MapFrame`] (drained
//! from the render thread each tick) and passes it through to
//! [`draw`] alongside the compositor. Built-in chrome
//! (info / scale_bar / attribution) all migrated to plugins, so this
//! module is now a thin layout + draw routine.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use ttymap_engine::map::render::frame::MapFrame;
use ttymap_engine::map::render::overlay::UserPolyline;
use ttymap_lua::{LuaHandle, MapApi, map_api::draw_front};
use ttymap_tui::compositor::{Compositor, Context};
use ttymap_tui::theme::UiTheme;

/// Draw the full screen. Caller passes the latest map snapshot
/// (or `None` if the render thread hasn't produced one yet) plus
/// the compositor; world-space overlays (wiki markers etc., painted
/// by Lua plugins through `lua::tick::dispatch_tick`) and on-top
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
    let (main_area, footer_area) = if show_ui {
        let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    let map_inner = if show_ui {
        // World frame highlights when focus is on the map. The
        // colour rule mirrors the per-panel border in
        // `UiTheme::panel`: focused -> accent, otherwise muted.
        let map_border = if compositor.is_base_focused() {
            theme.accent
        } else {
            theme.muted_color
        };
        let map_block = Block::new()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(map_border))
            .title(" world ");
        let inner = map_block.inner(main_area);
        f.render_widget(map_block, main_area);
        inner
    } else {
        main_area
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

    let Some(footer_area) = footer_area else {
        return;
    };

    let hints = build_hints(compositor);
    let sep = Span::styled("  ", Style::default().fg(theme.muted_color));
    let mut spans: Vec<Span> = Vec::new();

    // Lead with the focused component's name (e.g. "[wiki]") so the
    // user can tell which plugin is consuming keystrokes when modals
    // stack. Empty for the base layer — no chrome when focus is on
    // the map itself.
    let focused = compositor.focused_name();
    if !focused.is_empty() {
        spans.push(Span::styled(
            format!(" {} ", focused),
            Style::default().fg(theme.bg).bg(theme.accent_alt),
        ));
        spans.push(sep.clone());
    }

    for (i, (key, desc)) in hints.iter().enumerate() {
        if i > 0 {
            spans.push(sep.clone());
        }
        spans.push(Span::styled(
            format!(" {} ", key),
            Style::default().fg(theme.bg).bg(theme.accent),
        ));
        spans.push(Span::styled(
            format!(" {}", desc),
            Style::default().fg(theme.muted_color),
        ));
    }
    let footer = Paragraph::new(Line::from(spans));
    f.render_widget(footer, footer_area);
}

fn build_hints(compositor: &Compositor) -> Vec<(&'static str, &'static str)> {
    let mut hints = compositor.footer_hints();
    // Cycle hint: meaningful whenever there's more than just the
    // base layer on the stack — Tab toggles focus between the base
    // and any modal(s), including the single-modal case.
    if compositor.len() > 1 {
        let cycle_hint = ("Tab/S-Tab", "focus");
        match hints.iter().position(|(k, _)| *k == "q") {
            Some(i) => hints.insert(i, cycle_hint),
            None => hints.push(cycle_hint),
        }
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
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
    fn use_test_runtime() {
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
        use_test_runtime();
        let (w, h) = (80, 24);
        let (lua, ..) = ttymap_lua::build_subsystem(ttymap_config::Config::default());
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
                        show_ui: true,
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
