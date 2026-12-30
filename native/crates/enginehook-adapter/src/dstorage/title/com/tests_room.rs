//! The full-queue decision: entries pending and running hold room, one entry
//! is reserved, a running batch's completion frees room for a waiting
//! enqueue, and the seam's own commands take none.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::super::factory::*;
use super::super::queue::*;
use super::super::room::*;
use super::super::status::*;

fn desc(capacity: u16) -> QueueDesc1 {
    QueueDesc1 { source_type: 0, capacity, priority: 2, name: c"test-room".as_ptr().cast(), options: 1 }
}

fn status_entry(q: &Queue, s: &Status, index: u32) {
    s.add_ref();
    q.push_entry(Command::Status { status: s, index });
}

#[test]
fn room_reserves_one_entry_and_counts_in_flight() {
    // An empty queue has capacity - 1 free entries.
    assert_eq!(room(4, 0, 0), Room::Take);
    assert_eq!(room(4, 2, 0), Room::Take);
    assert_eq!(room(4, 3, 0), Room::Full);
    // Submitted-but-unfinished entries hold room: wait for their completion.
    assert_eq!(room(4, 1, 2), Room::Wait);
    assert_eq!(room(4, 0, 3), Room::Wait);
    assert_eq!(room(4, 0, 2), Room::Take);
}

#[test]
fn the_title_batch_fits_its_queue() {
    // Capacity = 4096 + 63; the engine's guard allows at most 4094 requests
    // before its status entry.
    let capacity = 4096 + 63;
    assert_eq!(room(capacity, 4094, 0), Room::Take, "the status entry after a full engine batch");
    assert_eq!(room(capacity, 4095, 0), Room::Take);
}

#[test]
fn own_commands_take_no_room() {
    let q = Queue::new(desc(3));
    let s = Box::into_raw(Box::new(Status::new(4)));
    // SAFETY: a live status of this test (the queue holds its references).
    let s_ref = unsafe { &*s };
    status_entry(&q, s_ref, 0);
    status_entry(&q, s_ref, 1);
    for fence in 1..=100 {
        q.push_own(Command::Loaded { proof: Proof::copy(fence) });
    }
    let pending = q.pending.lock().unwrap();
    assert_eq!((pending.entries, pending.commands.len()), (2, 102));
    assert_eq!(room(q.desc.capacity, pending.entries, pending.in_flight), Room::Full);
    drop(pending);
    // The queue's drop gives the statuses' references back.
    drop(q);
    assert_eq!(s_ref.refs.load(Ordering::Acquire), 1);
    // SAFETY: `s` came from `Box::into_raw`, and the queue that used it is gone (its reference was
    // given back).
    drop(unsafe { Box::from_raw(s) });
}

#[test]
fn a_waiting_enqueue_takes_the_room_a_completed_batch_frees() {
    let q = Arc::new(Queue::new(desc(3)));
    let s = Box::into_raw(Box::new(Status::new(4)));
    // SAFETY: a live status of this test.
    let s_ref = unsafe { &*s };
    // A running batch holds both usable entries.
    q.pending.lock().unwrap().in_flight = 2;
    let waiter = {
        let q = Arc::clone(&q);
        let s = s as usize;
        std::thread::spawn(move || {
            // SAFETY: the test's status, alive until after the join.
            status_entry(&q, unsafe { &*(s as *const Status) }, 0);
        })
    };
    // Until the batch completes the enqueue holds no entry.
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(q.pending.lock().unwrap().entries, 0, "the enqueue waits, it never overfills");
    // The batch completed (as `queue_submit` ends it).
    q.pending.lock().unwrap().in_flight = 0;
    q.room.notify_all();
    waiter.join().unwrap();
    assert_eq!(q.pending.lock().unwrap().entries, 1);
    drop(Arc::try_unwrap(q).ok().unwrap());
    assert_eq!(s_ref.refs.load(Ordering::Acquire), 1);
    // SAFETY: `s` came from `Box::into_raw`, and the queue that used it is gone (its reference was
    // given back).
    drop(unsafe { Box::from_raw(s) });
}

#[test]
fn a_room_wait_is_busy_only_while_its_batch_runs_briefly() {
    // A running batch younger than the limit: work in flight.
    assert!(room_busy(3, 1_000, 1_000 + ROOM_BUSY_MS - 1));
    // Stuck past the limit: no longer busy, the watchdog may stop by name.
    assert!(!room_busy(3, 1_000, 1_000 + ROOM_BUSY_MS));
    // No batch running: nothing to wait on as work.
    assert!(!room_busy(0, 1_000, 1_001));
    // The limit stays under the watchdog's, so a stuck batch is still named.
    assert!(ROOM_BUSY_MS < enginehook_contract::watchdog::STALL_SECONDS * 1000);
}

#[test]
fn a_room_wait_is_listed_busy_and_survives_its_time_slices() {
    let q = Arc::new(Queue::new(desc(3)));
    let s = Box::into_raw(Box::new(Status::new(4)));
    // SAFETY: a live status of this test.
    let s_ref = unsafe { &*s };
    q.pending.lock().unwrap().in_flight = 2;
    q.running.store(2, Ordering::Relaxed);
    q.running_ms.store(enginehook_contract::progress::now_ms(), Ordering::Relaxed);
    let waiter = {
        let q = Arc::clone(&q);
        let s = s as usize;
        std::thread::spawn(move || {
            // SAFETY: the test's status, alive until after the join.
            status_entry(&q, unsafe { &*(s as *const Status) }, 0);
        })
    };
    // Longer than one slice: the wait re-decides and keeps waiting.
    std::thread::sleep(std::time::Duration::from_millis(ROOM_SLICE_MS + 50));
    assert!(enginehook_contract::progress::snapshot().busy >= 1, "the waiting enqueue holds a Busy guard");
    let mut report = String::new();
    enginehook_contract::progress::render_waits("", &mut report);
    assert!(report.contains("dstorage-queue-room"), "the wait is in the stall report: {report}");
    assert_eq!(q.pending.lock().unwrap().entries, 0, "never a timeout that unblocks");
    {
        let mut pending = q.pending.lock().unwrap();
        pending.in_flight = 0;
        q.running.store(0, Ordering::Relaxed);
    }
    q.room.notify_all();
    waiter.join().unwrap();
    assert_eq!(q.pending.lock().unwrap().entries, 1);
    drop(Arc::try_unwrap(q).ok().unwrap());
    assert_eq!(s_ref.refs.load(Ordering::Acquire), 1);
    // SAFETY: `s` came from `Box::into_raw`, and the queue that used it is gone (its reference was
    // given back).
    drop(unsafe { Box::from_raw(s) });
}
