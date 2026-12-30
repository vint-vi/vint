//! Regions and the bounded memory of them (no device).

use super::*;

#[test]
fn byte_ranges_meet_only_where_they_share_a_byte() {
    let a = Region::bytes(256, 256);
    assert!(!a.meets(&Region::bytes(0, 256)));
    assert!(!a.meets(&Region::bytes(512, 16)));
    assert!(a.meets(&Region::bytes(511, 1)));
    assert!(a.meets(&Region::bytes(0, 4096)));
    assert!(a.meets(&Region::WHOLE));
}

/// Against the plain list of subresources, over every pair of runs of a
/// texture of 3 mips and 4 slices: never "apart" when they share one, and
/// exact for the runs that stay in a slice or cover whole slices.
#[test]
fn subresource_runs_meet_where_they_share_one() {
    let (mips, total) = (3u32, 12u32);
    let runs: Vec<(u32, u32)> = (0..total).flat_map(|f| (1..=total - f).map(move |c| (f, c))).collect();
    let exact = |(f, c): (u32, u32)| f / mips == (f + c - 1) / mips || (f % mips == 0 && c % mips == 0);
    for &a in &runs {
        for &b in &runs {
            let share = a.0 < b.0 + b.1 && b.0 < a.0 + a.1;
            let meets = Region::subresources(mips, a.0, a.1).meets(&Region::subresources(mips, b.0, b.1));
            assert!(meets || !share, "{a:?} {b:?}: a missed overlap");
            if exact(a) && exact(b) {
                assert_eq!(meets, share, "{a:?} {b:?}");
            }
        }
    }
}

#[test]
fn a_mip_range_of_every_slice_meets_only_its_mips() {
    let low = Region::mips(2, 3, 6);
    assert!(!low.meets(&Region::subresources(5, 5 * 3 + 1, 1)), "mip 1 of slice 3");
    assert!(low.meets(&Region::subresources(5, 5 * 3 + 2, 1)), "mip 2 of slice 3");
}

#[test]
fn a_chain_written_mip_by_mip_is_one_region() {
    let mut touched = Touched::default();
    for mip in 0..16 {
        let region = Region::subresources(16, mip, 1);
        assert_eq!(touched.after(&region, false), After::Nothing, "mip {mip}");
        touched.add(region, false, 3, 0);
    }
    assert_eq!(touched.iter().count(), 1);
    assert_eq!(touched.after(&Region::subresources(16, 9, 1), false), After::Conflict(3));
}

#[test]
fn two_reads_need_no_order_and_a_write_over_either_does() {
    let mut touched = Touched::default();
    touched.add(Region::bytes(0, 64), true, 3, 0);
    assert_eq!(touched.after(&Region::bytes(0, 64), true), After::Nothing);
    touched.add(Region::bytes(0, 64), true, 5, 0);
    assert_eq!(touched.after(&Region::bytes(32, 64), false), After::Conflict(5));
    assert_eq!(touched.after(&Region::bytes(64, 64), false), After::Nothing);
    // A write beside the read is not joined with it.
    touched.add(Region::bytes(64, 64), false, 6, 0);
    assert_eq!(touched.after(&Region::bytes(0, 32), true), After::Nothing);
    assert_eq!(touched.after(&Region::bytes(64, 1), true), After::Conflict(6));
}

#[test]
fn a_region_too_many_runs_after_all_and_starts_again() {
    let mut touched = Touched::default();
    for i in 0..REGIONS as u64 {
        touched.add(Region::bytes(i * 1000, 10), false, 7 + i, 0);
    }
    let more = Region::bytes(50_000, 10);
    let newest = 7 + REGIONS as u64 - 1;
    assert_eq!(touched.after(&more, false), After::Full(newest));
    // A neighbour still fits; an overlap is told from a lack of room.
    assert_eq!(touched.after(&Region::bytes(10, 10), false), After::Nothing);
    assert_eq!(touched.after(&Region::bytes(5, 1), false), After::Conflict(7));
    touched.add(more, false, 20, newest);
    assert_eq!(touched.iter().count(), 1, "everything before the cut is forgotten");
    assert_eq!(touched.after(&Region::bytes(0, 10), false), After::Nothing);
    assert_eq!(touched.after(&more, false), After::Conflict(20));
}

#[test]
fn a_cut_forgets_only_what_lies_before_it() {
    let mut touched = Touched::default();
    touched.add(Region::bytes(0, 10), false, 3, 0);
    touched.add(Region::bytes(100, 10), false, 8, 0);
    touched.add(Region::bytes(0, 10), false, 9, 3);
    assert_eq!(touched.after(&Region::bytes(100, 10), false), After::Conflict(8));
    assert_eq!(touched.after(&Region::bytes(0, 10), false), After::Conflict(9));
}
