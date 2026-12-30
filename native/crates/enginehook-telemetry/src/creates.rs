//! The title's pipeline creates in play against its main thread's waits
//! (measuring build): how many run at once, the longest, and the frames in
//! which the main thread waited while one ran.
//!
//! A wait beside a create is not a wait for it: a compile spans many frames.
//! [`HELD`] counts the waits that look like one: long, begun while a create
//! ran, over just after it ended.

#[cfg(feature = "enabled")]
pub use on::{COUNTERS, Create, began};
#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
pub(crate) use on::main_waited;

#[cfg(feature = "enabled")]
mod on {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use crate::{clock, count};

    crate::counters! {
        // Units: the most creates that ran at once so far.
        pub MOST = "pipeline-creates/most-at-once";
        // Units: the longest create so far, in microseconds.
        pub LONGEST = "pipeline-creates/longest-us";
        // Frames in which main waited while a create ran.
        pub BESIDE = "pipeline-creates/main-waited-frames";
        // Waits of main that ended with a create, and their time.
        pub HELD = "pipeline-creates/main-held";
    }

    static RUNNING: AtomicU64 = AtomicU64::new(0);
    static MOST_SO_FAR: AtomicU64 = AtomicU64::new(0);
    static LONGEST_SO_FAR: AtomicU64 = AtomicU64::new(0);
    /// The create that ended last: its start and end.
    static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    /// The frame main last waited beside a create in, plus one.
    static FRAME: AtomicU64 = AtomicU64::new(0);

    /// What `value` adds to the greatest so far.
    pub(super) fn grown(most: &AtomicU64, value: u64) -> Option<u64> {
        let before = most.fetch_max(value, Relaxed);
        (value > before).then(|| value - before)
    }

    /// A create that runs until this drops.
    #[must_use = "measured until this drops"]
    pub struct Create {
        start: Option<(u64, std::time::Instant)>,
    }

    /// A title create begins; one of the load (`in_play` false) is not kept.
    pub fn began(in_play: bool) -> Create {
        if !in_play {
            return Create { start: None };
        }
        if let Some(more) = grown(&MOST_SO_FAR, RUNNING.fetch_add(1, Relaxed) + 1) {
            count!(MOST, more);
        }
        Create { start: Some((clock::ticks(), std::time::Instant::now())) }
    }

    impl Drop for Create {
        fn drop(&mut self) {
            let Some((start, at)) = self.start else { return };
            LAST[0].store(start, Relaxed);
            LAST[1].store(clock::ticks(), Relaxed);
            RUNNING.fetch_sub(1, Relaxed);
            if let Some(more) = grown(&LONGEST_SO_FAR, at.elapsed().as_micros() as u64) {
                count!(LONGEST, more);
            }
        }
    }

    /// Whether the wait from `start` to `end` ended with the create `last`.
    /// `wait` is the shortest wait kept (20 us): held is from 5 ms on, up to
    /// 2 ms after the create.
    pub(super) fn held(last: [u64; 2], start: u64, end: u64, wait: u64) -> bool {
        clock::elapsed(start, end) >= wait * 250 && last[0] < start && (start..=end).contains(&last[1]) && end - last[1] <= wait * 100
    }

    /// Main waited from `start` to `end`.
    #[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
    pub(crate) fn main_waited(start: u64, end: u64, wait: u64) {
        let last = [LAST[0].load(Relaxed), LAST[1].load(Relaxed)];
        if RUNNING.load(Relaxed) == 0 && last[1] < start {
            return;
        }
        let frame = crate::perf::presents() + 1;
        if FRAME.swap(frame, Relaxed) != frame {
            count!(BESIDE);
        }
        if held(last, start, end, wait) {
            HELD.add_since(start);
        }
    }
}

#[cfg(not(feature = "enabled"))]
mod off {
    crate::counters! {}

    /// Nothing kept.
    pub struct Create {}

    /// Nothing to keep.
    #[inline(always)]
    pub fn began(_in_play: bool) -> Create {
        Create {}
    }
}
#[cfg(not(feature = "enabled"))]
pub use off::{COUNTERS, Create, began};

#[cfg(all(test, feature = "enabled"))]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::on::{grown, held};

    #[test]
    fn the_units_add_up_to_the_greatest() {
        let most = AtomicU64::new(0);
        let units: u64 = [2, 5, 3, 9, 9].into_iter().filter_map(|v| grown(&most, v)).sum();
        assert_eq!(units, 9);
    }

    #[test]
    fn only_a_long_wait_that_ends_with_the_create_is_held() {
        // 1 tick a microsecond, waits kept from 20.
        assert!(held([1_000, 186_000], 2_000, 187_000, 20), "frame 40005's shape");
        assert!(!held([1_000, 50_000], 2_000, 187_000, 20), "went on long after the create");
        assert!(!held([3_000, 186_000], 2_000, 187_000, 20), "began before the create");
        assert!(!held([1_000, 3_000], 2_000, 4_000, 20), "a short wait");
        assert!(!held([1_000, 1_500], 2_000, 187_000, 20), "the create ended before");
    }
}
