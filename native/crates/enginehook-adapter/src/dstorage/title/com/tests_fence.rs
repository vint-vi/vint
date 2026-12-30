//! A texture entry's status completes only once its proof is reached; the queue's
//! references and read leases keep its objects alive across a batch.

use std::sync::atomic::{AtomicU64, Ordering};

use super::super::*;
use super::super::factory::*;
use super::super::file::*;
use super::super::queue::*;
use super::super::status::*;

use enginehook_contract::plan::LoadLane;

/// The value every queue of the fake backend passed.
pub(super) static GPU: AtomicU64 = AtomicU64::new(0);

fn fake_passed() -> Proof {
    let value = GPU.load(Ordering::Acquire);
    Proof { copy: value, direct: value, loads: [value; LoadLane::COUNT] }
}

const FAKE: Probe = Probe { reached: |proof| fake_passed().covers(proof), passed: fake_passed };

/// The proof of a buffer load at `value`.
fn at(value: u64) -> Proof {
    Proof::load(LoadLane::Buffers, value)
}

#[test]
fn a_landed_slot_is_not_complete_before_its_proof() {
    set_probe(FAKE);
    let status = Box::into_raw(Box::new(Status::new(4)));
    // SAFETY: a live status of ours for the whole test.
    let s = unsafe { &*status };
    // Enqueued: pending.
    s.enqueue(1);
    s.enqueue(2);
    assert!(!status_is_complete(status, 1));
    // The reads landed; a stored load is proven at 7.
    s.complete_after(1, at(7));
    // A plain read status in the same batch completes at once.
    s.complete(2);
    assert!(status_is_complete(status, 2));
    GPU.store(6, Ordering::Release);
    assert!(!status_is_complete(status, 1));
    assert_eq!(status_hresult(status, 1), E_PENDING);
    GPU.store(7, Ordering::Release);
    assert!(status_is_complete(status, 1));
    assert_eq!(status_hresult(status, 1), S_OK);
    // Complete stays complete even if the probe were read again.
    GPU.store(0, Ordering::Release);
    assert!(status_is_complete(status, 1));
    // A slot not landed never completes by the probe alone.
    s.enqueue(3);
    GPU.store(u64::MAX, Ordering::Release);
    assert!(!status_is_complete(status, 3));
    // The wave: a status behind stored loads of its queue takes the
    // queue's proof (`Queue::loaded`); without one it completes at once.
    let last = ProofCell::default();
    s.enqueue(0);
    GPU.store(8, Ordering::Release);
    crate::dstorage::title::wave::run(&[Command::Status { status, index: 0 }], &last).unwrap();
    assert!(status_is_complete(status, 0));
    last.raise(at(9));
    s.enqueue(0);
    crate::dstorage::title::wave::run(&[Command::Status { status, index: 0 }], &last).unwrap();
    assert!(!status_is_complete(status, 0));
    GPU.store(9, Ordering::Release);
    assert!(status_is_complete(status, 0));
    // SAFETY: made by `Box::into_raw` above.
    drop(unsafe { Box::from_raw(status) });
}

#[test]
fn a_stale_poller_never_completes_a_re_enqueued_slot() {
    set_probe(FAKE);
    let status = Box::into_raw(Box::new(Status::new(1)));
    // SAFETY: a live status of ours for the whole test.
    let s = unsafe { &*status };
    s.enqueue(0);
    s.complete_after(0, at(7));
    // A poller read the slot landed at proof 7 and saw it reached; before
    // its exchange another poller completes the slot and the title enqueues
    // it again.
    // (The shared probe belongs to the test above: the polls here pass
    // their own answer.)
    let seen = s.slots[0].word();
    assert!(s.slots[0].poll(|_| true, || ()));
    s.enqueue(0);
    assert!(!s.slots[0].finish(seen, || panic!("completed the new request")), "the earlier word no longer matches");
    assert_eq!(status_hresult(status, 0), E_PENDING, "the new enqueue stays pending");
    // The new batch waits for the same proof: still not the word the
    // earlier poller read (the generation moved).
    s.complete_after(0, at(7));
    assert!(!s.slots[0].finish(seen, || panic!("completed the new request")));
    // The new batch's own poll completes it.
    assert!(s.slots[0].poll(|_| true, || ()));
    assert_eq!(status_hresult(status, 0), S_OK);
    // SAFETY: made by `Box::into_raw` above.
    drop(unsafe { Box::from_raw(status) });
}

/// A plain read-only handle on a temp file holding `contents`.
fn temp_file(contents: &[u8]) -> (tempfile::TempDir, *mut File) {
    use std::io::Write as _;
    use std::os::windows::io::IntoRawHandle as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.rpf");
    std::fs::File::create(&path).unwrap().write_all(contents).unwrap();
    let handle = std::fs::File::open(&path).unwrap().into_raw_handle() as HANDLE;
    let file = File { vtbl: &FILE_VTBL, refs: AtomicU32::new(1), handle: Mutex::new(handle), reads: AtomicU32::new(0), identity: 0, path: Box::new([]) };
    (dir, Box::into_raw(Box::new(file)))
}

#[test]
fn enqueued_commands_hold_their_file_and_status_until_the_batch_ran() {
    let contents: Vec<u8> = (0..8192u32).map(|i| (i * 7 % 251) as u8).collect();
    let (_dir, file) = temp_file(&contents);
    let status = Box::into_raw(Box::new(Status::new(1)));
    let desc = QueueDesc1 { source_type: 0, capacity: 16, priority: 0, name: std::ptr::null(), options: 0 };
    let queue = Box::into_raw(Box::new(Queue::new(desc)));
    let mut destination = vec![0u8; 1000];
    let request = crate::dstorage::title::request::ConsoleRequest {
        options: 0,
        destination: destination.as_mut_ptr(),
        page_offset: 0,
        destination_size: 1000,
        file: file.cast(),
        offset: 100,
        source_size: 1000,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    };
    crate::dstorage::title::hooks::as_cpu_site(|| queue_enqueue_request(queue, &request));
    queue_enqueue_status(queue, status.cast(), 0);
    // SAFETY: both alive (each holds the engine's reference and the queue's).
    unsafe {
        assert_eq!((*file).refs.load(Ordering::Acquire), 2);
        assert_eq!((*status).refs.load(Ordering::Acquire), 2);
    }
    // The engine releases the file between enqueue and submit: the queue's
    // reference keeps it alive for the read.
    assert_eq!(file_release(file), 1);
    queue_submit(queue);
    // SAFETY: our queue, alive until its release below.
    unsafe { &*queue }.ran_all();
    assert_eq!(&destination[..], &contents[100..1100]);
    // SAFETY: the engine's reference is still held.
    unsafe {
        assert_eq!((*status).refs.load(Ordering::Acquire), 1, "the batch gave its reference back");
    }
    assert_eq!(status_hresult(status, 0), S_OK);
    assert_eq!(status_release(status), 0);
    assert_eq!(queue_release(queue), 0);
}

#[test]
fn close_while_a_read_holds_the_handle_stops_by_name() {
    let (_dir, file) = temp_file(&[1, 2, 3]);
    // SAFETY: made just above, freed at the end.
    let f = unsafe { &*file };
    let handle = f.begin_read().unwrap();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.close()));
    assert!(stopped.is_err(), "Close during a read stops");
    assert_eq!(*f.handle.lock().unwrap(), handle, "the handle was not closed");
    f.end_read();
    f.close();
    assert_eq!(f.begin_read(), Err(FILE_CLOSED));
    assert_eq!(file_release(file), 0);
}

/// The live spikes of `dstorage/batch-waits` (40-67 ms in one frame): the
/// title calls `Submit` under its global DirectStorage scope lock and learns
/// completion only from `IsComplete`. `Submit` must return while the batch's
/// read is still blocked, the status must stay pending until the read really
/// landed, and complete afterwards without another `Submit`.
#[test]
fn submit_returns_before_its_read_lands_and_the_status_completes_later() {
    use std::sync::mpsc;
    use std::time::Duration;

    let contents: Vec<u8> = (0..4096u32).map(|i| (i * 13 % 251) as u8).collect();
    let (_dir, file) = temp_file(&contents);
    let status = Box::into_raw(Box::new(Status::new(1)));
    let desc = QueueDesc1 { source_type: 0, capacity: 16, priority: 0, name: std::ptr::null(), options: 0 };
    let queue = Box::into_raw(Box::new(Queue::new(desc)));
    let mut destination = vec![0u8; 1000];
    let request = crate::dstorage::title::request::ConsoleRequest {
        options: 0,
        destination: destination.as_mut_ptr(),
        page_offset: 0,
        destination_size: 1000,
        file: file.cast(),
        offset: 200,
        source_size: 1000,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    };
    crate::dstorage::title::hooks::as_cpu_site(|| queue_enqueue_request(queue, &request));
    queue_enqueue_status(queue, status.cast(), 0);
    // SAFETY: the test's file, alive until its release below.
    let f = unsafe { &*file };
    // The worker's read cannot take the handle while this guard lives.
    let held = f.handle.lock().unwrap();
    let (returned, has_returned) = mpsc::channel();
    let at = queue as usize;
    let submitter = std::thread::spawn(move || {
        queue_submit(at as *mut Queue);
        returned.send(()).unwrap();
    });
    // A hang here is the bug: `Submit` waiting for the read it handed over.
    has_returned.recv_timeout(Duration::from_secs(10)).expect("Submit returns before its batch ran");
    submitter.join().unwrap();
    assert_eq!(status_hresult(status, 0), E_PENDING, "no completion before the read landed");
    assert!(!status_is_complete(status, 0));
    assert!(destination.iter().all(|&b| b == 0), "nothing landed yet");
    drop(held);
    // The title's synchronous scope: poll `IsComplete`, never `Submit` again.
    while !status_is_complete(status, 0) {
        std::thread::yield_now();
    }
    assert_eq!(&destination[..], &contents[200..1200]);
    // SAFETY: our queue, alive until its release below.
    unsafe { &*queue }.ran_all();
    assert_eq!(status_release(status), 0);
    assert_eq!(file_release(file), 0);
    assert_eq!(queue_release(queue), 0);
}
