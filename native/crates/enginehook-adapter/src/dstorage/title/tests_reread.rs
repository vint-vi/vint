//! Tests of the repeated-decode counter's identity.

use super::*;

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
