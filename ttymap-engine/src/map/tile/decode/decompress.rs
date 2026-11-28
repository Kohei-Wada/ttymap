//! gzip detection + transparent decompression for tile bodies.
//! Some tile servers (and `mapscii.me` historically) gzip their MVT
//! payloads without setting `Content-Encoding`, so we sniff the magic
//! bytes ourselves rather than relying on the HTTP layer.

use std::io::Read;

/// `None` when the body is gzip but doesn't inflate cleanly (corrupt
/// or truncated). `read_to_end` writes whatever bytes the decoder
/// emits before failing, and prost can sometimes parse that prefix as
/// a valid partial `Tile`, so the partial output is dropped.
pub(super) fn maybe_decompress(buffer: &[u8]) -> Option<Vec<u8>> {
    if buffer.len() >= 2 && buffer[0] == 0x1f && buffer[1] == 0x8b {
        let mut decoder = flate2::read::GzDecoder::new(buffer);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).ok().map(|_| out)
    } else {
        Some(buffer.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    #[test]
    fn passes_through_uncompressed_bytes_unchanged() {
        let data = b"not gzipped data";
        assert_eq!(maybe_decompress(data), Some(data.to_vec()));
    }

    #[test]
    fn decompresses_gzipped_bytes() {
        let original = b"hello, world".repeat(8);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&original).unwrap();
        let gzipped = encoder.finish().unwrap();
        // Sniff guard
        assert_eq!(&gzipped[..2], &[0x1f, 0x8b]);
        assert_eq!(maybe_decompress(&gzipped), Some(original));
    }

    #[test]
    fn empty_input_passes_through() {
        assert_eq!(maybe_decompress(&[]), Some(Vec::new()));
    }

    /// Buffer that *starts* with the gzip magic bytes but is otherwise
    /// not a valid stream. `GzDecoder` errors mid-read; the function
    /// must drop whatever partial bytes the decoder emitted rather
    /// than leaking them to the protobuf parser (which can sometimes
    /// parse a truncated prefix as a valid empty / partial `Tile`).
    #[test]
    fn corrupt_gzip_yields_none_not_partial_data() {
        assert_eq!(maybe_decompress(&[0x1f, 0x8b, 0xff, 0xff, 0xff]), None);
    }

    /// Truncated mid-deflate-block: the gzip header parses, GzDecoder
    /// emits some uncompressed prefix, then errors. Without the fix
    /// the partial prefix would leak to the caller.
    #[test]
    fn truncated_gzip_yields_none_not_partial_data() {
        // Build a real gzip stream and chop off the trailing CRC + size
        // footer (last 8 bytes) — the body is still being inflated when
        // the truncation hits.
        let original = b"hello world ".repeat(64);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&original).unwrap();
        let full = encoder.finish().unwrap();
        let truncated = &full[..full.len() - 8];
        assert_eq!(&truncated[..2], &[0x1f, 0x8b]);
        assert_eq!(maybe_decompress(truncated), None);
    }
}
