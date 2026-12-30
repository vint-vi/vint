//! VINT, 2026-12-30. Tests of demand and repeated-decode identities.

use super::*;

#[cfg(feature = "telemetry")]
#[test]
fn demand_preserves_ranges_codecs_and_residency_without_gpu_addresses() {
    let mut source = read(1 << 38, 4096, Codec::ZlibBcpack { bc: 7 });
    source.destination = std::ptr::dangling_mut();
    let archive = 0xfedc_ba98_7654_3210;
    let event = Class::Texture.demand(archive, &source, true);
    assert_eq!(event.encode(29), [0x2701_030f, 29, archive, 1 << 38, (8192 << 32) | 4096, 0]);
    source.codec = Codec::Bcpack { bc: 1 };
    let miss = Class::Texture.demand(archive, &source, false);
    assert_eq!((miss.extra, miss.to), (0x11, 0));
    source.codec = Codec::Zlib;
    let geometry = Class::Geometry.demand(archive, &source, false);
    assert_eq!((geometry.from, geometry.to, geometry.extra, geometry.d), (2, 0, 1, 0));
}

#[cfg(feature = "telemetry")]
#[test]
fn cpu_demand_keeps_the_original_key_and_joins_the_stored_read_by_destination() {
    let mut source = read(123, 17, Codec::Zlib);
    source.destination = std::ptr::dangling_mut();
    let packed = Read { codec: Codec::Lz4, offset: 42, source_size: 21, ..source };
    let event = Class::Processor.demand(8, &source, false);
    assert_eq!((event.who, event.what, event.a, event.b), (8, 123, 17, 34));
    assert_eq!((event.from, event.to, event.extra, event.d), (1, 0, 1, packed.destination as u64));
    assert_ne!(Class::OtherCpu.demand(8, &source, false).from, event.from);
}

fn read(offset: u64, size: u32, codec: Codec) -> Read {
    Read { codec, offset, source_size: size, destination: std::ptr::null_mut(), destination_size: size * 2 }
}

#[test]
fn a_read_is_named_by_archive_offset_sizes_and_codec() {
    let a = identity(7, &read(0x1000, 100, Codec::Zlib));
    assert_eq!(a, identity(7, &read(0x1000, 100, Codec::Zlib)));
    for other in [
        identity(8, &read(0x1000, 100, Codec::Zlib)),
        identity(7, &read(0x2000, 100, Codec::Zlib)),
        identity(7, &read(0x1000, 101, Codec::Zlib)),
        identity(7, &read(0x1000, 100, Codec::ZlibBcpack { bc: 7 })),
    ] {
        assert_ne!(other, a);
    }
}
