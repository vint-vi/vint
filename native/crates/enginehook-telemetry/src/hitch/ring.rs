//! The per-thread event rings and the table of lock holders.
//!
//! A ring has one writer, its thread; the reader copies entries while they may
//! be overwritten and drops those whose sequence number changed. Recording
//! never waits and never allocates after a thread's first event. A ring whose
//! thread ended goes to the next new thread: each entry carries its thread.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}, fence};
use std::sync::{Mutex, PoisonError};

use super::chain::{Event, Kind, NO_CPU, Thread};
use super::{SPAN_NS, WAIT_NS};
use crate::clock;

/// Events a ring holds (64 bytes each, committed as they are first used).
pub(super) const ENTRIES: usize = 8192;

/// Name address, name length | kind << 16 | processor << 24 | thread << 32, object, value,
/// start, end, cycles, and the entry's number + 1 (0 while it is written).
#[repr(C, align(64))]
struct Slot([AtomicU64; 8]);

pub(super) struct Ring {
    head: AtomicU64,
    used: AtomicBool,
    slots: Box<[Slot]>,
}

static RINGS: Mutex<Vec<&'static Ring>> = Mutex::new(Vec::new());

/// [`SPAN_NS`] and [`WAIT_NS`] in ticks; a 3 GHz clock until it is measured.
static SPAN_TICKS: AtomicU64 = AtomicU64::new(SPAN_NS * 3);
static WAIT_TICKS: AtomicU64 = AtomicU64::new(WAIT_NS * 3);

pub(super) fn set_rate(ticks_per_ns: f64) {
    SPAN_TICKS.store((SPAN_NS as f64 * ticks_per_ns) as u64, Relaxed);
    WAIT_TICKS.store((WAIT_NS as f64 * ticks_per_ns) as u64, Relaxed);
}

#[inline]
pub(super) fn span_ticks() -> u64 {
    SPAN_TICKS.load(Relaxed)
}

#[inline]
pub(super) fn wait_ticks() -> u64 {
    WAIT_TICKS.load(Relaxed)
}

/// The calling thread's ring; handed back when the thread ends.
struct Own(Cell<Option<&'static Ring>>);

impl Drop for Own {
    fn drop(&mut self) {
        if let Some(ring) = self.0.get() {
            ring.used.store(false, Release);
        }
    }
}

thread_local! {
    static OWN: Own = const { Own(Cell::new(None)) };
}

impl Ring {
    pub(super) fn new() -> Self {
        // SAFETY: a `Slot` is eight atomics, for which all zeroes is a value.
        let slots = unsafe { Box::<[Slot]>::new_zeroed_slice(ENTRIES).assume_init() };
        Self { head: AtomicU64::new(0), used: AtomicBool::new(true), slots }
    }

    /// Appends one event of thread `tid`. The ring's one writer only.
    #[inline]
    pub(super) fn push(&self, tid: u32, e: &Event) {
        let n = self.head.load(Relaxed);
        let Slot(s) = &self.slots[n as usize % ENTRIES];
        s[7].store(0, Relaxed);
        fence(Release);
        s[0].store(e.name.as_ptr() as u64, Relaxed);
        s[1].store(e.name.len() as u64 & 0xffff | (e.kind as u64) << 16 | u64::from(e.cpu) << 24 | u64::from(tid) << 32, Relaxed);
        s[2].store(e.object, Relaxed);
        s[3].store(e.value, Relaxed);
        s[4].store(e.start, Relaxed);
        s[5].store(e.end, Relaxed);
        s[6].store(e.cycles, Relaxed);
        s[7].store(n + 1, Release);
        self.head.store(n + 1, Release);
    }

    /// The events that ended at or after TSC `since`, oldest first, and the
    /// moment before which events were overwritten (0: `since` was reached).
    pub(super) fn read(&self, since: u64) -> (Vec<(u32, Event)>, u64) {
        let head = self.head.load(Acquire);
        let mut out = Vec::new();
        let mut lapped = 0;
        for n in (0..head).rev() {
            let Slot(s) = &self.slots[n as usize % ENTRIES];
            let before = s[7].load(Acquire);
            let w: [u64; 7] = std::array::from_fn(|i| s[i].load(Relaxed));
            fence(Acquire);
            if before != n + 1 || s[7].load(Relaxed) != before {
                lapped = out.last().map_or(u64::MAX, |(_, e): &(u32, Event)| e.end);
                break;
            }
            if w[5] < since {
                break;
            }
            // SAFETY: `push` stored the parts of a `&'static str`, and the
            // sequence number says all seven words are of one push.
            let name: &'static str = unsafe {
                std::str::from_utf8_unchecked(std::slice::from_raw_parts(w[0] as *const u8, (w[1] & 0xffff) as usize))
            };
            let (kind, cpu) = (Kind::from_code((w[1] >> 16) as u8), (w[1] >> 24) as u8);
            out.push(((w[1] >> 32) as u32, Event { kind, name, object: w[2], value: w[3], start: w[4], end: w[5], cycles: w[6], cpu }));
        }
        out.reverse();
        (out, lapped)
    }
}

#[cold]
fn claim(own: &Own) -> &'static Ring {
    let mut rings = RINGS.lock().unwrap_or_else(PoisonError::into_inner);
    let free = rings.iter().copied().find(|r| r.used.compare_exchange(false, true, Acquire, Relaxed).is_ok());
    let ring = free.unwrap_or_else(|| {
        let ring: &'static Ring = Box::leak(Box::new(Ring::new()));
        rings.push(ring);
        ring
    });
    own.0.set(Some(ring));
    ring
}

#[inline]
fn push(e: &Event) {
    // A thread past its destructors loses the event.
    let _ = OWN.try_with(|own| own.0.get().unwrap_or_else(|| claim(own)).push(crate::perf::thread_id(), e));
}

/// CPU cycles of the calling thread so far (0: not known).
fn cycles() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::GetCurrentThread;
        use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
        let mut cycles = 0u64;
        // SAFETY: the calling thread's pseudo handle and a live out pointer.
        if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } != 0 {
            return cycles;
        }
    }
    0
}

/// The logical processor the calling thread is on (a register read, no
/// system call).
fn cpu() -> u8 {
    #[cfg(windows)]
    {
        // SAFETY: takes nothing and changes nothing.
        let cpu = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() };
        return u8::try_from(cpu).unwrap_or(NO_CPU);
    }
    #[cfg(not(windows))]
    NO_CPU
}

/// An event that starts and ends now, with nothing asked of the system.
#[inline]
pub(super) fn signal(kind: Kind, name: &'static str, object: u64, value: u64) {
    let now = clock::ticks();
    push(&Event { kind, name, object, value, start: now, end: now, cycles: 0, cpu: cpu() });
}

/// The calling thread's CPU time, as a mark at TSC `at`.
pub(super) fn mark(at: u64) {
    push(&Event { kind: Kind::Mark, name: "", object: 0, value: 0, start: at, end: at, cycles: cycles(), cpu: cpu() });
}

/// An event the caller found long enough. Changes no last error.
#[cold]
#[inline(never)]
pub(super) fn long(kind: Kind, name: &'static str, object: u64, value: u64, start: u64, end: u64) {
    #[cfg(windows)]
    // SAFETY: a thread-local value.
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    push(&Event { kind, name, object, value, start, end, cycles: cycles(), cpu: cpu() });
    #[cfg(windows)]
    // SAFETY: as above.
    unsafe {
        windows_sys::Win32::Foundation::SetLastError(error);
    }
}

/// Keeps `e` when it lasted long enough for its kind.
#[inline]
pub(super) fn keep(e: Event) {
    let least = if e.kind.is_wait() { wait_ticks() } else { span_ticks() };
    if clock::elapsed(e.start, e.end) >= least {
        long(e.kind, e.name, e.object, e.value, e.start, e.end);
    }
}

/// Lock address bits (low half) and the thread that took it last (high half):
/// one place per hash, the newest lock wins.
#[cfg(all(windows, target_arch = "x86_64"))]
#[repr(align(64))]
struct Holder(AtomicU64);
#[cfg(all(windows, target_arch = "x86_64"))]
const HOLDERS: usize = 8192;
#[cfg(all(windows, target_arch = "x86_64"))]
static HELD: [Holder; HOLDERS] = [const { Holder(AtomicU64::new(0)) }; HOLDERS];

#[cfg(all(windows, target_arch = "x86_64"))]
#[inline]
fn holder(lock: usize) -> (&'static AtomicU64, u64) {
    let key = (lock >> 3) as u32;
    (&HELD[(key.wrapping_mul(0x9e37_79b1) >> 19) as usize].0, u64::from(key))
}

/// A lock that keeps no holder of its own (the title's) was taken by the
/// calling thread after waiting from TSC `start` (0: it was free).
#[cfg(all(windows, target_arch = "x86_64"))]
pub(super) fn locked(name: &'static str, lock: usize, start: u64) {
    let (cell, key) = holder(lock);
    if start != 0 {
        let end = clock::ticks();
        if clock::elapsed(start, end) >= wait_ticks() {
            // The place still names who held the lock before this thread.
            let before = cell.load(Relaxed);
            let from = if before & 0xffff_ffff == key { before >> 32 } else { 0 };
            long(Kind::Lock, name, lock as u64, from, start, end);
        }
    }
    cell.store(key | u64::from(crate::perf::thread_id()) << 32, Relaxed);
}

/// The events of every thread that ended at or after `since`, one [`Thread`]
/// per thread id.
pub(super) fn threads(since: u64) -> Vec<Thread> {
    let rings: Vec<&'static Ring> = RINGS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut out: Vec<Thread> = Vec::new();
    for ring in rings {
        let (events, lapped) = ring.read(since);
        for (tid, event) in events {
            match out.iter_mut().rev().find(|t| t.tid == tid) {
                Some(thread) => thread.events.push(event),
                None => out.push(Thread { tid, events: vec![event], lapped }),
            }
        }
    }
    out
}
