//! The in-flight walk: a batch never submitted and a status slot not landed
//! are pending and named; a completed slot is not.

use super::*;
use crate::dstorage::title::com::QueueDesc1;

#[test]
fn an_unsubmitted_batch_and_an_unlanded_status_are_pending() {
    let status = Box::into_raw(Box::new(Status::new(4)));
    let queue = Box::into_raw(Box::new(Queue::new(QueueDesc1 {
        source_type: 0,
        capacity: 8,
        priority: 0,
        name: c"test-queue".as_ptr().cast(),
        options: 0,
    })));
    add_status(status);
    add_queue(queue);
    // SAFETY: live objects of this test.
    let (s, q) = unsafe { (&*status, &*queue) };
    let before = count();
    s.enqueue(2);
    q.pending.lock().unwrap().commands.push(Command::Status { status, index: 2 });
    assert_eq!(count(), before + 2);
    let mut out = String::new();
    render("  ", &mut out);
    assert!(out.contains("\"test-queue\" capacity=8 closed=false: 1 command(s) (0 title entries) enqueued, never submitted"), "{out}");
    assert!(out.contains(&format!("status array={:#x} index=2", status as usize)), "{out}");
    assert!(out.contains("index=2: not landed"), "{out}");
    // Landed and complete: no longer pending.
    q.pending.lock().unwrap().commands.clear();
    s.complete(2);
    assert_eq!(count(), before);
    remove_queue(queue);
    remove_status(status);
    // SAFETY: made by `Box::into_raw` above, unlisted.
    unsafe {
        drop(Box::from_raw(queue));
        drop(Box::from_raw(status));
    }
}
