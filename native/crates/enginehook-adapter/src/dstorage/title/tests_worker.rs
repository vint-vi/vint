//! The queue worker: `Submit` never waits, batches run in `Submit` order, a
//! finished batch frees its room and its references, and a residency change
//! waits only for texture producers.

use std::sync::atomic::Ordering;

use enginehook_contract::proof::Proof;

use crate::dstorage::title::com::{Command, Queue, QueueDesc1, Status};
use crate::dstorage::title::status_word::State;
use super::*;

fn desc(capacity: u16) -> QueueDesc1 {
    QueueDesc1 { source_type: 0, capacity, priority: 2, name: c"test-worker".as_ptr().cast(), options: 1 }
}

fn status_command(s: &Status, index: u32) -> Command {
    s.enqueue(index);
    s.add_ref();
    Command::Status { status: s, index }
}

#[test]
fn a_batch_without_texture_completes_on_the_worker_and_frees_its_room() {
    let q = Box::new(Queue::new(desc(8)));
    let s = Box::into_raw(Box::new(Status::new(2)));
    // SAFETY: a live status of this test.
    let s_ref = unsafe { &*s };
    {
        let mut pending = q.pending.lock().unwrap();
        pending.commands.push(status_command(s_ref, 0));
        pending.entries = 1;
    }
    q.submit_batch();
    // The title's poll: `IsComplete` until the worker completed the marker.
    while s_ref.hresult(0) != crate::dstorage::title::com::S_OK {
        std::thread::yield_now();
    }
    q.ran_all();
    assert_eq!(q.pending.lock().unwrap().in_flight, 0, "the finished batch freed its room");
    assert_eq!(s_ref.refs.load(Ordering::Acquire), 1, "the batch gave its reference back");
    drop(q);
    // SAFETY: `s` came from `Box::into_raw`, and the queue that used it is gone (its reference was
    // given back).
    drop(unsafe { Box::from_raw(s) });
}

#[test]
fn batches_run_in_submit_order() {
    let q = Box::new(Queue::new(desc(64)));
    let s = Box::into_raw(Box::new(Status::new(16)));
    // SAFETY: a live status of this test.
    let s_ref = unsafe { &*s };
    let worker = q.worker.get_or_init(|| Worker::start(&q)).clone();
    let mut last = 0;
    for i in 0..16 {
        // Each batch raises the proof it leaves behind; a status after
        // it completes behind the newest one, which needs the earlier batch.
        let commands = vec![Command::Loaded { proof: Proof::copy(u64::from(i) + 1) }, status_command(s_ref, i)];
        q.pending.lock().unwrap().in_flight += 1;
        last = worker.push(Batch { commands, entries: 1, submitted: 0 });
    }
    worker.wait(last);
    assert_eq!(q.loaded.read(), Proof::copy(16), "every batch ran");
    for i in 0..16usize {
        // Batch `i` saw the proofs of batches `0..=i` only: run in order.
        assert_eq!(s_ref.slots[i].state(), State::Landed(Proof::copy(i as u64 + 1)), "batch {i}");
    }
    assert_eq!(q.pending.lock().unwrap().in_flight, 0);
    assert_eq!(s_ref.refs.load(Ordering::Acquire), 1);
    drop(q);
    // SAFETY: `s` came from `Box::into_raw`, and the queue that used it is gone (its reference was
    // given back).
    drop(unsafe { Box::from_raw(s) });
}
