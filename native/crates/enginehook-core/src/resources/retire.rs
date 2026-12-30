//! A shard's retiring entries, filed by the clock that holds them back, so
//! `collect` visits only the entries a clock may have released.
//!
//! The rule is the book's and does not change here: an entry is destroyed
//! once each upload route and each DirectStorage queue reached its value of
//! `copy`, every engine queue clock
//! reached its entry of `queue`, and the book holds its host's only
//! reference. This module only decides which entries `collect` looks at:
//!
//! - `fresh`: released since the last collect, not judged yet;
//! - `waiting[c]`: judged held back by clock `c` (0 = the copy route, then
//!   the DirectStorage queues, the direct route and the engine queues), in a
//!   min-heap by the value that clock must reach;
//! - `held`: every clock passed, the host still shared (an upload or a
//!   producer holds it between its two locks, or a view of its memory is not
//!   destroyed yet, [`super::views`]): judged again at each collect
//!   ([`Retiring::begin`] moves it to `again`).
//!
//! [`Retiring::candidates`] hands out, a bounded run at a time (the shard's
//! lock is dropped between runs), `fresh`, `again` and every waiting entry
//! whose value its clock has reached; everything left in a heap has a clock
//! below its value right now, so it cannot pass, whatever the clocks did
//! before (no clock is assumed monotone). A candidate is judged on the live
//! entry ([`verdict`]); one not done is filed again under what holds it now.
//! A value raised after filing (a copy booked on a retiring entry) only makes
//! the filed value low, so the entry is judged early and filed again; values
//! are never lowered, so a filed value is never too high.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use enginehook_contract::plan::LoadLane;

use super::{Proof, QUEUE_CLOCKS, QueueUse};

/// The direct route's clock.
const DIRECT: usize = 1 + LoadLane::COUNT;
/// The clocks that prove content ([`Proof`]): the copy route's, each
/// DirectStorage queue's, then the direct route's.
const CONTENT_CLOCKS: usize = DIRECT + 1;

/// The clocks a retirement waits on: the content's, then each engine queue.
pub(super) const CLOCKS: usize = CONTENT_CLOCKS + QUEUE_CLOCKS;

/// Clock `clock` of a proof (`clock < CONTENT_CLOCKS`).
fn content(proof: &Proof, clock: usize) -> u64 {
    match clock {
        0 => proof.copy,
        DIRECT => proof.direct,
        lane => proof.loads[lane - 1],
    }
}

/// What a retiring entry still waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Every clock passed and the book holds the only reference.
    Done,
    /// Clock `clock` has not reached `value` yet.
    Clock { clock: usize, value: u64 },
    /// Every clock passed; the host is still shared.
    Shared,
}

/// Judges one retiring entry: the content's clocks first, then each queue's.
pub(super) fn verdict(copy: &Proof, queue: &QueueUse, completed: &Proof, retired: &QueueUse, sole: bool) -> Verdict {
    for clock in 0..CONTENT_CLOCKS {
        let value = content(copy, clock);
        if value > content(completed, clock) {
            return Verdict::Clock { clock, value };
        }
    }
    for (q, (&used, &done)) in queue.0.iter().zip(retired.0.iter()).enumerate() {
        if used > done {
            return Verdict::Clock { clock: CONTENT_CLOCKS + q, value: used };
        }
    }
    if sole { Verdict::Done } else { Verdict::Shared }
}

#[derive(Default)]
pub(super) struct Retiring {
    fresh: VecDeque<u32>,
    waiting: [BinaryHeap<Reverse<(u64, u32)>>; CLOCKS],
    /// Found shared by the collect running now or the last one.
    held: Vec<u32>,
    /// Found shared by an earlier collect, to judge in this one.
    again: VecDeque<u32>,
}

impl Retiring {
    /// A slot index just marked `Retiring`.
    pub(super) fn push(&mut self, index: u32) {
        self.fresh.push_back(index);
    }

    /// Retiring entries filed here (not counting candidates handed out).
    pub(super) fn len(&self) -> usize {
        self.fresh.len() + self.held.len() + self.again.len() + self.waiting.iter().map(BinaryHeap::len).sum::<usize>()
    }

    /// A collect starts: what earlier ones found shared is judged once more.
    pub(super) fn begin(&mut self) {
        self.again.extend(self.held.drain(..));
    }

    /// Takes at most `limit` entries that may pass at these clocks into
    /// `out`: `fresh`, `again`, then each waiting entry whose clock reached
    /// its value. The caller judges each and files the ones not done again
    /// ([`Self::file`]), where no later call with the same clocks finds them.
    /// Fewer than `limit`: nothing is left for these clocks.
    pub(super) fn candidates(&mut self, completed: &Proof, retired: &QueueUse, limit: usize, out: &mut Vec<u32>) {
        out.clear();
        while out.len() < limit {
            let Some(index) = self.fresh.pop_front().or_else(|| self.again.pop_front()) else { break };
            out.push(index);
        }
        for (clock, heap) in self.waiting.iter_mut().enumerate() {
            let now = if clock < CONTENT_CLOCKS { content(completed, clock) } else { retired.0[clock - CONTENT_CLOCKS] };
            while out.len() < limit {
                match heap.peek() {
                    Some(&Reverse((value, index))) if value <= now => {
                        heap.pop();
                        out.push(index);
                    }
                    _ => break,
                }
            }
        }
    }

    /// Files a candidate that is not done under what holds it.
    pub(super) fn file(&mut self, index: u32, verdict: Verdict) {
        match verdict {
            Verdict::Done => {}
            Verdict::Clock { clock, value } => self.waiting[clock].push(Reverse((value, index))),
            Verdict::Shared => self.held.push(index),
        }
    }
}
