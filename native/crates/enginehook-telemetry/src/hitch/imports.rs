//! Wrappers of the Windows functions the title waits, locks, sleeps and wakes
//! with, handed out in place of them at the title's import resolution. Each
//! makes the same call once and answers what it answered; a wait too short to
//! keep costs three clock reads, and on a frame thread its
//! [`phase`](crate::phase) word. The thread's last error is left as the call
//! left it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    AcquireSRWLockExclusive, CRITICAL_SECTION, EnterCriticalSection, SRWLOCK, TryAcquireSRWLockExclusive, TryEnterCriticalSection,
};

use super::chain::Kind;
use super::{ring, who};
use crate::clock;

type Handle = *mut c_void;

/// The handles of one wait that are kept, each with an event of its own.
const HANDLES: usize = 8;

/// The function behind a wrapper.
macro_rules! real {
    // Inside `unsafe`: `$place` was set to the function of this name, with
    // this signature, before the wrapper's address was handed out.
    ($place:ident: $type:ty) => {
        std::mem::transmute::<usize, $type>($place.load(Relaxed))
    };
}

static WAIT_ONE: AtomicUsize = AtomicUsize::new(0);
static WAIT_ONE_EX: AtomicUsize = AtomicUsize::new(0);
static WAIT_MANY: AtomicUsize = AtomicUsize::new(0);
static WAIT_MANY_EX: AtomicUsize = AtomicUsize::new(0);
static SLEEP: AtomicUsize = AtomicUsize::new(0);
static SET_EVENT: AtomicUsize = AtomicUsize::new(0);
static RELEASE_SEMAPHORE: AtomicUsize = AtomicUsize::new(0);
static RELEASE_MUTEX: AtomicUsize = AtomicUsize::new(0);
static MTX_LOCK: AtomicUsize = AtomicUsize::new(0);
static ALLOC: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);

/// A kept wait of the title's main thread, against its pipeline creates.
#[inline]
fn beside_creates(start: u64, end: u64) {
    if crate::roles::current() == crate::roles::Role::Main {
        crate::creates::main_waited(start, end, ring::wait_ticks());
    }
}

/// Keeps a wait on one object that answered `answer`.
#[inline]
fn waited(name: &'static str, object: Handle, answer: u32, start: u64) {
    let end = clock::ticks();
    if clock::elapsed(start, end) >= ring::wait_ticks() {
        let kind = if answer == WAIT_TIMEOUT { Kind::TimedOut } else { Kind::Wait };
        ring::long(kind, name, object as u64, 0, start, end);
        beside_creates(start, end);
    }
}

/// Keeps a wait on `count` objects: on the one that ended it, or on all of
/// them for a wait that needed all.
fn waited_many(name: &'static str, count: u32, handles: *const Handle, all: i32, answer: u32, start: u64) {
    let end = clock::ticks();
    if clock::elapsed(start, end) < ring::wait_ticks() || answer == WAIT_FAILED || count == 0 {
        return;
    }
    beside_creates(start, end);
    // SAFETY: the call before this read `count` handles here and succeeded.
    let handles = unsafe { std::slice::from_raw_parts(handles, count as usize) };
    if answer == WAIT_TIMEOUT {
        return ring::long(Kind::TimedOut, name, handles[0] as u64, 0, start, end);
    }
    if all == 0 {
        // Signalled at `answer`, abandoned at 0x80 + `answer`.
        let object = handles.get((answer & 0x7f) as usize).map_or(0, |h| *h as u64);
        return ring::long(Kind::Wait, name, object, 0, start, end);
    }
    for handle in handles.iter().take(HANDLES) {
        ring::long(Kind::Wait, name, *handle as u64, 0, start, end);
    }
}

// VINT, 2026-12-30. Observe a blocking task graph join without a new seam.
// The adapter owns the sleep marks. HLE recognises the caller and pools.
// VINT, 2026-12-31. Pool samples, signals sent on this join and the A/B switch.
type Join = ([u64; 2], [u8; 2], bool);
type JoinProbe = fn() -> Option<Join>;
static JOIN: std::sync::OnceLock<JoinProbe> = std::sync::OnceLock::new();

/// Register before the title starts. Only called on the main thread with an open trace.
pub fn observe_join(probe: JoinProbe) {
    let _ = JOIN.set(probe);
}

fn join_snapshot() -> Option<(Join, u64)> {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    if !crate::reload::on() || crate::roles::current() != crate::roles::Role::Main {
        return None;
    }
    let probe = JOIN.get()?;
    let before = clock::ticks();
    // SAFETY: preserve this thread's last error across the checked reads.
    let saved = unsafe { GetLastError() };
    let pools = probe();
    // SAFETY: restore the value saved above, before Windows sees the wait.
    unsafe { SetLastError(saved) };
    pools.map(|p| (p, clock::elapsed(before, clock::ticks())))
}

unsafe extern "system" fn wait_one(object: Handle, ms: u32) -> u32 {
    let join = if object.is_null() || object as usize == usize::MAX || ms == 0 { None } else { join_snapshot() };
    let start = clock::ticks();
    crate::phase::enter("WaitForSingleObject", start);
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(WAIT_ONE: unsafe extern "system" fn(Handle, u32) -> u32)(object, ms) };
    let end = clock::ticks();
    crate::phase::leave("WaitForSingleObject", end);
    waited("WaitForSingleObject", object, answer, start);
    if answer == WAIT_OBJECT_0 {
        who::sample(object as u64, start);
    }
    if let Some((([who, what], [from, to], enabled), probe)) = join {
        use crate::reload::{Event, Op, record};
        record(Event {
            op: Op::Join, from, to, extra: u8::from(enabled), who, what,
            a: answer.into(), b: probe, d: clock::elapsed(start, end),
        });
    }
    answer
}

unsafe extern "system" fn wait_one_ex(object: Handle, ms: u32, alertable: i32) -> u32 {
    let start = clock::ticks();
    crate::phase::enter("WaitForSingleObjectEx", start);
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(WAIT_ONE_EX: unsafe extern "system" fn(Handle, u32, i32) -> u32)(object, ms, alertable) };
    crate::phase::leave("WaitForSingleObjectEx", clock::ticks());
    waited("WaitForSingleObjectEx", object, answer, start);
    answer
}

unsafe extern "system" fn wait_many(count: u32, handles: *const Handle, all: i32, ms: u32) -> u32 {
    let start = clock::ticks();
    crate::phase::enter("WaitForMultipleObjects", start);
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(WAIT_MANY: unsafe extern "system" fn(u32, *const Handle, i32, u32) -> u32)(count, handles, all, ms) };
    crate::phase::leave("WaitForMultipleObjects", clock::ticks());
    waited_many("WaitForMultipleObjects", count, handles, all, answer, start);
    answer
}

unsafe extern "system" fn wait_many_ex(count: u32, handles: *const Handle, all: i32, ms: u32, alertable: i32) -> u32 {
    let start = clock::ticks();
    crate::phase::enter("WaitForMultipleObjectsEx", start);
    type Real = unsafe extern "system" fn(u32, *const Handle, i32, u32, i32) -> u32;
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(WAIT_MANY_EX: Real)(count, handles, all, ms, alertable) };
    crate::phase::leave("WaitForMultipleObjectsEx", clock::ticks());
    waited_many("WaitForMultipleObjectsEx", count, handles, all, answer, start);
    answer
}

unsafe extern "system" fn sleep(ms: u32) {
    let start = clock::ticks();
    crate::phase::enter("Sleep", start);
    // SAFETY: the caller's own call.
    unsafe { real!(SLEEP: unsafe extern "system" fn(u32))(ms) };
    let end = clock::ticks();
    crate::phase::leave("Sleep", end);
    crate::frame_cpu::slept(start, end);
    if clock::elapsed(start, end) >= ring::wait_ticks() {
        ring::long(Kind::Sleep, "Sleep", 0, u64::from(ms), start, end);
    }
}

// The wake-ups are kept before the call: the waiter may run before it returns.

unsafe extern "system" fn set_event(event: Handle) -> i32 {
    ring::signal(Kind::Signal, "", event as u64, 0);
    // SAFETY: the caller's own call.
    unsafe { real!(SET_EVENT: unsafe extern "system" fn(Handle) -> i32)(event) }
}

unsafe extern "system" fn release_semaphore(semaphore: Handle, count: i32, previous: *mut i32) -> i32 {
    ring::signal(Kind::Signal, "", semaphore as u64, 0);
    // SAFETY: the caller's own call.
    unsafe { real!(RELEASE_SEMAPHORE: unsafe extern "system" fn(Handle, i32, *mut i32) -> i32)(semaphore, count, previous) }
}

unsafe extern "system" fn release_mutex(mutex: Handle) -> i32 {
    ring::signal(Kind::Signal, "", mutex as u64, 0);
    // SAFETY: the caller's own call.
    unsafe { real!(RELEASE_MUTEX: unsafe extern "system" fn(Handle) -> i32)(mutex) }
}

unsafe extern "system" fn enter_section(section: *mut CRITICAL_SECTION) {
    let mut start = 0;
    // SAFETY: the caller's section; a taken `try` is the same acquisition.
    unsafe {
        if TryEnterCriticalSection(section) == 0 {
            start = clock::ticks();
            EnterCriticalSection(section);
        }
    }
    ring::locked("EnterCriticalSection", section as usize, start);
}

unsafe extern "system" fn acquire_lock(lock: *mut SRWLOCK) {
    let mut start = 0;
    // SAFETY: the caller's lock; a taken `try` is the same acquisition.
    unsafe {
        if TryAcquireSRWLockExclusive(lock) == 0 {
            start = clock::ticks();
            AcquireSRWLockExclusive(lock);
        }
    }
    ring::locked("AcquireSRWLockExclusive", lock as usize, start);
}

unsafe extern "system" fn mtx_lock(mutex: *mut c_void) -> i32 {
    let start = clock::ticks();
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(MTX_LOCK: unsafe extern "system" fn(*mut c_void) -> i32)(mutex) };
    ring::locked("std::mutex", mutex as usize, start);
    answer
}

unsafe extern "system" fn alloc(at: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void {
    let start = clock::ticks();
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(ALLOC: unsafe extern "system" fn(*mut c_void, usize, u32, u32) -> *mut c_void)(at, size, kind, protect) };
    memory("VirtualAlloc", size, start);
    answer
}

unsafe extern "system" fn free(at: *mut c_void, size: usize, kind: u32) -> i32 {
    let start = clock::ticks();
    // SAFETY: the caller's own call.
    let answer = unsafe { real!(FREE: unsafe extern "system" fn(*mut c_void, usize, u32) -> i32)(at, size, kind) };
    memory("VirtualFree", size, start);
    answer
}

/// Keeps a long memory call with its size as the id.
fn memory(name: &'static str, size: usize, start: u64) {
    let end = clock::ticks();
    if clock::elapsed(start, end) >= ring::span_ticks() {
        ring::long(Kind::Span, name, size as u64, 0, start, end);
    }
}

/// The wrapper for `name`, which stands for the function at `address`; a name
/// with none gets `address` back.
pub(super) fn wrap(name: &str, address: usize) -> usize {
    let (place, wrapper): (Option<&AtomicUsize>, usize) = match name {
        "WaitForSingleObject" => (Some(&WAIT_ONE), wait_one as *const () as usize),
        "WaitForSingleObjectEx" => (Some(&WAIT_ONE_EX), wait_one_ex as *const () as usize),
        "WaitForMultipleObjects" => (Some(&WAIT_MANY), wait_many as *const () as usize),
        "WaitForMultipleObjectsEx" => (Some(&WAIT_MANY_EX), wait_many_ex as *const () as usize),
        "Sleep" => (Some(&SLEEP), sleep as *const () as usize),
        "SetEvent" => (Some(&SET_EVENT), set_event as *const () as usize),
        "ReleaseSemaphore" => (Some(&RELEASE_SEMAPHORE), release_semaphore as *const () as usize),
        "ReleaseMutex" => (Some(&RELEASE_MUTEX), release_mutex as *const () as usize),
        "EnterCriticalSection" => (None, enter_section as *const () as usize),
        "AcquireSRWLockExclusive" => (None, acquire_lock as *const () as usize),
        "_Mtx_lock" => (Some(&MTX_LOCK), mtx_lock as *const () as usize),
        "VirtualAlloc" => (Some(&ALLOC), alloc as *const () as usize),
        "VirtualFree" => (Some(&FREE), free as *const () as usize),
        _ => return address,
    };
    let first = place.map_or(address, |place| place.compare_exchange(0, address, Relaxed, Relaxed).err().unwrap_or(address));
    // Every library that exports a wait forwards to one function; a memory
    // call may be served by two different ones, and the second is not timed.
    if first != 0 && first != address && name.starts_with("Virtual") {
        return address;
    }
    wrapper
}
