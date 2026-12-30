//! The long waits for a lock, each with the thread that held the lock when
//! the wait began and the processor time that thread got during the wait: a
//! holder that ran for all of it was working in its section; one that hardly
//! ran had lost the processor (or slept) with the lock in its hands.
//!
//! The holder's processor time is read from the system before the waiter
//! blocks (every wait: which one will be long is not known then) and again
//! after a long one, and with it what the scheduler says of the holder at
//! that moment ([`Scheduled`]): on a processor, ready without one, or waiting
//! for something itself, and why. A holder that was ready and then got no
//! time had lost the processor; one that was waiting was blocked inside its
//! section. That first reading costs two system calls per contended
//! acquisition, up to about 3 us while the holder runs; the A/B switch
//! `lock-holder-time` (on by default) turns it off, to see what it costs.
//! A thread's handle is opened at the first wait behind it and kept.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

/// A wait this long is kept.
pub const LONG_NS: u64 = 200_000;

/// Waits kept between two [`long_waits`]; later ones are only counted.
const MOST: usize = 8192;

/// One wait of [`LONG_NS`] or longer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LongWait {
    /// The lock kind's name.
    pub lock: &'static str,
    /// The waiter asked for the lock shared (a reader behind a writer).
    pub shared: bool,
    /// TSC when the wait began and when the lock was taken.
    pub start: u64,
    pub end: u64,
    pub wait_ns: u64,
    pub waiter: u32,
    /// The thread that had taken the lock last alone when the wait began;
    /// 0: not known (readers held it).
    pub holder: u32,
    /// TSC ticks of processor time `holder` got during the wait; `None`: not
    /// read (no holder, the switch off, a thread that could not be opened or
    /// that had ended before the wait).
    pub holder_ran: Option<u64>,
    /// Times the lock was taken alone by others during the wait. 0: `holder`
    /// had it for the whole wait. (1 also when the holder's own acquisition
    /// was written just after the waiter read it.)
    pub passed: u32,
    /// The threads' priority levels in their class (`GetThreadPriority`).
    pub waiter_priority: i32,
    pub holder_priority: Option<i32>,
    /// What the scheduler said of `holder` when the wait began.
    pub holder_was: Option<Scheduled>,
    /// Times `holder` was given a processor during the wait.
    pub holder_switches: Option<u32>,
}

/// A thread as the scheduler has it at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scheduled {
    /// The system's thread state: 1 ready, 2 running, 3 standby (next on a
    /// processor), 5 waiting, 7 ready on another processor's list.
    pub state: u8,
    /// Why it waits, when `state` is 5 (the system's wait reason).
    pub reason: u8,
    /// Times it was given a processor so far.
    pub switches: u32,
}

impl Scheduled {
    /// `running`, `ready` (also standby and the deferred list), or
    /// `waiting:<why>`; any other state by its number.
    pub fn text(self) -> String {
        match self.state {
            2 => "running".to_owned(),
            1 | 3 | 7 => "ready".to_owned(),
            5 => {
                let why = match self.reason {
                    0 | 7 => "executive",
                    2 | 9 => "page-in",
                    4 | 11 => "sleep",
                    5 | 12 => "suspended",
                    6 | 13 => "object",
                    15 => "queue",
                    35 => "alert",
                    36 => "push-lock",
                    37 => "address",
                    other => return format!("waiting:{other}"),
                };
                format!("waiting:{why}")
            }
            other => format!("state:{other}"),
        }
    }
}

/// What the waiter itself measured.
pub(super) struct Waited {
    pub lock: &'static str,
    pub shared: bool,
    pub wait_ns: u64,
    pub start: u64,
    pub end: u64,
    pub passed: u32,
}

static KEPT: Mutex<Vec<LongWait>> = Mutex::new(Vec::new());
static LOST: AtomicU64 = AtomicU64::new(0);

/// The long waits since the last call, oldest first, and how many more were
/// not kept (more than 8192 between two calls).
pub fn long_waits() -> (Vec<LongWait>, u64) {
    let kept = std::mem::take(&mut *KEPT.lock().unwrap_or_else(PoisonError::into_inner));
    (kept, LOST.swap(0, Relaxed))
}

/// The holder as the wait begins.
pub(super) struct Watch {
    holder: u32,
    handle: usize,
    cycles: Option<u64>,
    was: Option<Scheduled>,
}

impl Watch {
    /// The calling thread is about to wait behind `holder` (0: not known).
    #[inline]
    pub(super) fn begin(holder: u32) -> Self {
        if holder == 0 || !crate::ab_on!("lock-holder-time", true) {
            return Self { holder, handle: 0, cycles: None, was: None };
        }
        let handle = sys::handle(holder);
        Self { holder, handle, was: sys::scheduled(handle), cycles: sys::cycles(handle) }
    }

    /// The wait was long.
    #[cold]
    pub(super) fn keep(self, waited: Waited) {
        let ran = self.cycles.zip(sys::cycles(self.handle)).map(|(before, now)| now.saturating_sub(before));
        // A thread that ended and got no time: the handle may be of an
        // earlier thread with the holder's id. One that ran in the wait and
        // then ended is the holder.
        let stale = ran == Some(0) && sys::ended(self.handle, self.holder);
        let wait = LongWait {
            lock: waited.lock,
            shared: waited.shared,
            start: waited.start,
            end: waited.end,
            wait_ns: waited.wait_ns,
            waiter: crate::perf::thread_id(),
            holder: self.holder,
            holder_ran: ran.filter(|_| !stale),
            passed: waited.passed,
            waiter_priority: sys::own_priority(),
            holder_priority: if stale { None } else { sys::priority(self.handle) },
            holder_was: self.was.filter(|_| !stale),
            holder_switches: self.was.filter(|_| !stale).zip(sys::scheduled(self.handle)).map(|(was, now)| now.switches.wrapping_sub(was.switches)),
        };
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() < MOST {
            kept.push(wait);
        } else {
            LOST.fetch_add(1, Relaxed);
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::{AcqRel, Acquire, Release}};

    use windows_sys::Wdk::System::Threading::NtQueryInformationThread;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, OpenThread, WaitForSingleObject};
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

    /// `THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION | SYNCHRONIZE`.
    const ACCESS: u32 = 0x0040 | 0x0800 | 0x0010_0000;
    /// `ThreadSystemThreadInformation`: one thread's record of the system's
    /// process list (0x50 bytes on x64: context switches at 0x40, state at
    /// 0x44, wait reason at 0x48, as `hitch::system` reads them there).
    const SYSTEM_THREAD: i32 = 40;
    /// `THREAD_PRIORITY_ERROR_RETURN`.
    const NO_PRIORITY: i32 = 0x7fff_ffff;

    /// Threads whose handle is kept; a thread that finds no place is not read.
    const THREADS: usize = 512;
    const TRIES: usize = 8;

    struct Known {
        tid: AtomicU32,
        handle: AtomicUsize,
    }

    static KNOWN: [Known; THREADS] = [const { Known { tid: AtomicU32::new(0), handle: AtomicUsize::new(0) } }; THREADS];

    fn open(tid: u32) -> usize {
        // SAFETY: a plain open of a thread of this process; null when refused.
        (unsafe { OpenThread(ACCESS, 0, tid) }) as usize
    }

    fn place(tid: u32) -> Option<&'static Known> {
        let first = (tid.wrapping_mul(0x9e37_79b1) >> 16) as usize;
        for n in 0..TRIES {
            let known = &KNOWN[(first + n) % THREADS];
            match known.tid.load(Acquire) {
                found if found == tid => return Some(known),
                0 => {
                    return match known.tid.compare_exchange(0, tid, AcqRel, Acquire) {
                        Ok(_) => {
                            known.handle.store(open(tid), Release);
                            Some(known)
                        }
                        Err(other) if other == tid => Some(known),
                        Err(_) => None,
                    };
                }
                _ => {}
            }
        }
        None
    }

    /// The kept handle of thread `tid`; 0: none (yet).
    #[inline]
    pub(super) fn handle(tid: u32) -> usize {
        place(tid).map_or(0, |known| known.handle.load(Acquire))
    }

    /// The processor cycles the thread of `handle` got so far.
    #[inline]
    pub(super) fn cycles(handle: usize) -> Option<u64> {
        let mut cycles = 0u64;
        // SAFETY: a handle this module opened and never closes, and a live out pointer.
        (handle != 0 && unsafe { QueryThreadCycleTime(handle as HANDLE, &mut cycles) } != 0).then_some(cycles)
    }

    /// What the scheduler says of the thread of `handle` now.
    #[inline]
    pub(super) fn scheduled(handle: usize) -> Option<super::Scheduled> {
        if handle == 0 {
            return None;
        }
        let mut record = [0u32; 20];
        // SAFETY: a handle this module opened and never closes; the record is
        // 0x50 writable bytes, the size the class answers with.
        let status = unsafe { NtQueryInformationThread(handle as HANDLE, SYSTEM_THREAD, record.as_mut_ptr().cast(), 0x50, std::ptr::null_mut()) };
        (status >= 0).then(|| super::Scheduled { switches: record[16], state: record[17] as u8, reason: record[18] as u8 })
    }

    /// Whether the thread of `handle` ended: its id may be another thread's
    /// by now, so the place gets a handle of the thread that has the id.
    pub(super) fn ended(handle: usize, tid: u32) -> bool {
        // SAFETY: as in `cycles`; a wait of no time.
        if handle == 0 || unsafe { WaitForSingleObject(handle as HANDLE, 0) } != 0 {
            return false;
        }
        if let Some(known) = place(tid) {
            // The old handle stays open: another waiter may be reading it.
            let _ = known.handle.compare_exchange(handle, open(tid), AcqRel, Acquire);
        }
        true
    }

    pub(super) fn priority(handle: usize) -> Option<i32> {
        if handle == 0 {
            return None;
        }
        // SAFETY: as in `cycles`.
        let level = unsafe { GetThreadPriority(handle as HANDLE) };
        (level != NO_PRIORITY).then_some(level)
    }

    pub(super) fn own_priority() -> i32 {
        // SAFETY: the calling thread's pseudo handle.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }
}

#[cfg(not(windows))]
mod sys {
    pub(super) fn handle(_tid: u32) -> usize {
        0
    }
    pub(super) fn cycles(_handle: usize) -> Option<u64> {
        None
    }
    pub(super) fn scheduled(_handle: usize) -> Option<super::Scheduled> {
        None
    }
    pub(super) fn ended(_handle: usize, _tid: u32) -> bool {
        false
    }
    pub(super) fn priority(_handle: usize) -> Option<i32> {
        None
    }
    pub(super) fn own_priority() -> i32 {
        0
    }
}
