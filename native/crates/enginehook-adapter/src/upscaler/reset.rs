//! The title's frame reset: its callback loop, with what each callback
//! released gone before the next one makes its own.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Instant;

use enginehook_contract::refusal::stop;

use super::SEAM;
use super::hooks::NOT_INSTALLED;
use crate::device::settle as memory;

/// Bytes of one entry of the title's list.
const ENTRY: usize = 0x20;
/// The argument (`lea rcx, [entry+8]`) and the function (`[rcx+18h]`).
const ARGUMENT_AT: usize = 8;
const FUNCTION_AT: usize = 0x20;

/// The title's callback list: the entries and their count (`i32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Callbacks {
    pub entries: usize,
    pub count: usize,
}

static CALLBACKS: OnceLock<Callbacks> = OnceLock::new();

pub(super) fn set_callbacks(callbacks: Callbacks) {
    let _ = CALLBACKS.set(callbacks);
}

/// Runs every entry in order, as the title's loop, and `after` each.
///
/// # Safety
/// `list` is the title's list (or a test's of the same shape).
pub(super) unsafe fn run_all(list: &Callbacks, mut after: impl FnMut()) {
    // SAFETY: by this function's contract; the count is read once, as there.
    let count = unsafe { (list.count as *const i32).read() };
    for index in 0..usize::try_from(count).unwrap_or(0) {
        let entry = list.entries + index * ENTRY;
        // SAFETY: an entry inside the list: its function takes `entry + 8`.
        unsafe {
            let run = ((entry + FUNCTION_AT) as *const extern "system" fn(*mut c_void)).read();
            run((entry + ARGUMENT_AT) as *mut c_void);
        }
        after();
    }
}

/// The tick's loop: called in its place on the render thread, after the
/// title's wait for its last frames.
pub extern "system" fn reset_callbacks() {
    let list = CALLBACKS.get().unwrap_or_else(|| stop(SEAM, NOT_INSTALLED));
    let Some(owner) = crate::device::owner() else {
        // No device yet: nothing is released to one.
        // SAFETY: the list the row names.
        unsafe { run_all(list, || ()) };
        return;
    };
    let started = Instant::now();
    // What the last frames released leaves first.
    let mut freed = memory::settle(owner);
    let before = memory::video_bytes(owner);
    let mut highest = before;
    // SAFETY: as above.
    unsafe {
        run_all(list, || {
            highest = highest.max(memory::video_bytes(owner));
            freed += memory::settle(owner);
        });
    }
    crate::fsr4::retire_when_quiet();
    owner.backend().allocator().give_back_written();
    const MIB: u64 = 1 << 20;
    tracing::info!(
        before_mib = before / MIB,
        highest_mib = highest / MIB,
        after_mib = memory::video_bytes(owner) / MIB,
        freed,
        left = owner.book().retiring(),
        ms = started.elapsed().as_millis() as u64,
        "reset: video memory"
    );
}

/// What was released so far in this reset leaves now
/// ([`crate::output_size`], between the old display targets and the new).
pub(crate) fn settle() {
    if let Some(owner) = crate::device::owner() {
        memory::settle(owner);
    }
}
