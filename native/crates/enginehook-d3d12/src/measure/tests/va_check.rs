//! The range table of `va_check`: device-free.

use super::{Place, Table, first_dead_instance};
use std::sync::PoisonError;

#[test]
fn an_address_is_live_only_inside_a_booked_range() {
    let mut table = Table::new();
    table.add(0xA, 0x1000, 0x100, 0);
    table.add(0xB, 0x4000, 0x40, 0);
    assert_eq!(table.place(0x1000), Place::Live { start: 0x1000, end: 0x1100 });
    assert_eq!(table.place(0x10ff), Place::Live { start: 0x1000, end: 0x1100 });
    assert_eq!(table.place(0x403f), Place::Live { start: 0x4000, end: 0x4040 });
    // One past the end, the gap between two ranges, below the first.
    assert_eq!(table.place(0x1100), Place::Unknown);
    assert_eq!(table.place(0x3fff), Place::Unknown);
    assert_eq!(table.place(0xfff), Place::Unknown);
    assert!(table.holds(0xA) && table.holds(0xB) && !table.holds(0xC));
}

#[test]
fn a_destroyed_range_is_named_as_destroyed_not_live() {
    let mut table = Table::new();
    table.add(0xA, 0x1000, 0x100, 0);
    assert!(table.remove(0xA));
    assert!(!table.holds(0xA));
    match table.place(0x1080) {
        Place::Freed { start: 0x1000, end: 0x1100, resource: 0xA, .. } => {}
        other => panic!("expected the destroyed range, got {other:?}"),
    }
    assert!(matches!(table.freed_resource(0xA), Some((0x1000, 0x1100, _))));
    assert_eq!(table.freed_resource(0xB), None);
    // Removing an unknown resource changes nothing.
    assert!(!table.remove(0xA));
}

#[test]
fn an_address_given_out_again_is_live() {
    let mut table = Table::new();
    table.add(0xA, 0x1000, 0x100, 0);
    assert!(table.remove(0xA));
    table.add(0xB, 0x1000, 0x80, 0);
    assert_eq!(table.place(0x1040), Place::Live { start: 0x1000, end: 0x1080 });
    // The tail only the destroyed resource covered stays destroyed.
    assert!(matches!(table.place(0x10c0), Place::Freed { resource: 0xA, .. }));
}

/// The block's addresses are live; only the tail past it stays destroyed, and
/// the block's own drop is a destroy of its own.
#[test]
fn a_host_block_at_a_destroyed_buffers_address_is_live() {
    let mut table = Table::new();
    table.add(0xA, 0x5_6120_0000, 0x48_6750, 0);
    assert!(table.remove(0xA));
    assert!(matches!(table.place(0x5_6120_0000), Place::Freed { resource: 0xA, .. }));
    table.add(0xB, 0x5_6120_0000, 0x40_0000, 0);
    assert_eq!(table.place(0x5_6120_0000), Place::Live { start: 0x5_6120_0000, end: 0x5_6160_0000 });
    assert!(matches!(table.place(0x5_6160_0000), Place::Freed { resource: 0xA, .. }));
    assert!(table.remove(0xB));
    assert!(matches!(table.place(0x5_6120_0000), Place::Freed { resource: 0xB, .. }));
}

#[test]
fn a_shared_resource_stays_live_until_its_last_host_is_destroyed() {
    let mut table = Table::new();
    table.add(0xA, 0x1000, 0x100, 0);
    table.add(0xA, 0x1000, 0x100, 0);
    assert!(!table.remove(0xA));
    assert_eq!(table.place(0x1000), Place::Live { start: 0x1000, end: 0x1100 });
    assert!(table.remove(0xA));
    assert!(matches!(table.place(0x1000), Place::Freed { .. }));
}

#[test]
fn a_range_is_readable_only_whole_and_only_with_a_cpu_pointer() {
    let mut table = Table::new();
    table.add(0xA, 0x1000, 0x100, 0x7000);
    table.add(0xB, 0x4000, 0x40, 0);
    assert_eq!(table.readable(0x1040, 0xc0), Some(0x7040));
    assert_eq!(table.readable(0x1040, 0xc1), None);
    assert_eq!(table.readable(0x4000, 0x40), None);
    assert_eq!(table.readable(0x2000, 1), None);
}

#[test]
fn the_first_instance_with_a_dead_bottom_level_address_is_named() {
    let mut descs = vec![0u8; 64 * 4];
    let mut put = |index: usize, address: u64| {
        descs[index * 64 + 56..index * 64 + 64].copy_from_slice(&address.to_le_bytes());
    };
    put(0, 0x1000);
    // Instance 1 keeps a null address: an instance the title left empty.
    put(2, 0x28af_7276_000);
    put(3, 0x9000);
    let live = |address: u64| address == 0x1000;
    assert_eq!(first_dead_instance(&descs, live), Some((2, 0x28af_7276_000)));
    assert_eq!(first_dead_instance(&descs[..128], live), None);
}

/// A host buffer outside the book that hands no address to the title (an
/// upload staging segment, a placed CPU side, a readback) gets the address of
/// a destroyed booked buffer: the address stays a miss, in the destroyed
/// buffer, and the report names the host buffer that holds it now.
#[test]
fn a_named_host_buffer_at_a_destroyed_buffers_address_is_named_not_live() {
    let mut table = Table::new();
    table.add(0xA, 0x5_6120_0000, 0x48_6750, 0);
    assert!(table.remove(0xA));
    table.name(0xB, 0x5_6120_0000, 0x100_0000, "upload-stage");
    assert!(matches!(table.place(0x5_6120_0040), Place::Freed { resource: 0xA, .. }));
    assert!(!table.holds(0xB));
    assert_eq!(table.named_at(0x5_6120_0040), Some((0x5_6120_0000, 0x5_6220_0000, "upload-stage")));
    // Past the destroyed buffer, still inside the host one: no booked range.
    assert_eq!(table.place(0x5_6200_0000), Place::Unknown);
    assert_eq!(table.named_at(0x5_6200_0000).map(|n| n.2), Some("upload-stage"));
    assert_eq!(table.named_at(0x5_6220_0000), None);
    table.unname(0xB);
    assert_eq!(table.named_at(0x5_6120_0040), None);
    assert!(matches!(table.place(0x5_6120_0040), Place::Freed { resource: 0xA, .. }));
}

/// A booked placed buffer is named at its placement and live from its
/// booking: live wins, and its destroy leaves the name until the range is
/// returned.
#[test]
fn a_booked_buffer_is_live_over_its_own_name() {
    let mut table = Table::new();
    table.name(0xA, 0x1000, 0x100, "placed-default");
    table.add(0xA, 0x1000, 0x100, 0);
    assert_eq!(table.place(0x1080), Place::Live { start: 0x1000, end: 0x1100 });
    assert!(table.remove(0xA));
    assert!(matches!(table.place(0x1080), Place::Freed { resource: 0xA, .. }));
    assert_eq!(table.named_at(0x1080).map(|n| n.2), Some("placed-default"));
    table.unname(0xA);
    assert_eq!(table.named_at(0x1080), None);
}

/// An owner that dropped its buffer without a word: the driver gives the
/// address, or the object pointer, out again and the new name replaces it.
#[test]
fn a_name_is_replaced_by_the_next_buffer_at_its_address_or_pointer() {
    let mut table = Table::new();
    table.name(0xA, 0x1000, 0x100, "present-probe-readback");
    table.name(0xB, 0x1000, 0x40, "texture-plane");
    assert_eq!(table.named_at(0x1000), Some((0x1000, 0x1040, "texture-plane")));
    assert_eq!(table.named_at(0x1040), None);
    // The replaced owner's late drop removes nothing of the new one.
    table.unname(0xA);
    assert_eq!(table.named_at(0x1000).map(|n| n.2), Some("texture-plane"));
    // The same pointer at another address: the old range goes.
    table.name(0xB, 0x8000, 0x40, "upload-stage");
    assert_eq!(table.named_at(0x1000), None);
    assert_eq!(table.named_at(0x8000).map(|n| n.2), Some("upload-stage"));
}

#[test]
fn the_report_says_which_host_buffer_holds_the_address_now() {
    let text = super::now_inside(0x1000, 0x2000, "upload-stage");
    assert!(text.starts_with(" now_inside=host-upload-stage range=0x1000..0x2000"), "{text}");
}

/// Addresses no other test's buffer has.
const FAR: u64 = 0x6000_0000_0000;

#[test]
fn a_remembered_range_is_not_trusted_after_it_left() {
    let put = |at: usize, start, len| super::TABLE.write().unwrap_or_else(PoisonError::into_inner).add(at, start, len, 0);
    let (a, b) = (FAR, FAR + 0x4000_0000);
    put(0xA1, a, 0x90_0000);
    put(0xB1, b, 0x1000);
    // Three regions of 4 MiB, each asked for twice.
    for address in [a, a, a + 0x40_0000, a + 0x40_0000, a + 0x8f_ffff, a + 0x8f_ffff, b] {
        assert!(super::is_live(address), "{address:#x}");
    }
    assert!(!super::is_live(a + 0x90_0000) && !super::is_live(a | 1 << 45 | 1 << 37));
    assert!(super::TABLE.write().unwrap_or_else(PoisonError::into_inner).remove(0xA1));
    super::note_removed(a, a + 0x90_0000);
    for address in [a, a + 0x40_0000, a + 0x8f_ffff] {
        assert!(!super::is_live(address), "{address:#x}");
    }
    assert!(super::is_live(b));
    assert!(super::TABLE.write().unwrap_or_else(PoisonError::into_inner).remove(0xB1));
    super::note_removed(b, b + 0x1000);
}

/// What one checked bind costs: 6,000 live ranges, a thread going round 40 of
/// them (a list's buffers), then round all of them (every look in the table).
#[test]
#[ignore = "a measurement: run alone, optimised"]
fn the_cost_of_one_checked_address() {
    const RANGES: u64 = 6_000;
    let start = |i: u64| FAR + 0x1_0000_0000 + i * 0x2_0000;
    for i in 0..RANGES {
        super::TABLE.write().unwrap_or_else(PoisonError::into_inner).add(0x100_0000 + i as usize, start(i), 0x1_8000, 0);
    }
    for (what, round) in [("40 ranges", 40), ("all ranges", RANGES)] {
        const CALLS: u64 = 4_000_000;
        let began = std::time::Instant::now();
        let live = (0..CALLS).filter(|i| super::is_live(std::hint::black_box(start(i * 7 % round) + 64))).count();
        let each = began.elapsed().as_nanos() as f64 / CALLS as f64;
        println!("{what}: {each:.1} ns a call");
        assert_eq!(live as u64, CALLS);
    }
}
