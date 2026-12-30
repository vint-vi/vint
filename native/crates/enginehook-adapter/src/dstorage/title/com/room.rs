//! The room of a queue: what an enqueue does when the queue is full, and the
//! stop when nothing can ever free an entry.

use std::sync::atomic::Ordering;

use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;

use super::factory::QueueDesc1;
use super::queue::{Pending, Queue};
use crate::dstorage::SEAM_READ;

pub(super) const QUEUE_FULL: Refusal = Refusal::new("dstorage-queue-full");

/// What an enqueue of one title entry does ([`room`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::dstorage::title) enum Room {
    /// A free entry: take it.
    Take,
    /// Full, and a running batch holds entries: wait for its completion.
    Wait,
    /// Full with nothing submitted: no completion can ever free an entry.
    Full,
}

/// The enqueue decision of the DirectStorage contract (`dstorage.h`
/// `EnqueueRequest`/`EnqueueStatus`/`EnqueueSignal`: "If there are no free
/// entries in the queue, then the enqueue operation blocks until one becomes
/// available"; `DSTORAGE_QUEUE_INFO::EmptySlotCount`: an empty queue has
/// `capacity - 1` free entries, one is reserved). Entries enqueued and
/// submitted-but-unfinished both hold room.
///
/// The title creates every queue with `Options = 1` (auto-submit disabled), so
/// a full queue with nothing submitted never frees room: on the console that
/// is a hang. The title's own guard keeps a batch at most 4094 requests + 1
/// status against `Capacity = n + 63`, so [`Room::Full`] is a broken
/// invariant, refused by name with fields.
pub(in crate::dstorage::title) fn room(capacity: u16, entries: usize, in_flight: usize) -> Room {
    let usable = usize::from(capacity).saturating_sub(1);
    if entries + in_flight < usable {
        Room::Take
    } else if in_flight != 0 {
        Room::Wait
    } else {
        Room::Full
    }
}

/// A full-queue wait re-decides this often (a completion notifies at once).
pub(in crate::dstorage::title) const ROOM_SLICE_MS: u64 = 100;

/// A full-queue wait counts as work in flight ([`enginehook_contract::progress::Busy`])
/// while the batch it waits on has run for less than this: half the
/// watchdog's limit, so a stuck batch still stops by name.
pub(in crate::dstorage::title) const ROOM_BUSY_MS: u64 = enginehook_contract::watchdog::STALL_SECONDS * 1000 / 2;

/// A full-queue wait this long is counted (`dstorage/queue-full-slow`) and logged.
pub(in crate::dstorage::title) const ROOM_SLOW_MS: u64 = 16;

/// Whether a full-queue wait is work in flight: a batch is running
/// (`running` commands, since `since_ms`) and younger than [`ROOM_BUSY_MS`].
pub(in crate::dstorage::title) fn room_busy(running: u64, since_ms: u64, now_ms: u64) -> bool {
    running != 0 && now_ms.saturating_sub(since_ms) < ROOM_BUSY_MS
}

/// The state a [`QUEUE_FULL`] stop names: the queue as the title described
/// it, what holds its room, and who enqueued.
pub(super) struct FullQueue {
    queue: u64,
    desc: QueueDesc1,
    entries: usize,
    commands: usize,
    in_flight: usize,
    running: u64,
    loaded: Proof,
    oldest_ms: u64,
}

impl FullQueue {
    pub(super) fn of(queue: &Queue, pending: &Pending) -> FullQueue {
        FullQueue {
            queue: std::ptr::from_ref(queue) as u64,
            desc: queue.desc,
            entries: pending.entries,
            commands: pending.commands.len(),
            in_flight: pending.in_flight,
            running: queue.running.load(Ordering::Relaxed),
            loaded: queue.loaded.read(),
            oldest_ms: enginehook_contract::progress::now_ms().saturating_sub(pending.first_ms),
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn stop(self) -> ! {
        use enginehook_contract::refusal::{Value, hex, stop_with};
        count!(crate::dstorage::REFUSED);
        let frames = enginehook_seam::stack::title_chain_here(10);
        stop_with(
            SEAM_READ,
            QUEUE_FULL,
            &[
                ("queue", hex(self.queue)),
                ("capacity", Value::U(u64::from(self.desc.capacity))),
                ("priority", Value::I(i64::from(self.desc.priority))),
                ("source_type", Value::U(self.desc.source_type)),
                ("options", hex(self.desc.options)),
                ("pending_entries", Value::U(self.entries as u64)),
                ("pending_commands", Value::U(self.commands as u64)),
                ("in_flight_entries", Value::U(self.in_flight as u64)),
                ("running_commands", Value::U(self.running)),
                ("loads", Value::Show(&self.loaded)),
                ("oldest_pending_ms", Value::U(self.oldest_ms)),
                ("title_frames", Value::Show(&frames)),
            ],
        )
    }
}

#[cfg(test)]
#[path = "tests_room.rs"]
mod tests_room;
