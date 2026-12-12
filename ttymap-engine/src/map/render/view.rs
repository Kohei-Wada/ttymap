//! Map view — determines which tiles are visible at the current center/zoom.
//! Pure calculation, no side effects.

use crate::geo::{self, ScreenTurn};

/// A tile positioned on the north-up canvas (pixel coordinates); a
/// turned map turns it about the canvas center when drawing.
#[derive(Clone)]
pub struct VisibleTile {
    pub x: i32,
    pub y: i32,
    pub z: u32,
    pub pos_x: f64,
    pub pos_y: f64,
    pub size: f64,
}

/// Calculate which tiles are visible for the given center, zoom, and screen
/// size, with the map turned by `turn`.
pub fn visible_tiles(
    center_lon: f64,
    center_lat: f64,
    zoom: f64,
    width: usize,
    height: usize,
    turn: Option<&ScreenTurn>,
) -> Vec<VisibleTile> {
    let z = geo::base_zoom(zoom);
    let center = geo::ll2tile(center_lon, center_lat, z);
    let tile_size = geo::tile_size_at_zoom(zoom);
    let grid_size = geo::tile_grid_size(z);

    let mut tiles = Vec::new();

    // Dynamic scan radius: cover the viewport plus one tile of slack
    // on each side so we never leave a gap at the edges (issue #95).
    // The per-tile visibility check below filters anything that falls
    // off-screen, so being generous here is cheap.
    let (reach_w, reach_h) = turn.map_or((width as f64 / 2.0, height as f64 / 2.0), |t| t.reach());
    let half_w_tiles = (reach_w / tile_size).ceil() as i32 + 1;
    let half_h_tiles = (reach_h / tile_size).ceil() as i32 + 1;

    for dy in -half_h_tiles..=half_h_tiles {
        for dx in -half_w_tiles..=half_w_tiles {
            let tile_x = center.x.floor() as i32 + dx;
            let tile_y = center.y.floor() as i32 + dy;

            if tile_y < 0 || tile_y >= grid_size {
                continue;
            }

            let pos_x = width as f64 / 2.0 - (center.x - tile_x as f64) * tile_size;
            let pos_y = height as f64 / 2.0 - (center.y - tile_y as f64) * tile_size;

            let off_screen = match turn {
                None => {
                    pos_x >= width as f64
                        || pos_y >= height as f64
                        || pos_x + tile_size <= 0.0
                        || pos_y + tile_size <= 0.0
                }
                Some(turn) => misses(
                    turn,
                    [pos_x, pos_y, pos_x + tile_size, pos_y + tile_size],
                    width,
                    height,
                ),
            };
            if off_screen {
                continue;
            }

            let wrapped_x = tile_x.rem_euclid(grid_size);

            tiles.push(VisibleTile {
                x: wrapped_x,
                y: tile_y,
                z,
                pos_x,
                pos_y,
                size: tile_size,
            });
        }
    }

    tiles
}

/// Whether the north-up box `[x0, y0, x1, y1]` turned by `turn` misses
/// the `width` x `height` screen. Two rectangles are apart when they
/// are apart along an edge of one of them: the screen's edges, after
/// the turn, then the box's, before it.
pub(super) fn misses(
    turn: &ScreenTurn,
    [x0, y0, x1, y1]: [f64; 4],
    width: usize,
    height: usize,
) -> bool {
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
    let turned = corners.map(|(cx, cy)| turn.apply(cx, cy));
    if apart(&turned, (0.0, width as f64), (0.0, height as f64)) {
        return true;
    }
    let screen = [
        (0.0, 0.0),
        (width as f64, 0.0),
        (0.0, height as f64),
        (width as f64, height as f64),
    ];
    let unturned = screen.map(|(sx, sy)| turn.undo(sx, sy));
    apart(&unturned, (x0, x1), (y0, y1))
}

/// Whether `points` all lie on one side of the box `xs` x `ys`.
fn apart(points: &[(f64, f64)], xs: (f64, f64), ys: (f64, f64)) -> bool {
    points.iter().all(|p| p.0 >= xs.1)
        || points.iter().all(|p| p.0 <= xs.0)
        || points.iter().all(|p| p.1 >= ys.1)
        || points.iter().all(|p| p.1 <= ys.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_visible_tiles_at_zoom0() {
        // Zoom 0: only 1 tile in the grid (0,0)
        let tiles = visible_tiles(0.0, 0.0, 0.0, 200, 200, None);
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|t| t.z == 0));
    }

    #[test]
    fn test_visible_tiles_at_zoom1() {
        // Zoom 1: 2x2 grid, Berlin should see a few tiles
        let tiles = visible_tiles(13.4, 52.5, 1.0, 400, 400, None);
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|t| t.z == 1));
    }

    #[test]
    fn test_visible_tiles_wraps_longitude() {
        // Near the date line — tile x should wrap
        let tiles = visible_tiles(179.9, 0.0, 2.0, 400, 400, None);
        assert!(!tiles.is_empty());
        for t in &tiles {
            assert!(t.x >= 0, "tile x should be non-negative after wrapping");
        }
    }

    #[test]
    fn test_visible_tiles_polar_clamp() {
        // Near north pole — some y tiles should be skipped
        let tiles = visible_tiles(0.0, 85.0, 2.0, 400, 400, None);
        for t in &tiles {
            let grid = geo::tile_grid_size(t.z);
            assert!(
                t.y >= 0 && t.y < grid,
                "tile y={} out of grid {}",
                t.y,
                grid
            );
        }
    }

    /// Regression for issue #95. A 3×3 fixed scan covers at most
    /// `3 × tile_size` pixels in each direction (~768 at z≥1). On
    /// large terminals, the viewport edges are left blank — visible
    /// black gaps. The visible tile set must scale with screen size.
    #[test]
    fn visible_tiles_cover_large_viewport() {
        // 2000×1000 px viewport at z=4 → tile_size=256. The viewport
        // is ~7.8 tiles wide and ~3.9 tall; a 3×3 scan reaches only
        // 768 px on each axis so the right/bottom would be uncovered.
        let tiles = visible_tiles(0.0, 0.0, 4.0, 2000, 1000, None);
        assert!(!tiles.is_empty());

        let min_x = tiles.iter().map(|t| t.pos_x).fold(f64::INFINITY, f64::min);
        let max_x = tiles
            .iter()
            .map(|t| t.pos_x + t.size)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = tiles.iter().map(|t| t.pos_y).fold(f64::INFINITY, f64::min);
        let max_y = tiles
            .iter()
            .map(|t| t.pos_y + t.size)
            .fold(f64::NEG_INFINITY, f64::max);

        assert!(min_x <= 0.0, "left edge uncovered (min_x={min_x})");
        assert!(max_x >= 2000.0, "right edge uncovered (max_x={max_x})");
        assert!(min_y <= 0.0, "top edge uncovered (min_y={min_y})");
        assert!(max_y >= 1000.0, "bottom edge uncovered (max_y={max_y})");
    }

    /// Every pixel of a turned screen lies on a visible tile, and every
    /// visible tile reaches the screen (to within a sample step).
    #[test]
    fn turned_tiles_cover_the_screen_and_nothing_else() {
        for heading in [30.0, 45.0, 90.0, 200.0] {
            for (zoom, w, h) in [(12.3, 400, 240), (3.0, 400, 240), (15.0, 2000, 300)] {
                let turn = ScreenTurn::new(heading, w as f64, h as f64).unwrap();
                let tiles = visible_tiles(139.76, 35.68, zoom, w, h, Some(&turn));
                let on = |t: &VisibleTile, (x, y): (f64, f64)| {
                    t.pos_x <= x && x <= t.pos_x + t.size && t.pos_y <= y && y <= t.pos_y + t.size
                };
                for sx in (0..=w).step_by(5) {
                    for sy in (0..=h).step_by(5) {
                        let p = turn.undo(sx as f64, sy as f64);
                        assert!(
                            tiles.iter().any(|t| on(t, p)),
                            "{heading} z{zoom} {w}x{h}: ({sx},{sy}) uncovered"
                        );
                    }
                }
                for t in &tiles {
                    let steps = 32;
                    let hits = (0..=steps).any(|i| {
                        (0..=steps).any(|j| {
                            let k = t.size / steps as f64;
                            let (x, y) = turn.apply(t.pos_x + i as f64 * k, t.pos_y + j as f64 * k);
                            // A sliver between two samples counts.
                            (-k..=w as f64 + k).contains(&x) && (-k..=h as f64 + k).contains(&y)
                        })
                    });
                    assert!(
                        hits,
                        "{heading} z{zoom} {w}x{h}: tile {},{} off screen",
                        t.x, t.y
                    );
                }
            }
        }
    }

    #[test]
    fn test_visible_tiles_size_positive() {
        let tiles = visible_tiles(0.0, 0.0, 3.0, 300, 300, None);
        for t in &tiles {
            assert!(t.size > 0.0);
        }
    }
}
