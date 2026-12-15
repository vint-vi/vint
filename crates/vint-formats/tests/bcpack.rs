//! Synthetic streams against the public decoder. Keep fixtures separate
//! from the source bytes used to identify the DirectStorage store.

use vint_formats::bcpack::{Tables, decode};

/// Shape 15 gives symbol zero frequency 65536 - 2^(width + 1), with slot
/// zero reserved. Invert that symbol from the terminal state. For these
/// short streams each lane fits in four bytes with no renormalisation.
fn zero_records(widths: &[u8], symbols: usize) -> Vec<u8> {
    let mut stream = Vec::new();
    for group in widths.chunks(8) {
        let states: Vec<_> = group
            .iter()
            .map(|&width| {
                let freq = 65536u32 - (2 << width);
                let state = (0..symbols).fold(1 << 24, |x, _| (x / freq) << 16 | (x % freq + 1));
                state.to_be_bytes()
            })
            .collect();
        stream.extend(std::iter::repeat_n(15, group.len()));
        stream.extend(std::iter::repeat_n(3, group.len()));
        for byte in 0..4 {
            stream.extend(states.iter().map(|state| state[byte]));
        }
    }
    stream
}

#[test]
fn every_supported_format_matches_its_pinned_block_across_a_strip_boundary() {
    let tables = Tables::builtin().unwrap();
    // The expected blocks are little-endian integers, one or two symbols
    // per lane for eight- or sixteen-byte blocks respectively.
    let cases: &[(u8, &[u8], u128)] = &[
        (
            1,
            &[7, 7, 4, 5, 4, 4, 5, 4, 7, 7, 7, 7],
            0xaaaa_aaaa_0000_0000,
        ),
        (
            3,
            &[3, 3, 7, 5, 5, 5, 5, 4, 5, 4, 7, 7],
            0x5555_5555_0000_0000_0000_0000_0000_8080,
        ),
        (
            4,
            &[7, 7, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5],
            0x2492_4924_9249_8080,
        ),
        (
            5,
            &[3, 3, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5],
            0x8080_0000_0000_0000_8080,
        ),
        (
            6,
            &[3, 3, 7, 7, 7, 4, 4, 4, 5, 5, 5, 7, 7, 7, 7, 4],
            0x2492_4924_9240_0820_0802_0184_0100_401c,
        ),
        (7, &[3, 3, 7, 7, 7, 7, 7, 6, 6, 4, 5, 7, 7, 7, 7, 4], 0x3f80),
    ];
    for &(bc, widths, block) in cases {
        let size = if matches!(bc, 1 | 4) { 8 } else { 16 };
        let mut stream = zero_records(widths, 257 * size / 8);
        let mut out = vec![0xff; 257 * size];
        decode(bc, &stream, &mut out, &tables).unwrap();
        assert!(
            out.chunks_exact(size)
                .all(|b| b == &block.to_le_bytes()[..size]),
            "BC{bc}"
        );
        assert!(decode(bc, &stream[..stream.len() - 1], &mut out, &tables).is_err());
        stream.extend([0; 8]);
        decode(bc, &stream, &mut out, &tables).unwrap();
        stream.push(1);
        assert!(decode(bc, &stream, &mut out, &tables).is_err());
    }
}
