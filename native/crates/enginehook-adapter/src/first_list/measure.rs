//! Measuring build: when the list that builds the structures starts and ends
//! after its batch opens, where it was taken from, what the workers wait for
//! more command buffers, and whether the lists are still handed on in the
//! order of their places. Two trials for whole flights, each off unless the
//! run holds it on: `first-list-compare` ([`super::inputs`]) and
//! `rt-buffer-readers` ([`buffer_readers`]).
//!
//! Cost: a few plain loads and stores a take and a list; two clock reads a
//! wait for parts.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use enginehook_d3d12::measure::buffer_readers;
use enginehook_telemetry::{count, counters, stamp};

use super::ring::Step;
use super::{QUEUE, WATCHED, Watched, inputs};

counters! {
    // From the batch's first take to the list's start and to its end.
    pub STARTS = "first-list/start-after-open";
    pub ENDS = "first-list/end-after-open";
    // Moved to the front, the places passed as units; left where it was.
    pub AHEAD = "first-list/taken-ahead";
    pub LEFT = "first-list/left-in-place";
    // Waits for more command buffers: any list's, and this one's.
    pub PARTS_WAITS = "first-list/parts-waits";
    pub OWN_PARTS_WAITS = "first-list/own-parts-waits";
    // Lists that took command buffers from the common pool, these as units.
    pub POOL = "first-list/lists-with-pool-parts";
    // The render thread's hand-ons, against the places.
    pub IN_ORDER = "first-list/handed-on-in-place-order";
    pub OUT_OF_ORDER = "first-list/handed-on-out-of-order";
}

/// Copies of one of the title's buffers at most.
const COPIES: usize = 3;
/// Where a buffer's record holds its native resource.
const RECORD_RESOURCE: usize = 0x20;

/// The batch's first take.
static OPENED: AtomicU64 = AtomicU64::new(0);
/// Batches seen; the first is 1.
static BATCHES: AtomicU64 = AtomicU64::new(0);
/// The place the render thread hands on next.
static NEXT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// This worker is to copy the inputs of the batch named, before its list.
    static DUE: Cell<u64> = const { Cell::new(0) };
    static OWN: Cell<bool> = const { Cell::new(false) };
}

/// A worker's take, under the queue's lock: `fresh` for the batch's first.
pub(super) fn taken(fresh: bool, step: Step) {
    if fresh {
        OPENED.store(stamp(), Relaxed);
        BATCHES.fetch_add(1, Relaxed);
    }
    match step {
        Step::Nothing => {}
        Step::First(behind) => count!(AHEAD, behind),
        Step::Stays(behind) => {
            count!(LEFT, behind);
            let batch = BATCHES.load(Relaxed);
            if inputs::due(batch) {
                DUE.set(batch);
            }
        }
    }
}

fn wanted(kind: u32) -> bool {
    QUEUE.get().is_some_and(|queue| queue.kind == kind)
}

/// A recording worker starts the list of queue entry `entry`.
pub fn list_begins(entry: usize, kind: u32) {
    let Some(watched) = WATCHED.get() else { return };
    let batch = DUE.take();
    if batch != 0 {
        inputs::copy(watched, batch);
    }
    if buffer_readers::on() {
        watch(watched);
        buffer_readers::list_begins(kind, (entry.wrapping_sub(watched.entries) / watched.entry_stride) as u32);
    }
    if wanted(kind) {
        STARTS.add_since(OPENED.load(Relaxed));
        inputs::compare(BATCHES.load(Relaxed));
        OWN.set(true);
    }
}

/// It ended it; `parts` is the entry's word of command buffers: granted, used,
/// from the pool.
pub fn list_ended(kind: u32, parts: u32) {
    let pool = parts >> 16 & 0xFF;
    if pool != 0 {
        count!(POOL, pool);
    }
    if wanted(kind) {
        ENDS.add_since(OPENED.load(Relaxed));
        OWN.set(false);
    }
    buffer_readers::list_ends();
}

/// A list the render thread records itself: it has no place in the queue.
pub fn serial_begins(kind: u32) {
    buffer_readers::list_begins(kind, u32::MAX);
}

pub fn serial_ended() {
    buffer_readers::list_ends();
}

/// The render thread waited for the list whose event is `event`, to hand it on.
pub fn handed_on(event: usize) {
    let Some(watched) = WATCHED.get() else { return };
    // SAFETY: the queue's entries, which the render thread itself reads the
    // event from before this wait.
    let of = |place: usize| unsafe { ((watched.entries + place * watched.entry_stride + watched.entry_event_at) as *const usize).read_volatile() };
    let next = NEXT.load(Relaxed);
    let place = if event == of(0) { 0 } else { next };
    if event == of(place) {
        count!(IN_ORDER);
        NEXT.store(place + 1, Relaxed);
    } else {
        count!(OUT_OF_ORDER);
    }
}

/// In place of the title's four calls of its wait for more command buffers.
pub(super) extern "system" fn parts_wait(a: usize, b: usize, c: usize, d: usize) -> usize {
    let title = WATCHED.get().map_or(0, |watched| watched.parts_wait);
    // SAFETY: the title's function, set before the call was redirected, with
    // the call's own register arguments.
    let title = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> usize>(title) };
    let from = stamp();
    let answer = title(a, b, c, d);
    PARTS_WAITS.add_since(from);
    if OWN.get() {
        OWN_PARTS_WAITS.add_since(from);
    }
    answer
}

/// Names the live copies of the eight buffers to [`buffer_readers`].
fn watch(watched: &Watched) {
    // SAFETY: words of the title's globals and of the objects they name, made
    // before the world is drawn and kept until its settings change, which the
    // title does with no list being recorded.
    let word = |at: usize| unsafe { (at as *const usize).read_volatile() };
    let mut found = [(0usize, 0u32); COPIES * super::BUFFERS];
    let (mut count, mut key) = (0, 1usize);
    for (name, buffer) in watched.buffers.iter().enumerate() {
        let object = word(*buffer);
        for copy in 0..if object == 0 { 0 } else { COPIES } {
            let record = word(object + 8 * copy);
            let resource = if record == 0 { 0 } else { word(record + RECORD_RESOURCE) };
            if resource != 0 {
                found[count] = (resource, name as u32);
                count += 1;
                key = (key ^ resource).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    // SAFETY: the native resources of live records.
    unsafe { buffer_readers::watch(key, &found[..count]) };
}

/// Starts the two trials' writers beside `first-list-inputs.tsv`; none
/// without its trial.
pub fn start(path: PathBuf) {
    buffer_readers::start(path.with_file_name("rt-buffer-readers.tsv"));
    inputs::start(path);
}
