//! Seam `policy/first-list`: the list that builds the ray tracing structures
//! is recorded first. The title puts a frame's lists in a queue in the order
//! the card gets them, and five recording workers take them in that order.
//! That one list takes 4 ms of one worker and stands at about the 34th place,
//! so it begins 3 ms after the first and every list behind it waits for it
//! to be sent.
//!
//! Only the order of recording changes: at a worker's take, under the
//! queue's own lock and once a batch, the entry goes to the front. Which list
//! a worker hands on, and the order they are sent to the card in, go by the
//! entries' own places, which are not touched.
//!
//! On in the product ([`ON`]); the measuring build turns it by the trial
//! `first-list`.

mod install;
mod ring;
#[cfg(test)]
mod tests;

#[cfg(all(windows, feature = "telemetry"))]
mod inputs;
#[cfg(all(windows, feature = "telemetry"))]
mod measure;

use std::cell::UnsafeCell;
use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};

pub use install::{audit, install, install_table};
#[cfg(all(windows, feature = "telemetry"))]
pub use measure::{COUNTERS, handed_on, list_begins, list_ended, serial_begins, serial_ended, start};
use ring::Batch;

/// Seam of the take.
pub const SEAM: &str = "policy/first-list";
/// Whether the product records the list first.
pub const ON: bool = true;

const NOT_INSTALLED: Refusal = Refusal::new("first-list-before-install");

/// The queue of the title, absolute, from the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Queue {
    /// The title's function that takes the queue's lock.
    lock: usize,
    places: usize,
    len: usize,
    read: usize,
    count: usize,
    /// The word that says how many workers the title made.
    recorders: usize,
    kind_at: usize,
    kind: u32,
}

static QUEUE: OnceLock<Queue> = OnceLock::new();

/// What the measuring build looks at beside the queue, absolute, from the
/// rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(all(windows, feature = "telemetry")), allow(dead_code))]
pub(crate) struct Watched {
    /// The title's wait of a list for more command buffers.
    parts_wait: usize,
    /// The queue's entries by place, their size, and where one holds the
    /// event the render thread waits for before it hands the list on.
    entries: usize,
    entry_stride: usize,
    entry_event_at: usize,
    /// The ray tracing globals.
    globals: usize,
    globals_len: usize,
    /// The scenes in them, the word that counts them, a scene's size.
    scenes: usize,
    scene_count: usize,
    scene_stride: usize,
    /// Where a scene holds the count and the address of its two lists.
    lists: [(usize, usize); 2],
    /// A list's record: its first word is an entity.
    list_record: usize,
    entity_kind_at: usize,
    /// Table of face set-ups.
    faces: usize,
    camera: usize,
    /// The eight buffers the processor fills for the ray tracing programs:
    /// the word that holds each one's object of copies.
    buffers: [usize; BUFFERS],
}

/// Buffers of the ray tracing programs that the list fills.
const BUFFERS: usize = 8;

static WATCHED: OnceLock<Watched> = OnceLock::new();

/// What the batch's takes have seen; touched only under the queue's lock.
struct Shared(UnsafeCell<Batch>);
// SAFETY: every access is in `take`, between the title's take of the queue's
// lock and its release by the caller.
unsafe impl Sync for Shared {}
static BATCH: Shared = Shared(UnsafeCell::new(Batch::NEW));

/// The list may go ahead only when another worker is left to record the
/// batch's earliest list: with one worker it would wait for its share of
/// command buffers and nobody would give it back.
const LEAST_RECORDERS: u32 = 2;

fn word(at: usize) -> u32 {
    // SAFETY: an aligned word of the title's image, named by a verified row.
    unsafe { (at as *const u32).read_volatile() }
}

/// In place of a recording worker's call that takes the queue's lock: takes
/// it, then puts the list in front of the next take. The worker goes on under
/// the lock, reads the next place and gives the lock back.
extern "system" fn take(lock: usize) -> usize {
    let Some(queue) = QUEUE.get() else {
        stop_with(SEAM, NOT_INSTALLED, &[("lock", hex(lock as u64))]);
    };
    // SAFETY: the title's function, `rax (rcx)`, with its own argument.
    let title = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(queue.lock) };
    let answer = title(lock);
    let (read, count) = (word(queue.read), word(queue.count));
    // SAFETY: the queue's lock is held until this thread's caller gives it
    // back: nobody else reads or writes the places or the batch.
    let (places, batch) = unsafe { (std::slice::from_raw_parts_mut(queue.places as *mut usize, queue.len), &mut *BATCH.0.get()) };
    #[cfg(all(windows, feature = "telemetry"))]
    let opened = !batch.open;
    // SAFETY: an entry in the queue is one of the title's, filled before it
    // was put there and the title's until the batch is over.
    let kind = |entry: usize| unsafe { ((entry + queue.kind_at) as *const u32).read_volatile() };
    let may = || enginehook_telemetry::ab_on!("first-list", ON) && word(queue.recorders) >= LEAST_RECORDERS;
    match ring::step(places, read, count, batch, queue.kind, kind, may) {
        #[cfg(all(windows, feature = "telemetry"))]
        Ok(step) => measure::taken(opened && batch.open, step),
        #[cfg(not(all(windows, feature = "telemetry")))]
        Ok(_) => {}
        Err(refusal) => stop_with(SEAM, refusal, &[("read", Value::U(read.into())), ("count", Value::U(count.into())), ("kind", Value::U(queue.kind.into()))]),
    }
    answer
}
