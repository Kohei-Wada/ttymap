//! Decode a fixed MVT protobuf tile. Covers the whole decode pipeline:
//! gzip decompression, protobuf parsing, tag interning, geometry decode,
//! and R-tree bulk-load.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};

use ttymap_engine::map::tile::decode;

/// Sample tile fetched once from OpenFreeMap (OpenMapTiles schema, z14
/// 14552/6451 around Tokyo Station). About 420 KB gzipped, ~750 KB
/// raw. Map data © OpenStreetMap contributors.
const SAMPLE: &[u8] = include_bytes!("fixtures/z14.pbf");

fn bench_decode_tile(c: &mut Criterion) {
    c.bench_function("decode_tile", |b| {
        b.iter(|| decode::decode(black_box(SAMPLE)))
    });
}

criterion_group!(benches, bench_decode_tile);
criterion_main!(benches);
