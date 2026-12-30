//! What a walk leaves behind, by who did it: how many of each record it
//! wrote, and whether the scene's instance records are the bytes the
//! scene's walk before left.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_rt_gather::mem::{Memory, Process};

use super::super::Places;
use super::calls::{self, SIZES};

/// Who did a walk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Who {
    Ours = 0,
    Title = 1,
}

/// What a walk left behind, read before and after it: the scene's
/// instances, the build records, the heights, the strands in merged
/// bodies and the marked strands.
const WROTE: [&str; 5] = ["instances", "build-records", "heights", "body-strands", "marked-strands"];
pub(super) type Counts = [u64; WROTE.len()];
type Sums = [[[AtomicU64; WROTE.len()]; SIZES.len() + 1]; 2];
static SUMS: Sums = [const { [const { [const { AtomicU64::new(0) }; WROTE.len()] }; SIZES.len() + 1] }; 2];
/// The walks whose instance records are the same bytes as those the
/// scene's walk before left, by who did this one and who the one before.
static SAME: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];
static FOLLOWED: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];
/// How far each count a walk left is from the one the scene's walk
/// before left, summed, by who did this one and who the one before.
static STEPS: [[[AtomicU64; WROTE.len()]; 2]; 2] = [const { [const { [const { AtomicU64::new(0) }; WROTE.len()] }; 2] }; 2];
/// The width of each count in the title's memory, as a mask.
const WIDTH: [u64; WROTE.len()] = [0xFFFF_FFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF];

/// Scene: the count of its instances and their records (60h each).
const INSTANCES: (u64, u64, u64) = (0x24, 0x28, 0x60);

pub(super) fn counts(m: &Process, places: &Places, scene: u64) -> Counts {
    let word = |at: usize| u64::from(m.u16(at as u64));
    [m.u32(scene + INSTANCES.0).into(), word(places.build_word), word(places.heights_count), word(places.strand_count), word(places.marked_count)]
}

/// The scene's instances and the build records there are now.
pub(in super::super) fn made(m: &Process, places: &Places, scene: u64) -> [u64; 2] {
    [m.u32(scene + INSTANCES.0).into(), m.u16(places.build_word as u64).into()]
}

/// A sum over the scene's instance records from `from` on.
fn digest(m: &Process, scene: u64, from: u64) -> u64 {
    let (count, base) = (u64::from(m.u32(scene + INSTANCES.0)), m.u64(scene + INSTANCES.1));
    let mut sum = count;
    for word in (from * INSTANCES.2 / 8)..(count * INSTANCES.2 / 8) {
        sum = (sum.rotate_left(5) ^ m.u64(base + word * 8)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    sum
}

thread_local! {
    /// For each scene this thread walked: the digest its last walk left,
    /// who did it and what it wrote.
    static LAST: RefCell<Vec<(u64, u64, Who, Counts)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn wrote(who: Who, size: usize, scene: u64, before: Counts, m: &Process, places: &Places) {
    let after = counts(m, places, scene);
    let now: Counts = std::array::from_fn(|k| after[k].wrapping_sub(before[k]) & WIDTH[k]);
    for k in 0..WROTE.len() {
        SUMS[who as usize][size][k].fetch_add(now[k], Ordering::Relaxed);
    }
    let sum = digest(m, scene, before[0]);
    LAST.with_borrow_mut(|last| match last.iter_mut().find(|(s, ..)| *s == scene) {
        Some((_, old, by, then)) => {
            FOLLOWED[who as usize][*by as usize].fetch_add(1, Ordering::Relaxed);
            SAME[who as usize][*by as usize].fetch_add(u64::from(*old == sum), Ordering::Relaxed);
            for k in 0..WROTE.len() {
                STEPS[who as usize][*by as usize][k].fetch_add(now[k].abs_diff(then[k]), Ordering::Relaxed);
            }
            (*old, *by, *then) = (sum, who, now);
        }
        None => last.push((scene, sum, who, now)),
    });
}

/// What the walks left behind, by who did them
/// and the size of the scene; and, beside the scene's walk before, how
/// often a walk left the same instance records and how far its counts
/// are from that walk's.
pub(super) fn lines(out: &mut String) {
    const WHO: [&str; 2] = ["ours", "title"];
    use enginehook_rt_gather::lanes;
    let _ = writeln!(out, "strand-lanes\tform-{}\t1", lanes::form().0);
    let _ = writeln!(out, "strand-lanes\tbatches-beside-the-plain-form\t{}", lanes::check::COMPARED.load(Ordering::Relaxed));
    let _ = writeln!(out, "strand-lanes\tbatches-with-other-bits\t{}", lanes::check::DIFFERENT.load(Ordering::Relaxed));
    for who in 0..2 {
        for size in 0..=SIZES.len() {
            for (k, what) in WROTE.iter().enumerate() {
                let _ = writeln!(out, "walk-wrote-{what}\t{}-{}\t{}", WHO[who], calls::size_name(size), SUMS[who][size][k].load(Ordering::Relaxed));
            }
        }
        for by in 0..2 {
            let _ = writeln!(out, "walks-after-a-walk-of-the-scene\t{}-after-{}\t{}", WHO[who], WHO[by], FOLLOWED[who][by].load(Ordering::Relaxed));
            let _ = writeln!(out, "walks-with-the-same-instances\t{}-after-{}\t{}", WHO[who], WHO[by], SAME[who][by].load(Ordering::Relaxed));
            for (k, what) in WROTE.iter().enumerate() {
                let _ = writeln!(out, "walk-step-of-{what}\t{}-after-{}\t{}", WHO[who], WHO[by], STEPS[who][by][k].load(Ordering::Relaxed));
            }
        }
    }
}
