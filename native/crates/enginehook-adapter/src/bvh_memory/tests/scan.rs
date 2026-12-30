//! The search of an instance list for freed structures ([`Scan`]) against the
//! plain lookup in the ordered map it stands for.

use std::collections::BTreeMap;

use super::{PIECE_SHIFT, PIECES, Scan};

fn plain(held: &BTreeMap<u64, u64>, asked: &[u64]) -> Vec<bool> {
    let mut named = vec![false; held.len()];
    for &address in asked {
        if let Some((&start, &size)) = held.range(..=address).next_back()
            && address - start < size
        {
            named[held.range(..start).count()] = true;
        }
    }
    named
}

fn agrees(scan: &mut Scan, held: &BTreeMap<u64, u64>, asked: &[u64]) {
    scan.clear();
    held.iter().for_each(|(&start, &size)| scan.hold(start, size));
    // One address at a time first: a wrong answer shows by itself.
    for &address in asked {
        scan.name(address);
        assert_eq!(scan.named, plain(held, &[address]), "{address:#x}");
        scan.named.fill(false);
    }
    asked.iter().for_each(|&address| scan.name(address));
    assert_eq!(scan.named, plain(held, asked));
}

#[test]
fn a_range_is_named_from_its_first_byte_to_its_last_across_pieces() {
    let piece = 1u64 << PIECE_SHIFT;
    let turn = piece * PIECES as u64;
    let base = 0x2_3456_0000u64;
    // A small one inside a piece, its neighbour in the same piece, one over
    // several pieces that starts in the middle of one.
    let held = BTreeMap::from([(base + 0x100, 0x200), (base + 0x300, 0x100), (base + piece + 0x8000, 3 * piece)]);
    let mut asked = vec![0, u64::MAX, base, base + turn + 0x100];
    for (&start, &size) in &held {
        asked.extend([start - 1, start, start + 1, start + size - 1, start + size, start + turn, start - turn]);
    }
    let mut scan = Scan::new();
    agrees(&mut scan, &held, &asked);
    // Nothing of an earlier search stays.
    agrees(&mut scan, &BTreeMap::new(), &asked);
}

#[test]
fn a_range_as_large_as_the_table_and_one_at_the_end_of_the_addresses_are_found() {
    let piece = 1u64 << PIECE_SHIFT;
    let turn = piece * PIECES as u64;
    for size in [turn - piece, turn, turn + 1, 3 * turn] {
        let held = BTreeMap::from([(turn + 0x100, size)]);
        agrees(&mut Scan::new(), &held, &[turn, turn + 0x100, turn + size / 2, turn + 0xFF + size, turn + 0x100 + size]);
    }
    let held = BTreeMap::from([(u64::MAX - 0xFF, 0x100)]);
    agrees(&mut Scan::new(), &held, &[0, u64::MAX - 0x100, u64::MAX - 0xFF, u64::MAX]);
}

#[test]
fn a_mixed_run_agrees_with_the_plain_lookup() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    let mut scan = Scan::new();
    for _ in 0..200 {
        let mut held = BTreeMap::new();
        let mut at = 0x1_0000_0000u64;
        for _ in 0..next(40) {
            at += 0x100 * next(0x1_0000);
            let size = 0x100 * (1 + next(0x4000));
            held.insert(at, size);
            at += size;
        }
        let asked: Vec<u64> = (0..300).map(|_| 0x1_0000_0000 + 0x100 * next((at - 0x1_0000_0000) / 0x100 + 0x1000)).collect();
        agrees(&mut scan, &held, &asked);
    }
}
