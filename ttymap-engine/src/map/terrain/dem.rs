//! Mapterhorn terrain tiles: Terrarium encoding in lossless WebP,
//! `height = R·256 + G + B/256 − 32768` metres.
//! <https://mapterhorn.com/data-access>

/// Pixels across a DEM tile.
pub const TILE: usize = 512;
/// Pixels across an AWS Terrain Tile, which saved areas and caches of
/// older ttymaps hold as PNG.
pub const OLD_TILE: usize = 256;

/// One decoded DEM tile: `TILE`² heights in metres, row-major from the
/// north-west corner.
pub struct DemTile {
    pub heights: Vec<f32>,
}

pub fn height(r: u8, g: u8, b: u8) -> f32 {
    f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0 - 32768.0
}

fn heights(buf: &[u8], channels: usize) -> Vec<f32> {
    buf.chunks_exact(channels)
        .map(|p| height(p[0], p[1], p[2]))
        .collect()
}

pub fn decode(bytes: &[u8]) -> Result<DemTile, String> {
    let mut decoder =
        image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w as usize != TILE || h as usize != TILE {
        return Err(format!("unexpected size {w}x{h}"));
    }
    let size = decoder.output_buffer_size().ok_or("image too large")?;
    let mut buf = vec![0; size];
    decoder.read_image(&mut buf).map_err(|e| e.to_string())?;
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    Ok(DemTile {
        heights: heights(&buf, channels),
    })
}

/// An AWS Terrain Tile: `OLD_TILE`² heights.
pub fn decode_old(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader.output_buffer_size().ok_or("image too large")?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    if info.width as usize != OLD_TILE || info.height as usize != OLD_TILE {
        return Err(format!("unexpected size {}x{}", info.width, info.height));
    }
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        other => return Err(format!("unexpected color type {other:?}")),
    };
    Ok(heights(&buf[..info.buffer_size()], channels))
}

/// A tile put together from the four old tiles one zoom finer that
/// cover it, `[nw, ne, sw, se]`.
pub fn from_old(quarters: [Vec<f32>; 4]) -> DemTile {
    let mut heights = vec![0.0; TILE * TILE];
    for (q, part) in quarters.iter().enumerate() {
        let (ox, oy) = ((q % 2) * OLD_TILE, (q / 2) * OLD_TILE);
        for row in 0..OLD_TILE {
            heights[(oy + row) * TILE + ox..][..OLD_TILE]
                .copy_from_slice(&part[row * OLD_TILE..][..OLD_TILE]);
        }
    }
    DemTile { heights }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn png(width: u32, color: png::ColorType, pixel: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, width, width);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("header");
        w.write_image_data(&pixel.repeat((width * width) as usize))
            .expect("data");
        w.finish().expect("finish");
        out
    }

    /// A lossless WebP `width` pixels square of one RGB pixel.
    pub(crate) fn webp(width: u32, pixel: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out)
            .encode(
                &pixel.repeat((width * width) as usize),
                width,
                width,
                image_webp::ColorType::Rgb8,
            )
            .expect("encodes");
        out
    }

    #[test]
    fn terrarium_formula() {
        assert_eq!(height(128, 0, 0), 0.0);
        // Mount Fuji's summit as the tile at z10 stores it.
        assert_eq!(height(142, 192, 128), 3776.5);
        assert_eq!(height(127, 255, 0), -1.0);
    }

    #[test]
    fn decodes_a_tile() {
        let tile = decode(&webp(TILE as u32, [142, 192, 128])).expect("decodes");
        assert_eq!(tile.heights.len(), TILE * TILE);
        assert!(tile.heights.iter().all(|&h| h == 3776.5));
    }

    #[test]
    fn rejects_other_sizes_and_garbage() {
        assert!(decode(&webp(256, [128, 0, 0])).is_err());
        assert!(decode(&png(TILE as u32, png::ColorType::Rgb, &[128, 0, 0])).is_err());
        assert!(decode(b"not a webp").is_err());
    }

    #[test]
    fn decodes_old_rgb_and_rgba_tiles() {
        for (color, pixel) in [
            (png::ColorType::Rgb, &[142, 192, 128][..]),
            (png::ColorType::Rgba, &[142, 192, 128, 255][..]),
        ] {
            let h = decode_old(&png(OLD_TILE as u32, color, pixel)).expect("decodes");
            assert_eq!(h.len(), OLD_TILE * OLD_TILE);
            assert!(h.iter().all(|&h| h == 3776.5));
        }
        assert!(decode_old(&webp(OLD_TILE as u32, [128, 0, 0])).is_err());
    }

    #[test]
    fn four_old_tiles_make_one() {
        let q = |v: f32| vec![v; OLD_TILE * OLD_TILE];
        let t = from_old([q(1.0), q(2.0), q(3.0), q(4.0)]);
        let at = |x: usize, y: usize| t.heights[y * TILE + x];
        assert_eq!(at(0, 0), 1.0);
        assert_eq!(at(OLD_TILE, 0), 2.0);
        assert_eq!(at(OLD_TILE - 1, OLD_TILE), 3.0);
        assert_eq!(at(TILE - 1, TILE - 1), 4.0);
    }
}
