//! The other threads of the process, stopped while an entry they may be in
//! the middle of is written.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_CONTROL_AMD64, GetThreadContext, SetThreadContext};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, GetThreadId, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SET_CONTEXT, THREAD_SUSPEND_RESUME,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtGetNextThread(process: HANDLE, thread: HANDLE, access: u32, attributes: u32, flags: u32, next: *mut HANDLE) -> i32;
}

/// One holder at a time: two would stop each other.
pub(crate) static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Every other thread stands still until this is dropped. Until then the
/// holder must not allocate or take a lock: a stopped thread may have it.
pub(crate) struct Held {
    threads: Vec<(HANDLE, bool)>,
    _one: std::sync::MutexGuard<'static, ()>,
}

#[repr(C, align(16))]
struct Context(CONTEXT);

impl Held {
    /// Stops them. `None`, with all of them running, when there are more than
    /// the list has room for.
    pub(crate) fn all() -> Option<Self> {
        const ROOM: usize = 1024;
        const NO_MORE: i32 = 0x8000_001A_u32 as i32;
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut held = Self { threads: Vec::with_capacity(ROOM), _one: one };
        let mut last: HANDLE = std::ptr::null_mut();
        loop {
            let mut next: HANDLE = std::ptr::null_mut();
            let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION;
            // The list is in the order of creation: what a running thread
            // starts comes behind it, so one way through finds them all.
            // SAFETY: this process, the handle before (still open), a word.
            let status = unsafe { NtGetNextThread(GetCurrentProcess(), last, access, 0, 0, &mut next) };
            if status == NO_MORE {
                return Some(held);
            }
            if status < 0 || held.threads.len() == ROOM {
                if status >= 0 {
                    // SAFETY: the handle just made.
                    unsafe { CloseHandle(next) };
                }
                return None;
            }
            // SAFETY: an open handle with these rights. One that is ending
            // cannot be stopped and runs nothing more.
            let stopped = unsafe { GetThreadId(next) != GetCurrentThreadId() && SuspendThread(next) != u32::MAX };
            // Within the capacity: no allocation.
            held.threads.push((next, stopped));
            last = next;
        }
    }

    /// Moves on every thread that stands inside `[from, from + len)`, behind
    /// its first instruction, to the same place of the copy at `to`. `false`
    /// when one's place cannot be read or set.
    pub(crate) fn move_out(&self, from: usize, len: usize, to: usize) -> bool {
        for &(thread, _) in self.threads.iter().filter(|t| t.1) {
            // SAFETY: a plain structure the call fills.
            let mut context: Context = unsafe { std::mem::zeroed() };
            context.0.ContextFlags = CONTEXT_CONTROL_AMD64;
            // SAFETY: a stopped thread; the call waits until it stands.
            if unsafe { GetThreadContext(thread, &mut context.0) } == 0 {
                return false;
            }
            let inside = (context.0.Rip as usize).wrapping_sub(from);
            if inside == 0 || inside >= len {
                continue;
            }
            context.0.Rip = (to + inside) as u64;
            // SAFETY: as above; the copy holds the same instructions there.
            if unsafe { SetThreadContext(thread, &context.0) } == 0 {
                return false;
            }
        }
        true
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for &(thread, stopped) in &self.threads {
            // SAFETY: handles of ours; each stopped one is let go once.
            unsafe {
                if stopped {
                    ResumeThread(thread);
                }
                CloseHandle(thread);
            }
        }
    }
}
