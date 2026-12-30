//! A counter: one cache-line shard per thread, written by its owner only.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::clock;

/// Shards per counter. Threads `0..SHARDS-1` own one each; every later thread
/// shares the last one through an atomic add.
pub const SHARDS: usize = 64;
const SHARED: usize = SHARDS - 1;

static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static SLOT: Cell<usize> = const { Cell::new(usize::MAX) };
}

#[inline(always)]
fn slot() -> usize {
    SLOT.with(|s| {
        let v = s.get();
        if v != usize::MAX {
            return v;
        }
        let v = NEXT_SLOT.fetch_add(1, Relaxed).min(SHARED);
        s.set(v);
        v
    })
}

/// Shards a frame boundary has to read: the threads seen so far.
pub(crate) fn live_shards() -> usize {
    NEXT_SLOT.load(Relaxed).min(SHARED) + 1
}

#[repr(align(64))]
struct Shard {
    events: AtomicU64,
    units: AtomicU64,
    ticks: AtomicU64,
    /// Timed samples kept out of `units`/`ticks` ([`Counter::add_sample`]).
    slow: AtomicU64,
}

impl Shard {
    const fn new() -> Self {
        Self { events: AtomicU64::new(0), units: AtomicU64::new(0), ticks: AtomicU64::new(0), slow: AtomicU64::new(0) }
    }
}

/// A timed sample longer than this is not the sampled call's cost: the
/// thread was preempted or took a page fault inside it. About 50 µs; the
/// perf thread sets the exact tick count once it has measured the TSC rate
/// ([`set_slow_ticks`]), and until then `1 << 18` ticks stands in (50 to
/// 90 µs at a 5 to 3 GHz TSC).
pub const SLOW_SAMPLE_NS: u64 = 50_000;
static SLOW_TICKS: AtomicU64 = AtomicU64::new(1 << 18);

/// Sets the tick count of [`SLOW_SAMPLE_NS`] from the measured TSC rate.
pub fn set_slow_ticks(ticks_per_ns: f64) {
    let ticks = SLOW_SAMPLE_NS as f64 * ticks_per_ns;
    if ticks.is_finite() && ticks >= 1.0 {
        SLOW_TICKS.store(ticks as u64, Relaxed);
    }
}

#[inline(always)]
fn bump(cell: &AtomicU64, n: u64, shared: bool) {
    if shared {
        cell.fetch_add(n, Relaxed);
    } else {
        // Single writer: a plain read-modify-write, no locked instruction.
        cell.store(cell.load(Relaxed).wrapping_add(n), Relaxed);
    }
}

/// Running totals since start. Frames are differences of two readings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Events (`count!` / `timed!` calls).
    pub events: u64,
    /// Units added with `count!(C, n)`.
    pub units: u64,
    /// TSC ticks spent inside `timed!`.
    pub ticks: u64,
    /// `sampled!` samples above [`SLOW_SAMPLE_NS`], left out of `units` and
    /// `ticks` so one preempted call does not move the sampled mean.
    pub slow: u64,
}

impl Totals {
    pub(crate) fn since(self, before: Totals) -> Totals {
        Totals {
            events: self.events.wrapping_sub(before.events),
            units: self.units.wrapping_sub(before.units),
            ticks: self.ticks.wrapping_sub(before.ticks),
            slow: self.slow.wrapping_sub(before.slow),
        }
    }
}

/// One named counter. Declare it with [`counters!`](crate::counters).
pub struct Counter {
    name: &'static str,
    shards: [Shard; SHARDS],
}

impl Counter {
    pub const fn new(name: &'static str) -> Self {
        Self { name, shards: [const { Shard::new() }; SHARDS] }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// One event carrying `units`.
    #[inline(always)]
    pub fn add(&self, units: u64) {
        let s = slot();
        let shard = &self.shards[s];
        bump(&shard.events, 1, s == SHARED);
        if units != 0 {
            bump(&shard.units, units, s == SHARED);
        }
    }

    #[inline(always)]
    fn add_timed(&self, ticks: u64) {
        let s = slot();
        let shard = &self.shards[s];
        bump(&shard.events, 1, s == SHARED);
        bump(&shard.ticks, ticks, s == SHARED);
    }

    /// One event of `units` that took `ticks` (0: not timed).
    #[inline]
    pub(crate) fn add_all(&self, units: u64, ticks: u64) {
        let s = slot();
        let shard = &self.shards[s];
        for (cell, n) in [(&shard.events, 1), (&shard.units, units), (&shard.ticks, ticks)] {
            bump(cell, n, s == SHARED);
        }
    }

    /// One event timed from `start`, a [`stamp`](crate::stamp) taken on any
    /// thread; 0 is no stamp and counts nothing.
    #[inline]
    pub fn add_since(&self, start: u64) {
        if start != 0 {
            self.add_timed(clock::elapsed(start, clock::ticks()));
        }
    }

    /// One event; every [`SAMPLE_EVERY`]th event of this thread is also
    /// timed to the guard's drop (`units` counts the timed events, `ticks`
    /// their time; a sample above [`SLOW_SAMPLE_NS`] is counted in `slow`
    /// instead). Unsampled cost: the plain add of [`add`](Self::add) and
    /// one predictable branch, no clock read.
    #[inline(always)]
    pub fn sampled(&'static self) -> Sampled {
        let s = slot();
        let cell = &self.shards[s].events;
        let n = if s == SHARED {
            cell.fetch_add(1, Relaxed)
        } else {
            let n = cell.load(Relaxed);
            cell.store(n.wrapping_add(1), Relaxed);
            n
        };
        let start = if n % SAMPLE_EVERY == 0 { clock::ticks() } else { 0 };
        Sampled { counter: self, start }
    }

    #[cold]
    #[inline(never)]
    fn add_sample(&self, ticks: u64) {
        let s = slot();
        let shard = &self.shards[s];
        if ticks > SLOW_TICKS.load(Relaxed) {
            return bump(&shard.slow, 1, s == SHARED);
        }
        bump(&shard.units, 1, s == SHARED);
        bump(&shard.ticks, ticks, s == SHARED);
    }

    /// The sum over the shards in use.
    pub fn totals(&self) -> Totals {
        let mut t = Totals::default();
        for shard in &self.shards[..live_shards()] {
            t.events = t.events.wrapping_add(shard.events.load(Relaxed));
            t.units = t.units.wrapping_add(shard.units.load(Relaxed));
            t.ticks = t.ticks.wrapping_add(shard.ticks.load(Relaxed));
            t.slow = t.slow.wrapping_add(shard.slow.load(Relaxed));
        }
        t
    }
}

/// One in this many events of a thread on a [`sampled`](Counter::sampled)
/// counter is timed (a power of two: the test is a mask).
pub const SAMPLE_EVERY: u64 = 1024;

/// A sampled event's guard. Made by [`sampled!`](crate::sampled).
pub struct Sampled {
    counter: &'static Counter,
    /// The TSC at the start of a timed event, 0 for an untimed one.
    start: u64,
}

impl Drop for Sampled {
    #[inline(always)]
    fn drop(&mut self) {
        if self.start != 0 {
            self.counter.add_sample(clock::elapsed(self.start, clock::ticks()));
        }
    }
}

/// Times to its drop. Made by [`timed!`](crate::timed).
pub struct Timer {
    counter: &'static Counter,
    start: u64,
}

impl Timer {
    #[inline(always)]
    pub fn start(counter: &'static Counter) -> Self {
        let start = clock::ticks();
        crate::phase::enter(counter.name, start);
        Self { counter, start }
    }
}

impl Drop for Timer {
    #[inline(always)]
    fn drop(&mut self) {
        let end = clock::ticks();
        self.counter.add_timed(clock::elapsed(self.start, end));
        crate::phase::leave(self.counter.name, end);
        crate::hitch::span(self.counter.name, self.start, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static MANY: Counter = Counter::new("test/many");
    static TIMED: Counter = Counter::new("test/timed");

    #[test]
    fn threads_add_without_losing_events() {
        let threads: Vec<_> = (0..(SHARDS + 8))
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..1000 {
                        MANY.add(3);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let t = MANY.totals();
        assert_eq!(t.events, (SHARDS as u64 + 8) * 1000);
        assert_eq!(t.units, (SHARDS as u64 + 8) * 3000);
    }

    static SAMPLED: Counter = Counter::new("test/sampled");

    #[test]
    fn a_sampled_counter_counts_every_event_and_times_one_in_n() {
        std::thread::spawn(|| {
            for _ in 0..(3 * SAMPLE_EVERY) {
                let _guard = SAMPLED.sampled();
                std::hint::black_box(());
            }
        })
        .join()
        .unwrap();
        let t = SAMPLED.totals();
        assert_eq!(t.events, 3 * SAMPLE_EVERY);
        assert_eq!(t.units + t.slow, 3, "the 1st, (n+1)th and (2n+1)th event are timed");
        assert!(t.ticks > 0 || t.units == 0);
    }

    static SLOW: Counter = Counter::new("test/slow-sample");

    #[test]
    fn a_slow_sample_is_counted_apart_from_the_mean() {
        std::thread::spawn(|| {
            let limit = SLOW_TICKS.load(Relaxed);
            SLOW.add_sample(100);
            SLOW.add_sample(limit);
            SLOW.add_sample(limit + 1);
            SLOW.add_sample(u64::MAX);
        })
        .join()
        .unwrap();
        let t = SLOW.totals();
        assert_eq!((t.units, t.slow), (2, 2), "the limit itself still counts in the mean");
        assert_eq!(t.ticks, 100 + SLOW_TICKS.load(Relaxed));
    }

    #[test]
    fn a_timer_counts_one_event_and_some_ticks() {
        {
            let _t = Timer::start(&TIMED);
            std::hint::black_box((0..1000).sum::<u64>());
        }
        let t = TIMED.totals();
        assert_eq!(t.events, 1);
        assert!(t.ticks > 0);
    }
}
