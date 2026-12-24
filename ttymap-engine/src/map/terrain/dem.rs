//! AWS Terrain Tiles, Terrarium PNG encoding:
//! `height = R·256 + G + B/256 − 32768` metres.
//! <https://github.com/tilezen/joerd/blob/master/docs/formats.md>

/// Pixels across a DEM tile.
pub const TILE: usize = 256;

/// One decoded DEM tile: `TILE`² heights in metres, row-major from the
/// north-west corner.
pub struct DemTile {
    pub heights: Vec<f32>,
}

pub fn height(r: u8, g: u8, b: u8) -> f32 {
    f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0 - 32768.0
}

pub fn decode(bytes: &[u8]) -> Result<DemTile, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader.output_buffer_size().ok_or("image too large")?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    if info.width as usize != TILE || info.height as usize != TILE {
        return Err(format!("unexpected size {}x{}", info.width, info.height));
    }
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        other => return Err(format!("unexpected color type {other:?}")),
    };
    let heights = buf[..info.buffer_size()]
        .chunks_exact(channels)
        .map(|p| height(p[0], p[1], p[2]))
        .collect();
    Ok(DemTile { heights })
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

    #[test]
    fn terrarium_formula() {
        assert_eq!(height(128, 0, 0), 0.0);
        // Mount Fuji's summit as the tile at z10 stores it.
        assert_eq!(height(142, 192, 128), 3776.5);
        assert_eq!(height(127, 255, 0), -1.0);
    }

    #[test]
    fn decodes_rgb_and_rgba_tiles() {
        for (color, pixel) in [
            (png::ColorType::Rgb, &[142, 192, 128][..]),
            (png::ColorType::Rgba, &[142, 192, 128, 255][..]),
        ] {
            let tile = decode(&png(TILE as u32, color, pixel)).expect("decodes");
            assert_eq!(tile.heights.len(), TILE * TILE);
            assert!(tile.heights.iter().all(|&h| h == 3776.5));
        }
    }

    #[test]
    fn rejects_other_sizes_and_garbage() {
        assert!(decode(&png(16, png::ColorType::Rgb, &[128, 0, 0])).is_err());
        assert!(decode(b"not a png").is_err());
    }
}
