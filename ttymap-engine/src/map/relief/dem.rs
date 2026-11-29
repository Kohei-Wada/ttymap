//! GSI elevation tiles (標高タイル, PNG form).
//!
//! Each pixel packs a height in 0.01 m steps into 24 bits:
//! `x = R·2¹⁶ + G·2⁸ + B`; `x < 2²³` is `x·0.01` m, `x > 2²³` is
//! `(x − 2²⁴)·0.01` m (below sea level), and `x = 2²³`, i.e.
//! `(128, 0, 0)`, is no data. Spec:
//! <https://maps.gsi.go.jp/development/demtile.html>.

pub const TILE: usize = 256;

/// One decoded 256×256 tile; `NaN` where the source has no data.
pub struct DemTile {
    pub heights: Vec<f32>,
}

/// Height in metres of one pixel, `None` for the no-data value.
pub fn height(r: u8, g: u8, b: u8) -> Option<f32> {
    let x = (r as i32) << 16 | (g as i32) << 8 | b as i32;
    match x.cmp(&(1 << 23)) {
        std::cmp::Ordering::Less => Some(x as f32 * 0.01),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some((x - (1 << 24)) as f32 * 0.01),
    }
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
        .map(|p| height(p[0], p[1], p[2]).unwrap_or(f32::NAN))
        .collect();
    Ok(DemTile { heights })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(pixels: &[[u8; 3]], color: png::ColorType) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, TILE as u32, TILE as u32);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        let ch = if color == png::ColorType::Rgba { 4 } else { 3 };
        let mut data = vec![255; TILE * TILE * ch];
        for (i, p) in pixels.iter().enumerate() {
            data[i * ch..i * ch + 3].copy_from_slice(p);
        }
        w.write_image_data(&data).unwrap();
        drop(w);
        out
    }

    #[test]
    fn height_formula_covers_sign_and_no_data() {
        assert_eq!(height(0, 0, 0), Some(0.0));
        assert_eq!(height(0, 0x01, 0xF4), Some(5.0));
        assert_eq!(height(128, 0, 0), None);
        // 2^24 - 100 → -1.00 m.
        assert_eq!(height(0xFF, 0xFF, 0x9C), Some(-1.0));
        // Largest positive value.
        assert!((height(0x7F, 0xFF, 0xFF).unwrap() - 83886.07).abs() < 0.01);
    }

    #[test]
    fn decodes_rgb_tile_with_no_data_and_negative_heights() {
        let bytes = png(
            &[[0, 0x27, 0x10], [128, 0, 0], [0xFF, 0xFF, 0x9C]],
            png::ColorType::Rgb,
        );
        let tile = decode(&bytes).unwrap();
        assert_eq!(tile.heights.len(), TILE * TILE);
        assert_eq!(tile.heights[0], 100.0);
        assert!(tile.heights[1].is_nan());
        assert_eq!(tile.heights[2], -1.0);
    }

    #[test]
    fn decodes_rgba_tile() {
        let tile = decode(&png(&[[0, 0, 100]], png::ColorType::Rgba)).unwrap();
        assert_eq!(tile.heights[0], 1.0);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"<Error>NoSuchKey</Error>").is_err());
    }
}
