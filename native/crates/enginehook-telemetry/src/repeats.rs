//! Whether the same content is read again, and how long after the last time:
//! a bounded, lock-free, lossy table of fingerprints. It caches nothing and
//! decides nothing; its owner only counts what [`Repeats::seen`] answers.
//!
//! Direct-mapped: a fingerprint found in its slot is a repeat, otherwise it
//! takes the slot. A collision evicts, so repeats are a lower bound. The slot
//! word holds the fingerprint's high bits and the time of the last sighting
//! in units of [`TICK_MS`]; a static table is zero pages until used.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Fingerprints kept.
pub const SLOTS: usize = 1 << 16;
/// Resolution of the age (ms).
pub const TICK_MS: u64 = 64;

const TIME: u64 = (1 << 20) - 1;

/// The last [`SLOTS`] or so distinct fingerprints and when each was seen.
pub struct Repeats([AtomicU64; SLOTS]);

impl Repeats {
    pub const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; SLOTS])
    }

    /// Books `words` as seen at `now_ms`; answers the age in ms (to
    /// [`TICK_MS`]) of its last sighting still in the table.
    pub fn seen(&self, words: &[u64], now_ms: u64) -> Option<u64> {
        let print = fingerprint(words);
        let now = (now_ms / TICK_MS) & TIME;
        let slot = &self.0[(print >> 24) as usize % SLOTS];
        let before = slot.swap((print & !TIME) | now, Relaxed);
        ((before ^ print) & !TIME == 0).then(|| (now.wrapping_sub(before & TIME) & TIME) * TICK_MS)
    }
}

impl Default for Repeats {
    fn default() -> Self {
        Self::new()
    }
}

/// One 64-bit fingerprint of `words` whose high bits are never all zero.
fn fingerprint(words: &[u64]) -> u64 {
    let mut h = 0x9E37_79B9_7F4A_7C15u64;
    for word in words {
        h = (h ^ word).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 33;
    }
    h | 1 << 63
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeat_answers_its_age_and_other_content_is_new() {
        let table: Box<Repeats> = Box::default();
        assert_eq!(table.seen(&[7, 0x1000, 100], 1_000), None);
        assert_eq!(table.seen(&[7, 0x1000, 100], 1_000), Some(0));
        let age = table.seen(&[7, 0x1000, 100], 11_000).unwrap();
        assert!(age.abs_diff(10_000) <= TICK_MS, "{age}");
        for other in [[8, 0x1000, 100], [7, 0x2000, 100], [7, 0x1000, 101]] {
            assert_eq!(table.seen(&other, 11_000), None);
        }
    }

    #[test]
    fn an_empty_slot_is_never_a_repeat() {
        let table: Box<Repeats> = Box::default();
        assert_eq!(table.seen(&[], 0), None);
        assert_eq!(table.seen(&[0], 0), None);
    }
}
