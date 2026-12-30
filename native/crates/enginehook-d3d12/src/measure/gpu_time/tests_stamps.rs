use super::*;

#[test]
fn a_part_has_an_open_and_a_close_query_on_the_ring() {
    assert_eq!((open_query(1), close_query(1)), (2, 3));
    assert_eq!((open_query(RING), close_query(RING)), (0, 1));
    assert_eq!(close_query(RING - 1), (2 * RING - 1) as u32);
}

#[test]
fn part_ranges_wrap_and_cap_at_the_ring() {
    assert_eq!(part_ranges(3, 5), [Some((6, 6)), None]);
    assert_eq!(part_ranges(5, 3), [Some((6, 6)), None]);
    assert_eq!(part_ranges(RING - 1, RING + 1), [Some(((2 * (RING - 1)) as u32, 2)), Some((0, 4))]);
    assert_eq!(part_ranges(10, 10 + RING), [Some((0, (2 * RING) as u32)), None]);
    // Every query of a covered part is inside one of the ranges.
    for (lo, hi) in [(1, 7), (RING - 3, RING + 2), (2 * RING + 5, 2 * RING + 5)] {
        let ranges = part_ranges(lo, hi);
        for id in lo..=hi {
            for q in [open_query(id), close_query(id)] {
                assert!(ranges.iter().flatten().any(|&(first, n)| q >= first && q < first + n), "{id} {q}");
            }
        }
    }
}

#[test]
fn adjacent_blocks_resolve_as_one_run_ending_at_the_last_used_value() {
    let mut out = Vec::new();
    block_runs(&[(4, 510), (5, 508), (6, 2), (9, 5), (10, 0), (11, 1)], 512, 4, &mut out);
    assert_eq!(out, vec![(4 * 512, 2 * 512 + 2), (9 * 512, 5), (11 * 512, 1)]);
    out.clear();
    block_runs(&[], 512, 4, &mut out);
    assert!(out.is_empty());
}

#[test]
fn a_block_with_many_unused_values_ends_its_range() {
    let mut out = Vec::new();
    block_runs(&[(4, 508), (5, 507), (6, 2)], 512, 4, &mut out);
    assert_eq!(out, vec![(4 * 512, 512 + 507), (6 * 512, 2)]);
}

#[test]
fn an_execute_is_readable_only_after_a_later_resolve_completed() {
    let mut c = Carriers::default();
    assert_eq!(c.advance(100), 0);
    c.push(5, 4);
    c.push(9, 8);
    assert_eq!(c.advance(4), 0);
    assert_eq!(c.advance(5), 4);
    assert_eq!(c.advance(8), 4);
    assert_eq!(c.advance(20), 8);
}

#[test]
fn the_pending_part_range_widens_to_every_execute() {
    assert_eq!(widen(None, (7, 3)), (3, 7));
    assert_eq!(widen(Some((3, 7)), (9, 12)), (3, 12));
    assert_eq!(widen(Some((3, 7)), (1, 2)), (1, 7));
}
