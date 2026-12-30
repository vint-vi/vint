//! Where the short waits come from: the call chain of one in [`ONE_IN`] of
//! each thread's waits that end soon. Thousands of them in one frame are a
//! lock handed from thread to thread, and its event does not say which lock.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;

use super::ring;
use super::text::ONE_IN;
use crate::clock;

/// A wait of more than this many times the shortest kept one is not a
/// hand-over but a thread without work.
const SHORT: u64 = 10;
const FRAMES: usize = 14;
/// Samples remembered, some seconds of them.
const HELD: usize = 4096;
/// Chains listed per late frame.
const LISTED: usize = 8;

struct Sample {
    at: u64,
    object: u64,
    frames: [usize; FRAMES],
}

static SAMPLES: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

thread_local! {
    static SEEN: Cell<u32> = const { Cell::new(0) };
}

/// The calling thread waited on `object` from TSC `start` until now.
#[inline]
pub(super) fn sample(object: u64, start: u64) {
    let took = clock::elapsed(start, clock::ticks());
    if took >= ring::wait_ticks() && took < SHORT * ring::wait_ticks() {
        note(object);
    }
}

#[cold]
#[inline(never)]
fn note(object: u64) {
    // A thread past its destructors is not looked into.
    let seen = SEEN.try_with(|seen| seen.replace(seen.get().wrapping_add(1))).unwrap_or(1);
    if seen % ONE_IN != 0 {
        return;
    }
    let mut frames = [0usize; FRAMES];
    // SAFETY: room for `FRAMES` addresses; walks the calling thread's stack.
    unsafe { RtlCaptureStackBackTrace(1, FRAMES as u32, frames.as_mut_ptr().cast(), std::ptr::null_mut()) };
    // Never waits: a sample more or less says the same.
    let Ok(mut held) = SAMPLES.try_lock() else { return };
    if held.len() == HELD {
        held.pop_front();
    }
    held.push_back(Sample { at: clock::ticks(), object, frames });
}

/// The samples of `[begin, end)` by object and chain, most first.
pub(super) fn between(begin: u64, end: u64) -> Vec<(usize, u64, Vec<usize>)> {
    let mut out: Vec<(usize, u64, Vec<usize>)> = Vec::new();
    let held = SAMPLES.lock().unwrap_or_else(PoisonError::into_inner);
    for s in held.iter().filter(|s| s.at >= begin && s.at < end) {
        let frames = s.frames.split(|pc| *pc == 0).next().unwrap_or_default();
        match out.iter_mut().find(|(_, object, chain)| *object == s.object && chain == frames) {
            Some((n, ..)) => *n += 1,
            None => out.push((1, s.object, frames.to_vec())),
        }
    }
    drop(held);
    out.sort_by_key(|(n, ..)| std::cmp::Reverse(*n));
    out.truncate(LISTED);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wait_in_sixteen_is_told_with_where_it_came_from() {
        let begin = clock::ticks();
        for _ in 0..2 * ONE_IN {
            // One and a half times the shortest kept wait, and one too long.
            sample(0x5a5a, clock::ticks().wrapping_sub(ring::wait_ticks() * 3 / 2));
            sample(0x5a5b, clock::ticks().wrapping_sub(ring::wait_ticks() * 1000));
        }
        let found = between(begin, clock::ticks() + 1);
        let mine: Vec<_> = found.iter().filter(|(_, object, _)| *object == 0x5a5a).collect();
        assert_eq!(mine.iter().map(|(n, ..)| n).sum::<usize>(), 2);
        assert!(mine[0].2.len() > 2, "{mine:?}");
        assert!(!found.iter().any(|(_, object, _)| *object == 0x5a5b));
        assert!(between(0, begin).iter().all(|(_, object, _)| *object != 0x5a5a));
    }
}
