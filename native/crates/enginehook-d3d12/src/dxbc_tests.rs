use super::*;

const HASH: FourCC = FourCC(*b"HASH");

#[test]
fn round_trips_parts() {
    let bytes = build(&[(FourCC::SFI0, &[1, 2, 3, 4]), (HASH, &[9; 20])]);
    let c = Container::parse(&bytes).unwrap();
    assert_eq!(c.parts.len(), 2);
    assert_eq!(c.part(FourCC::SFI0).unwrap().data, &[1, 2, 3, 4]);
    assert_eq!(c.part(HASH).unwrap().data.len(), 20);
    assert!(c.part(FourCC::DXIL).is_none());
    // What follows the container is not its own.
    assert_eq!(Container::parse(&[&bytes[..], b"more"].concat()).unwrap().parts.len(), 2);
}

#[test]
fn a_part_over_the_header_or_the_table_is_refused() {
    let bytes = build(&[(FourCC::SFI0, &[1, 2, 3, 4]), (HASH, &[9; 20])]);
    for at in 0..40u32 {
        let mut bad = bytes.clone();
        bad[0x20..0x24].copy_from_slice(&at.to_le_bytes());
        assert!(Container::parse(&bad).is_none(), "offset {at}");
    }
    let mut bad = bytes.clone();
    bad[0x18..0x1c].copy_from_slice(&36u32.to_le_bytes());
    assert!(Container::parse(&bad).is_none());
}

#[test]
fn broken_sizes_are_refused_without_a_panic() {
    let bytes = build(&[(FourCC::SFI0, &[0; 8])]);
    assert!(Container::parse(b"nope").is_none());
    for value in [u32::MAX, u32::MAX - 3] {
        for at in [0x18, 0x1c, 0x20, 40] {
            let mut bad = bytes.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(Container::parse(&bad).is_none(), "{at:#x}");
        }
    }
    for len in 0..bytes.len() {
        assert!(Container::parse(&bytes[..len]).is_none());
    }
}

/// An output signature of `(index, system value, row)`.
fn signed(elements: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut part: Vec<u8> = [elements.len() as u32, 8].iter().flat_map(|w| w.to_le_bytes()).collect();
    for &(index, value, row) in elements {
        part.extend([0, 0, index, value, 3, row, 0xF, 0].iter().flat_map(|w| w.to_le_bytes()));
    }
    build(&[(FourCC::OSG1, &part)])
}

#[test]
fn the_position_is_found_by_its_system_value() {
    assert_eq!(output_position_row(&signed(&[(0, 0, 0), (1, 0, 1), (0, 1, 2)])), Some(2));
    assert_eq!(output_position_row(&signed(&[(0, 0, 0)])), None);
    assert_eq!(output_position_row(&signed(&[(0, 1, u32::MAX)])), None, "no register");
    assert_eq!(output_position_row(&build(&[(FourCC::SFI0, &[0; 8])])), None);
}

/// The empty message after the skipped head: its digest is no plain MD5, the
/// length is written on both sides of the padding.
#[test]
fn a_digest_follows_the_content() {
    let mut a = build(&[(FourCC::SFI0, &[0; 8])]);
    let mut b = build(&[(FourCC::SFI0, &[1; 8])]);
    resign(&mut a);
    resign(&mut b);
    assert_ne!(a[4..20], b[4..20]);
    let first = a.clone();
    resign(&mut a);
    assert_eq!(a, first, "the digest is not part of what it is made of");
}
