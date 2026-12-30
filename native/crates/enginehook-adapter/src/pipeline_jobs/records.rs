//! The job record a create is queued in, and with it who runs the create. The
//! title has 32 and the recorder waits when all are out: up to a whole
//! compile, in a frame. In play each create gets a record of ours, so none is
//! waited for, and a create in one of ours goes to our threads.
//!
//! The title's count of records in flight stays right for both: its drain
//! (load and init code) waits on it.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_telemetry::count;

use super::threads;

/// The title's records.
const TITLE_RECORDS: i32 = 32;
/// The drain's mark in the count; with one record left the drain waits for
/// this give.
const LAST_OF_A_DRAIN: i32 = i32::MIN + 1;

/// The title's take, post and give, its count and the drain's event: set by
/// `install` before any byte is patched.
pub(super) static TAKE: AtomicUsize = AtomicUsize::new(0);
pub(super) static POST: AtomicUsize = AtomicUsize::new(0);
pub(super) static GIVE: AtomicUsize = AtomicUsize::new(0);
pub(super) static COUNT: AtomicUsize = AtomicUsize::new(0);
pub(super) static EVENT: AtomicUsize = AtomicUsize::new(0);

/// A job as the title lays it out; the create uses it up to `+0x27`.
#[repr(C, align(64))]
struct Record([u64; 8]);

/// The records of ours: free ones, and the addresses of those that are out.
#[derive(Default)]
pub(super) struct Records {
    free: Vec<Box<Record>>,
    out: HashSet<usize>,
}

impl Records {
    pub(super) fn take(&mut self) -> *mut c_void {
        let record = Box::into_raw(self.free.pop().unwrap_or_else(|| Box::new(Record([0; 8]))));
        self.out.insert(record.expose_provenance());
        record.cast()
    }

    /// Whether `record` is one of ours and in use.
    pub(super) fn has(&self, record: *mut c_void) -> bool {
        self.out.contains(&record.addr())
    }

    /// Whether `record` was one of ours; it is free then.
    pub(super) fn give(&mut self, record: *mut c_void) -> bool {
        let ours = self.out.remove(&record.addr());
        if ours {
            // SAFETY: made by `take` from a box, given back once (it was out).
            self.free.push(unsafe { Box::from_raw(record.cast()) });
        }
        ours
    }
}

static OURS: Mutex<Option<Records>> = Mutex::new(None);

fn ours<R>(f: impl FnOnce(&mut Records) -> R) -> R {
    f(OURS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default())
}

/// In place of the title's take in its pipeline cache's miss.
pub(super) extern "system" fn take() -> *mut c_void {
    threads::start();
    if !enginehook_d3d12::pipeline::in_play() {
        // SAFETY: the title's own take, set before the call was redirected.
        return unsafe { std::mem::transmute::<usize, extern "system" fn() -> *mut c_void>(TAKE.load(Ordering::Relaxed))() };
    }
    let record = ours(Records::take);
    // SAFETY: the title's interlocked dword in its mapped image.
    let before = unsafe { &*std::ptr::with_exposed_provenance::<AtomicI32>(COUNT.load(Ordering::Relaxed)) }.fetch_add(1, Ordering::SeqCst);
    if before >= TITLE_RECORDS {
        count!(super::NO_WAIT);
    }
    record
}

/// In place of the title's post of the filled record.
pub(super) extern "system" fn post(record: *mut c_void) {
    // SAFETY: the record of the title's pipeline cache, which it just filled.
    unsafe { crate::pipeline_deferred::posted(record.cast()) };
    if ours(|r| r.has(record)) {
        return threads::post(record.addr());
    }
    // SAFETY: the title's own post of its own record.
    unsafe { std::mem::transmute::<usize, extern "system" fn(*mut c_void)>(POST.load(Ordering::Relaxed))(record) }
}

/// In place of the title's give at the end of the create job.
pub(super) extern "system" fn give(record: *mut c_void) {
    if !ours(|r| r.give(record)) {
        // SAFETY: the title's own give of its own record.
        return unsafe { std::mem::transmute::<usize, extern "system" fn(*mut c_void)>(GIVE.load(Ordering::Relaxed))(record) };
    }
    // SAFETY: as in `take`; the event is the title's, made before any record
    // is taken and never closed while it runs.
    unsafe {
        let count = &*std::ptr::with_exposed_provenance::<AtomicI32>(COUNT.load(Ordering::Relaxed));
        if count.fetch_sub(1, Ordering::SeqCst) == LAST_OF_A_DRAIN {
            let event = *std::ptr::with_exposed_provenance::<*mut c_void>(EVENT.load(Ordering::Relaxed));
            windows_sys::Win32::System::Threading::SetEvent(event);
        }
    }
}
