//! Mouse adapter — translates raw crossterm `MouseEvent`s into a
//! sequence of `UserCommand`s for the main loop to dispatch.
//!
//! *Adapter* (not a router): wraps a device API
//! (`crossterm::MouseEvent`) and produces a different shape
//! (`UserCommand`), in the GoF sense. It does not decide where the
//! output goes — every message flows straight to `App::dispatch`.
//! Hit-testing against individual surfaces (click inside palette
//! popup vs. click on the map) is future work; when added, a
//! separate routing step would sit between this adapter and
//! `dispatch`, matching the cached-`Rect` + `contains` pattern used
//! by helix, zellij, bottom, and ratatui's own recommendation.
//!
//! Owns cross-event drag state (`drag_from`) because translating a
//! `Drag` event into `PanCells(dx, dy)` requires knowing the
//! previous position. That state is *this adapter's translation
//! concern* (protocol-level event correlation, same role as
//! zellij's `mouse_old_event`), not something the broader app cares
//! about, so it stays encapsulated here. If drag state ever starts
//! holding *semantic* information (world-space anchor, selected
//! feature, …) it should move to the relevant domain type — helix
//! puts its `mouse_down_range: Range` on `Editor` for that reason.
//!
//! Key and mouse paths are intentionally not symmetric: keyboard
//! routes through the [`compositor`](crate::compositor) for focus
//! delivery before producing a `UserCommand`, while mouse is a pure
//! translator with no focus involvement. Both emit the same `UserCommand`
//! vocabulary on the output side: every event emits a leading
//! `CursorMoved`; drag additionally emits `Map(PanCells)`, or
//! `Map(Turn { .. })` for a right or Ctrl + left drag in 3D; scroll
//! emits `Map(ZoomAt { ... })`.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use ttymap_engine::map::MapAction;
use ttymap_shared::UserCommand;

/// Degrees a drag across the whole screen turns the 3D camera.
const TURN_PER_WIDTH: f64 = 360.0;
/// Degrees a drag down the whole screen tilts it.
const TILT_PER_HEIGHT: f64 = 90.0;

#[derive(Default)]
pub struct MouseAdapter {
    drag_from: Option<(u16, u16)>,
}

impl MouseAdapter {
    /// Translate a raw mouse event into zero or more `UserCommand`s.
    /// Every event emits a leading `Ui(CursorMoved)` for the overlay
    /// readout; the `resolve` stage appends any additional message
    /// (drag → pan or turn, scroll → zoom). `is_3d` picks what a
    /// right or Ctrl + left drag does.
    pub fn translate(&mut self, event: MouseEvent, is_3d: bool) -> Vec<UserCommand> {
        let size = crossterm::terminal::size().unwrap_or((80, 24));
        let mut msgs = vec![UserCommand::CursorMoved(event.column, event.row)];
        if let Some(msg) = self.resolve(event, size, is_3d) {
            msgs.push(msg);
        }
        msgs
    }

    fn resolve(
        &mut self,
        event: MouseEvent,
        (cols, rows): (u16, u16),
        is_3d: bool,
    ) -> Option<UserCommand> {
        let anchor_dx = event.column as f64 - cols as f64 / 2.0;
        let anchor_dy = event.row as f64 - rows as f64 / 2.0;
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);

        match event.kind {
            MouseEventKind::Moved => None,
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {
                self.drag_from = Some((event.column, event.row));
                None
            }
            MouseEventKind::Drag(button @ (MouseButton::Left | MouseButton::Right)) => {
                let (prev_x, prev_y) = self.drag_from?;
                let dx = event.column as i16 - prev_x as i16;
                let dy = event.row as i16 - prev_y as i16;
                self.drag_from = Some((event.column, event.row));
                if dx == 0 && dy == 0 {
                    return None;
                }
                let turns = button == MouseButton::Right || ctrl;
                if !turns {
                    return Some(UserCommand::Map(MapAction::PanCells(dx, dy)));
                }
                if !is_3d {
                    // Ctrl + left drag still pans the flat map.
                    return (button == MouseButton::Left)
                        .then_some(UserCommand::Map(MapAction::PanCells(dx, dy)));
                }
                // The view follows the hand: drag right swings the scene
                // right, drag up lays it down toward the horizon.
                Some(UserCommand::Map(MapAction::Turn {
                    heading: -f64::from(dx) * TURN_PER_WIDTH / f64::from(cols.max(1)),
                    pitch: f64::from(dy) * TILT_PER_HEIGHT / f64::from(rows.max(1)),
                }))
            }
            MouseEventKind::Up(MouseButton::Left | MouseButton::Right) => {
                self.drag_from = None;
                None
            }
            MouseEventKind::ScrollUp => Some(UserCommand::Map(MapAction::ZoomAt {
                anchor_dx,
                anchor_dy,
                dir: 1,
            })),
            MouseEventKind::ScrollDown => Some(UserCommand::Map(MapAction::ZoomAt {
                anchor_dx,
                anchor_dy,
                dir: -1,
            })),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u16, u16) = (200, 60);

    fn ev(kind: MouseEventKind, column: u16, row: u16, modifiers: KeyModifiers) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers,
        }
    }

    /// The map commands a drag from (100, 30) to (120, 24) produces.
    fn drag(button: MouseButton, modifiers: KeyModifiers, is_3d: bool) -> Vec<MapAction> {
        let mut mouse = MouseAdapter::default();
        [
            ev(MouseEventKind::Down(button), 100, 30, modifiers),
            ev(MouseEventKind::Drag(button), 110, 27, modifiers),
            ev(MouseEventKind::Drag(button), 120, 24, modifiers),
            ev(MouseEventKind::Up(button), 120, 24, modifiers),
        ]
        .into_iter()
        .filter_map(|e| mouse.resolve(e, SIZE, is_3d))
        .map(|msg| match msg {
            UserCommand::Map(action) => action,
            other => panic!("{other:?}"),
        })
        .collect()
    }

    #[test]
    fn right_drag_turns_and_tilts_in_3d() {
        let turn = MapAction::Turn {
            heading: -18.0,
            pitch: -4.5,
        };
        assert_eq!(
            drag(MouseButton::Right, KeyModifiers::NONE, true),
            [turn.clone(), turn]
        );
    }

    #[test]
    fn a_drag_across_the_screen_is_a_full_turn() {
        let mut mouse = MouseAdapter::default();
        mouse.resolve(
            ev(
                MouseEventKind::Down(MouseButton::Right),
                0,
                0,
                KeyModifiers::NONE,
            ),
            SIZE,
            true,
        );
        let msg = mouse.resolve(
            ev(
                MouseEventKind::Drag(MouseButton::Right),
                200,
                60,
                KeyModifiers::NONE,
            ),
            SIZE,
            true,
        );
        assert_eq!(
            msg,
            Some(UserCommand::Map(MapAction::Turn {
                heading: -360.0,
                pitch: 90.0
            }))
        );
    }

    #[test]
    fn ctrl_left_drag_equals_right_drag() {
        assert_eq!(
            drag(MouseButton::Left, KeyModifiers::CONTROL, true),
            drag(MouseButton::Right, KeyModifiers::NONE, true)
        );
    }

    #[test]
    fn left_drag_still_pans_in_3d() {
        let pan = MapAction::PanCells(10, -3);
        assert_eq!(
            drag(MouseButton::Left, KeyModifiers::NONE, true),
            [pan.clone(), pan]
        );
    }

    #[test]
    fn on_the_flat_map_nothing_new_happens() {
        assert_eq!(drag(MouseButton::Right, KeyModifiers::NONE, false), []);
        assert_eq!(
            drag(MouseButton::Left, KeyModifiers::CONTROL, false),
            drag(MouseButton::Left, KeyModifiers::NONE, false)
        );
    }
}
