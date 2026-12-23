//! `TileKey` — the universal `(z, x, y)` slippy-map tile identifier.
//!
//! Lives at the top of the tile subsystem because every layer below
//! (cache, fetch backends, decoder) speaks in these keys. Keeping the
//! type out of `cache.rs` avoids the awkwardness of fetch backends
//! reaching back into the cache module just for the address type.

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub z: u32,
    pub x: i32,
    pub y: i32,
}

impl TileKey {
    pub fn new(z: u32, x: i32, y: i32) -> Self {
        Self { z, x, y }
    }

    /// The tile `depth` zooms coarser that holds this one. Rounds down,
    /// so a tile west of the antimeridian or above the top row has one
    /// too; `depth` at most `z`.
    pub fn ancestor(&self, depth: u32) -> Self {
        Self::new(self.z - depth, self.x >> depth, self.y >> depth)
    }

    /// Where this tile lies inside its [`ancestor`](Self::ancestor)
    /// `depth` zooms up, in tiles of its own zoom from that one's top left.
    pub fn offset_in_ancestor(&self, depth: u32) -> (u32, u32) {
        let mask = (1 << depth) - 1;
        ((self.x & mask) as u32, (self.y & mask) as u32)
    }
}

impl std::fmt::Display for TileKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.z, self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ancestor_rounds_down_on_both_sides_of_zero() {
        for depth in 0..=8u32 {
            let s = 1i32 << depth;
            for x in [
                -1000, -257, -256, -255, -3, -2, -1, 0, 1, 2, 3, 255, 256, 257, 1000,
            ] {
                let k = TileKey::new(8, x, -x);
                let up = k.ancestor(depth);
                assert_eq!(
                    up,
                    TileKey::new(8 - depth, x.div_euclid(s), (-x).div_euclid(s))
                );
                let (ox, oy) = k.offset_in_ancestor(depth);
                assert_eq!(
                    (ox as i32, oy as i32),
                    (x.rem_euclid(s), (-x).rem_euclid(s))
                );
                assert_eq!(up.x * s + ox as i32, x);
            }
        }
        for depth in [1, 15, 30] {
            let k = TileKey::new(30, i32::MIN, i32::MAX);
            assert_eq!(
                k.ancestor(depth),
                TileKey::new(
                    30 - depth,
                    i32::MIN.div_euclid(1 << depth),
                    i32::MAX.div_euclid(1 << depth)
                )
            );
        }
    }

    #[test]
    fn display_uses_zxy_form() {
        assert_eq!(TileKey::new(5, 17, 10).to_string(), "5/17/10");
    }
}
