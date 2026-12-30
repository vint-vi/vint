//! The time spent inside the title's functions the walk calls, and the
//! hooks of the walk's calls of two of them: the "near" function and the
//! function the walk ends with.

use std::cell::Cell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use enginehook_rt_gather::compare::SeenNear;
use enginehook_rt_gather::mem::Memory;

use super::super::{kept, NearFn, TaggedFn, TailFn, NEAR, TAGGED, TAIL};
use super::with_check;

/// The calls of one function and the time spent inside.
pub(super) struct Inside {
    calls: AtomicU64,
    nanos: AtomicU64,
}

/// Of this thread's walks, one in this many has its calls of the two
/// functions of every piece timed: they are called a few thousand times
/// a walk, and two readings of the clock around each would weigh on the
/// walk they measure.
const ONE_IN: u32 = 16;

thread_local! {
    /// This thread's walks so far, and whether the one it is in is timed.
    static WALKS: Cell<u32> = const { Cell::new(0) };
    static TIMED: Cell<bool> = const { Cell::new(false) };
    /// The walk this thread is in runs as the title's alone: no look, no
    /// check, no clock inside.
    static PLAIN: Cell<bool> = const { Cell::new(false) };
}

/// The plain walks by the number of records of their scene: below each
/// of these, and the rest.
pub(super) const SIZES: [u32; 4] = [500, 1000, 2000, 4000];
static PLAIN_WALKS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];
static PLAIN_NANOS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];

/// Our look of the walks that have one, by the same sizes.
static LOOK_WALKS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];
static LOOK_NANOS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];

pub(super) fn size_of(records: u32) -> usize {
    SIZES.iter().position(|below| records < *below).unwrap_or(SIZES.len())
}

/// Runs our look of a scene of `records` records, timed whole.
pub(super) fn look<R>(records: u32, look: impl FnOnce() -> R) -> R {
    let from = Instant::now();
    let answer = look();
    let nanos = from.elapsed().as_nanos() as u64;
    LOOK_WALKS[size_of(records)].fetch_add(1, Ordering::Relaxed);
    LOOK_NANOS[size_of(records)].fetch_add(nanos, Ordering::Relaxed);
    answer
}

/// Our walk whole (look and commit), by the same sizes.
static OURS_WALKS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];
static OURS_NANOS: [AtomicU64; SIZES.len() + 1] = [const { AtomicU64::new(0) }; SIZES.len() + 1];

/// Runs our walk of a scene of `records` records, timed whole: its
/// answer and its nanoseconds.
pub(super) fn ours<R>(records: u32, walk: impl FnOnce() -> R) -> (R, u64) {
    let from = Instant::now();
    let answer = walk();
    let nanos = from.elapsed().as_nanos() as u64;
    let size = size_of(records);
    OURS_WALKS[size].fetch_add(1, Ordering::Relaxed);
    OURS_NANOS[size].fetch_add(nanos, Ordering::Relaxed);
    (answer, nanos)
}

/// The name of a size of scene in the file's lines.
pub(super) fn size_name(size: usize) -> String {
    match SIZES.get(size) {
        Some(below) => format!("records-below-{below}"),
        None => format!("records-from-{}", SIZES[SIZES.len() - 1]),
    }
}

/// One walk in as many of a thread runs as the title's alone and is
/// timed whole: another one than the timed walk and the one looked at
/// twice.
pub(super) fn is_plain(n: u32) -> bool {
    n % ONE_IN == ONE_IN / 4
}

/// Runs the title's walk of a scene of `records` records alone, timed
/// whole: its answer and its nanoseconds.
pub(super) fn plain_walk<R>(records: u32, walk: impl FnOnce() -> R) -> (R, u64) {
    PLAIN.set(true);
    let from = Instant::now();
    let answer = walk();
    let nanos = from.elapsed().as_nanos() as u64;
    PLAIN.set(false);
    let size = size_of(records);
    PLAIN_WALKS[size].fetch_add(1, Ordering::Relaxed);
    PLAIN_NANOS[size].fetch_add(nanos, Ordering::Relaxed);
    (answer, nanos)
}

/// Walks whose calls of the sampled functions were timed.
static TIMED_WALKS: AtomicU64 = AtomicU64::new(0);

/// A walk begins on this thread; its number there.
pub(super) fn begin_walk() -> u32 {
    let n = WALKS.get();
    WALKS.set(n.wrapping_add(1));
    let timed = n % ONE_IN == 0;
    PLAIN.set(false);
    TIMED.set(timed);
    if timed {
        TIMED_WALKS.fetch_add(1, Ordering::Relaxed);
    }
    n
}

/// The walks whose look is run again: one in as many, and never a timed
/// one, so that the extra looks do not weigh on a measured walk.
pub(super) fn looked_twice(n: u32) -> bool {
    n % ONE_IN == ONE_IN / 2
}

impl Inside {
    pub(super) const fn new() -> Self {
        Self { calls: AtomicU64::new(0), nanos: AtomicU64::new(0) }
    }

    /// Runs `f`, timed.
    pub(super) fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        if PLAIN.get() {
            return f();
        }
        let from = Instant::now();
        let answer = f();
        self.nanos.fetch_add(from.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.calls.fetch_add(1, Ordering::Relaxed);
        answer
    }

    /// Runs `f`, timed and counted only in a timed walk.
    pub(super) fn sampled<R>(&self, f: impl FnOnce() -> R) -> R {
        if TIMED.get() {
            self.run(f)
        } else {
            f()
        }
    }

    pub(super) fn lines(&self, name: &str, out: &mut String) {
        let _ = writeln!(out, "title-function-calls\t{name}\t{}", self.calls.load(Ordering::Relaxed));
        let _ = writeln!(out, "title-function-nanoseconds\t{name}\t{}", self.nanos.load(Ordering::Relaxed));
    }
}

/// What a timed call counts when the function does nothing: the clock's
/// own share of every timed call, in nanoseconds. Measured once.
fn clock_share() -> u64 {
    static SHARE: AtomicU64 = AtomicU64::new(u64::MAX);
    let known = SHARE.load(Ordering::Relaxed);
    if known != u64::MAX {
        return known;
    }
    const ROUNDS: u64 = 4096;
    let probe = Inside::new();
    for _ in 0..ROUNDS {
        probe.run(|| std::hint::black_box(0));
    }
    let share = probe.nanos.load(Ordering::Relaxed) / ROUNDS;
    SHARE.store(share, Ordering::Relaxed);
    share
}

/// The two functions of every piece, sampled; the "near" function by
/// who it is asked for; the walk's last function.
pub(super) static GEOMETRY_IN: Inside = Inside::new();
pub(super) static INSTANCE_IN: Inside = Inside::new();
static NEAR_ENTITY_IN: Inside = Inside::new();
static NEAR_STRAND_IN: Inside = Inside::new();
static TAIL_IN: Inside = Inside::new();

/// The walk asks the title's row for a kind 12h or 13h entity of a
/// tagging scene: the function runs as it is, and the check gets the
/// call and its answer (a byte).
pub(super) extern "system" fn tagged(entity: usize, pointer: usize, count: usize) -> usize {
    with_check(|check, m| check.tagged(m, entity as u64, pointer as u64, count as u32));
    // SAFETY: set by `install` before the call was redirected.
    let title: TaggedFn = unsafe { kept(&TAGGED) };
    let answer = title(entity, pointer, count);
    with_check(|check, _| check.tagged_answer(answer as u8 != 0));
    answer
}

/// The lines of this file's counters.
pub(super) fn lines(out: &mut String) {
    NEAR_ENTITY_IN.lines("near-for-an-entity", out);
    NEAR_STRAND_IN.lines("near-for-a-strand", out);
    TAIL_IN.lines("after-the-loop", out);
    GEOMETRY_IN.lines("geometry-in-timed-walks", out);
    INSTANCE_IN.lines("instance-in-timed-walks", out);
    let _ = writeln!(out, "timed-walks\tone-in-{ONE_IN}-of-a-thread\t{}", TIMED_WALKS.load(Ordering::Relaxed));
    for size in 0..=SIZES.len() {
        let name = size_name(size);
        let _ = writeln!(out, "title-walk-alone-walks\t{name}\t{}", PLAIN_WALKS[size].load(Ordering::Relaxed));
        let _ = writeln!(out, "title-walk-alone-nanoseconds\t{name}\t{}", PLAIN_NANOS[size].load(Ordering::Relaxed));
        let _ = writeln!(out, "our-look-walks\t{name}\t{}", LOOK_WALKS[size].load(Ordering::Relaxed));
        let _ = writeln!(out, "our-look-nanoseconds\t{name}\t{}", LOOK_NANOS[size].load(Ordering::Relaxed));
        let _ = writeln!(out, "our-walk-walks\t{name}\t{}", OURS_WALKS[size].load(Ordering::Relaxed));
        let _ = writeln!(out, "our-walk-nanoseconds\t{name}\t{}", OURS_NANOS[size].load(Ordering::Relaxed));
    }
    let _ = writeln!(out, "timed-call-clock-nanoseconds\t-\t{}", clock_share());
}

#[allow(clippy::too_many_arguments)]
fn seen_near(m: &impl Memory, record: usize, a3: usize, a4: usize, a5: usize, a6: usize, a7: usize, a8: usize) -> SeenNear {
    SeenNear {
        record: record as u64,
        a3: a3 as u32,
        a4: a4 as u32,
        a5: a5 as u16,
        a6: a6 as u32,
        out: (a7 != 0).then(|| m.u32(a7 as u64)),
        a8: a8 as u8,
    }
}

/// The walk asks the "near" function for a whole entity, or for one
/// strand: the arguments are checked, the function runs as it is, and
/// the check gets its answer (a byte).
macro_rules! near {
    ($($name:ident = $check:ident, $inside:ident;)*) => {$(
        #[allow(clippy::too_many_arguments)]
        pub(super) extern "system" fn $name(scene: usize, record: usize, a3: usize, a4: usize, a5: usize, a6: usize, a7: usize, a8: usize) -> usize {
            with_check(|check, m| check.$check(m, &seen_near(m, record, a3, a4, a5, a6, a7, a8)));
            // SAFETY: set by `install` before the call was redirected.
            let title: NearFn = unsafe { kept(&NEAR) };
            let answer = $inside.run(|| title(scene, record, a3, a4, a5, a6, a7, a8));
            with_check(|check, m| check.near_answer(m, answer as u8 != 0));
            answer
        }
    )*};
}

near! {
    near_entity = near_entity, NEAR_ENTITY_IN;
    near_strand = near_strand, NEAR_STRAND_IN;
}

/// The walk calls its last function for the scene.
pub(super) extern "system" fn tail(scene: usize) -> usize {
    with_check(|check, m| check.tail(m));
    // SAFETY: set by `install` before the call was redirected.
    let title: TailFn = unsafe { kept(&TAIL) };
    TAIL_IN.run(|| title(scene))
}
