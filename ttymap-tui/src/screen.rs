//! The screen the core composes each frame and a frontend presents:
//! the engine's map and the [`Grid`] of cells drawn over it.

use std::sync::Arc;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use ttymap_engine::map::render::frame::MapFrame;

use crate::frame_widget::MapFrameWidget;
use crate::grid::Grid;

pub struct Screen {
    /// The map, before its first frame `None`.
    pub map: Option<Arc<MapFrame>>,
    /// Everything over the map: Lua's drawing, the windows, the palette.
    pub over: Grid,
    /// The engine draw the map answers.
    pub drawn: u64,
}

impl Screen {
    pub fn new(area: Rect) -> Self {
        Self {
            map: None,
            over: Grid::new(area),
            drawn: 0,
        }
    }

    /// A screen of `map` alone.
    pub fn of_map(map: Arc<MapFrame>) -> Self {
        let area = Rect::new(0, 0, map.cols, map.rows);
        Self {
            map: Some(map),
            ..Self::new(area)
        }
    }

    pub fn area(&self) -> Rect {
        self.over.area()
    }

    /// Draw the screen into `buf`.
    pub fn present(&self, buf: &mut Buffer) {
        if let Some(map) = &self.map {
            MapFrameWidget(map).render(self.area(), buf);
        }
        self.over.draw(buf);
    }

    /// The screen in a buffer of its own.
    pub fn to_buffer(&self) -> Buffer {
        let mut buf = Buffer::empty(self.area());
        self.present(&mut buf);
        buf
    }
}
