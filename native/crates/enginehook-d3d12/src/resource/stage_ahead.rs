//! How many staging segments the upload ring keeps: the pure decision, with no device, lock or clock.
//!
//! A segment is a committed UPLOAD buffer, and the driver takes about half a
//! millisecond per MiB to make one. So the ring is a chain of equal segments
//! made ahead of need on the heap reserve thread
//! ([`super::alloc::reserve_thread`]): a request that finds the current
//! segment full takes a spare, and a segment whose copies ran is a spare
//! again. What a quiet period did not use is released by the same thread.

/// Segments kept in all, those in use included: what streaming holds in
/// flight at its busiest outside loading.
pub const FLOOR: u32 = 4;
/// Spares kept beside the segments in use past the floor.
pub const AHEAD: u32 = 1;

/// Segments to hold while `in_use` hold content in flight (the current one
/// counts).
pub const fn wanted(in_use: u32) -> u32 {
    let ahead = in_use.saturating_add(AHEAD);
    if ahead > FLOOR { ahead } else { FLOOR }
}

/// Whether a spare is to be made now.
pub const fn short(in_use: u32, spare: u32) -> bool {
    in_use.saturating_add(spare) < wanted(in_use)
}

/// Spares to release after a period that had at most `peak` segments in use
/// and ends with `held`: half of what the peak does not explain, rounded up,
/// so a loading burst that comes back finds the rest.
pub const fn surplus(held: u32, peak: u32) -> u32 {
    held.saturating_sub(wanted(peak)).div_ceil(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_is_held_and_one_spare_past_it() {
        assert_eq!((wanted(1), wanted(3), wanted(4), wanted(9)), (4, 4, 5, 10));
        assert!(short(1, 2) && !short(1, 3), "the floor");
        assert!(short(4, 0) && !short(4, 1), "past the floor: one ahead");
        assert!(!short(1, 9));
    }

    #[test]
    fn a_surplus_goes_by_halves_and_never_leaves_the_ring_short() {
        assert_eq!(surplus(4, 1), 0);
        assert_eq!(surplus(5, 1), 1);
        assert_eq!(surplus(16, 1), 6);
        assert_eq!(surplus(16, 15), 0, "the period used them");
        for held in 1..=16 {
            for peak in 1..=held {
                let left = held - surplus(held, peak);
                assert!(left >= held.min(wanted(peak)), "held {held} peak {peak}: a release and a fill never follow each other");
            }
        }
    }
}
