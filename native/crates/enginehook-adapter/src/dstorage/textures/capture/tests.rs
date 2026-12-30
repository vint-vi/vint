//! The engine's reads of one upgrade are held whole, whatever batch of its
//! ring each of them went to.

use super::*;
use crate::dstorage::title::request::{Codec, Read};

/// A request of one of the engine's submits, as the queue hands it over (the
/// queue is only named here, never read).
fn enqueue(queue: usize, offset: u64) {
    note_queue(queue as *mut Queue);
    let read = Read { codec: Codec::Zlib, offset, source_size: 16, destination: 0x1000 as *mut u8, destination_size: 16 };
    assert!(capture_read(read, std::ptr::null()));
}

#[test]
fn a_batch_that_fills_inside_an_upgrade_leaves_the_proof_to_the_next_one() {
    let mut reads = Vec::new();
    // The second submit did not fit the open batch: the engine closed it and
    // took the next one of its ring.
    let queue = captured(
        || {
            enqueue(0x100, 1);
            enqueue(0x200, 2);
            enqueue(0x200, 3);
        },
        &mut reads,
    );
    assert_eq!(queue, Ok(0x200 as *mut Queue), "the open batch's queue");
    assert_eq!(reads.iter().map(|(read, _)| read.offset).collect::<Vec<_>>(), [1, 2, 3], "no read is lost, in order");
    // Nothing of it stays for the next upgrade.
    reads.clear();
    assert_eq!(captured(|| enqueue(0x300, 4), &mut reads), Ok(0x300 as *mut Queue));
    assert_eq!(reads.len(), 1);
}

#[test]
fn an_upgrade_without_a_request_stops_by_name() {
    let mut reads = Vec::new();
    assert_eq!(captured(|| (), &mut reads), Err(READ_QUEUE));
    assert!(reads.is_empty());
    // Outside an upgrade a request is the queue's own.
    note_queue(0x100 as *mut Queue);
    assert_eq!(captured(|| (), &mut reads), Err(READ_QUEUE));
}
