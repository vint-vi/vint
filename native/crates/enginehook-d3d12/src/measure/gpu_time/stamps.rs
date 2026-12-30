//! Execute timing and query resolves of the partial measuring tier, the pure
//! part (the device part is `frame_on`).
//!
//! The partial tier adds no command list to an execute and resolves no query
//! inside a title list. Instead:
//!
//! - every native list part the console lists record gets two timestamps of
//!   its own, one where it opens and one as its last command, in a ring per
//!   list kind ([`RING`] parts). An execute's interval is the open timestamp
//!   of its first list and the close timestamp of its last list, so the busy
//!   time per queue is measured on the same boundaries the timer lists had,
//!   without their lead-in and lead-out;
//! - once per presented frame and queue, one small resolve list goes in
//!   front of that queue's next execute. It resolves the ring range of the
//!   parts executed on the queue since the previous one, and the program
//!   blocks (engine-pass timestamps and statistics) whose lists executed
//!   there, adjacent full blocks as one range. Queue order puts it after
//!   the work it resolves; nothing waits on the CPU.
//!
//! Every query a range can cover was written once at start-up (the prime
//! list), so no resolve ever touches an uninitialised query. A ring range
//! may cover parts not executed yet: their values are read only after a
//! resolve ordered after their own execute completed ([`Carriers`]), and the
//! later resolve overwrites the early one.
//!
//! The same two timestamps time what a part holds outside the title's
//! markers and the gaps between parts (`super::unmarked`).

use std::collections::VecDeque;

/// Native list parts per list-kind ring (two timestamps each): over half a
/// second of parts at 120 frames/s, so a part's values outlive the program
/// scan that reads them (every 100 ms).
pub const RING: u64 = 16384;
/// Executes a frame timer keeps while their values are on the way.
pub const EXECS: usize = 4096;

/// The ring query of part `id`'s open timestamp.
pub fn open_query(id: u64) -> u32 {
    (2 * (id % RING)) as u32
}

/// The ring query of part `id`'s close timestamp.
pub fn close_query(id: u64) -> u32 {
    open_query(id) + 1
}

/// The resolve ranges (first query, count) that cover parts `lo..=hi`: one,
/// two where the ring wraps, the whole ring when they span more than it.
pub fn part_ranges(lo: u64, hi: u64) -> [Option<(u32, u32)>; 2] {
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    if hi - lo + 1 >= RING {
        return [Some((0, (2 * RING) as u32)), None];
    }
    let (a, b) = (lo % RING, hi % RING);
    if a <= b {
        [Some(((2 * a) as u32, (2 * (b - a + 1)) as u32)), None]
    } else {
        [Some(((2 * a) as u32, (2 * (RING - a)) as u32)), Some((0, (2 * (b + 1)) as u32))]
    }
}

/// The unused timestamps a merged range may read between two blocks: past
/// them a resolve of its own costs the card less (about 30 ns for each value
/// read, about 2 us for each resolve).
pub const TIME_GAP: u32 = 64;
/// The same for the statistics queries, which hold fourteen values each.
pub const STATS_GAP: u32 = 4;

/// The resolve ranges (first query, count) of `blocks` (block, values used),
/// sorted by block and without duplicates: adjacent blocks merge into one
/// range that ends at the last block's used values, as long as each block
/// before the last leaves at most `gap` of its values unused. Blocks that
/// used nothing are skipped. Appends to `out`.
pub fn block_runs(blocks: &[(u32, u16)], per_block: u32, gap: u32, out: &mut Vec<(u32, u32)>) {
    let mut open: Option<(u32, u32, u16)> = None;
    for &(block, used) in blocks.iter().filter(|(_, used)| *used > 0) {
        open = match open {
            Some((first, last, full)) if block == last + 1 && per_block - u32::from(full) <= gap => Some((first, block, used)),
            Some(run) => {
                out.push(run_range(run, per_block));
                Some((block, block, used))
            }
            None => Some((block, block, used)),
        };
    }
    if let Some(run) = open {
        out.push(run_range(run, per_block));
    }
}

fn run_range((first, last, used): (u32, u32, u16), per_block: u32) -> (u32, u32) {
    (first * per_block, (last - first) * per_block + u32::from(used))
}

/// The resolves a frame timer is waiting for: each one completes with its
/// carrier execute and makes every execute before it readable.
#[derive(Debug, Default)]
pub struct Carriers {
    queue: VecDeque<(u64, u64)>,
    readable: u64,
}

impl Carriers {
    /// A resolve went in front of execute `carrier`; executes up to `upto`
    /// are readable once it completed.
    pub fn push(&mut self, carrier: u64, upto: u64) {
        self.queue.push_back((carrier, upto));
    }

    /// The newest execute readable with the timer fence at `completed`.
    pub fn advance(&mut self, completed: u64) -> u64 {
        while let Some(&(carrier, upto)) = self.queue.front() {
            if carrier > completed {
                break;
            }
            self.readable = self.readable.max(upto);
            self.queue.pop_front();
        }
        self.readable
    }
}

/// One execute of a frame timer: its sequence number, the frame index it
/// was submitted for, the parts whose open and close timestamps bracket it
/// (`None`: untimed), its CPU submission time on the GPU scale, whether an
/// open queue `Wait` preceded it, the presented frame it was submitted in and
/// how many lists of it wait in the timer's list queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exec {
    pub seq: u64,
    pub frame: u64,
    pub parts: Option<(u64, u64)>,
    pub submitted: u64,
    pub waited: bool,
    pub presented: u64,
    pub lists: u32,
}

/// The part range a frame timer still has to resolve, widened by `parts`.
pub fn widen(pending: Option<(u64, u64)>, parts: (u64, u64)) -> (u64, u64) {
    let (a, b) = (parts.0.min(parts.1), parts.0.max(parts.1));
    match pending {
        None => (a, b),
        Some((lo, hi)) => (lo.min(a), hi.max(b)),
    }
}

#[cfg(test)]
#[path = "tests_stamps.rs"]
mod tests;
