//! The threads that run the creates of play, and their queue: first asked,
//! first made, the order the title's own queue has.
//!
//! The title makes the threads, by its own thread function: the create uses
//! the title's per-thread data. It needs no job worker; the title itself
//! runs it on the asking thread for its synchronous creates. The lowest
//! priority of the title's threads (its queue 2 has it too): every thread of
//! the frame goes first.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, Once, PoisonError};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;

use super::SEAM;

const NOT_STARTED: Refusal = Refusal::new("pipeline-jobs-thread");

/// As many as the title's queue 1 has workers here: a create waits no longer
/// than before.
const THREADS: usize = 8;
/// The create puts 200 KiB on the stack; the title's workers have 350.
const STACK: u32 = 0x10_0000;
/// `THREAD_PRIORITY_LOWEST`.
const PRIORITY: i32 = -2;
/// Any processor.
const NO_CORE: i32 = -1;

/// The handle, or -1. Set by `install`.
pub(super) static CREATE: AtomicUsize = AtomicUsize::new(0);
type CreateThread = extern "system" fn(extern "system" fn(*mut c_void), *mut c_void, u32, i32, i32, u32, u32) -> isize;

/// Records that wait for a thread, by address.
#[derive(Default)]
pub(super) struct Waiting {
    records: Mutex<VecDeque<usize>>,
    posted: Condvar,
}

impl Waiting {
    pub(super) const fn new() -> Self {
        Self { records: Mutex::new(VecDeque::new()), posted: Condvar::new() }
    }

    /// Never waits for a create: the lock is held for a push or a pop.
    pub(super) fn post(&self, record: usize) {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        records.push_back(record);
        count!(super::POSTED, records.len());
        drop(records);
        self.posted.notify_one();
    }

    /// The first record; sleeps until there is one.
    pub(super) fn next(&self) -> usize {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(record) = records.pop_front() {
                return record;
            }
            records = self.posted.wait(records).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

static WAITING: Waiting = Waiting::new();

pub(super) fn post(record: usize) {
    WAITING.post(record);
}

/// Makes the threads, once: at the title's first create, while it loads.
pub(super) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // SAFETY: the title's own function, set before the call that leads
        // here was redirected; the title runs, so its threads can be made.
        let create = unsafe { std::mem::transmute::<usize, CreateThread>(CREATE.load(Ordering::Relaxed)) };
        for _ in 0..THREADS {
            if create(run, std::ptr::null_mut(), STACK, PRIORITY, NO_CORE, 0, 0) == -1 {
                stop(SEAM, NOT_STARTED);
            }
        }
    });
}

extern "system" fn run(_: *mut c_void) {
    loop {
        let record = std::ptr::with_exposed_provenance::<extern "system" fn(usize) -> bool>(WAITING.next());
        // SAFETY: a record of ours the title filled and posted: its first word
        // is the create job's entry, which takes the record and gives it back.
        unsafe { record.read()(record.addr()) };
    }
}
