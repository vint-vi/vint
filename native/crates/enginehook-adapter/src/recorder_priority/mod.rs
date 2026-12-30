//! Seam `policy/recorder-priority`: the title's five recording workers and its
//! render thread run at the priority of its job workers. The title makes the
//! recorders two steps lower, the lowest of the frame's threads; on the console
//! each group had its own processors and the order never mattered, on a PC
//! they stand in a list, ready, without a processor (3.2 ms a frame each,
//! measured). Once they are raised the render thread, one step below, is the
//! one pushed off while it hands their lists on (0.9 to 1.8 ms a frame).
//!
//! The title's create runs first, unchanged, with its own arguments; the
//! thread it answers then gets the row's value when it stands lower. Never
//! lowered, and never above the row's: the title's audio threads stay above.
//!
//! Each kind on unless the settings file says `recorders_priority = off` or
//! `render_priority = off` (the contract's "Switch"): then its row is not
//! installed and that call of the title does not change.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering::Relaxed};

use enginehook_telemetry::{count, counters};

pub use install::{audit, install, install_table};

/// Seam of the calls.
pub const SEAM: &str = "policy/recorder-priority";

counters! {
    // A recorder made by the title got the job workers' priority.
    pub RAISED = "recorder-priority/raised";
    // The render thread did.
    pub RENDER = "recorder-priority/render-raised";
}

/// A kind of thread the seam raises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Thread {
    Recorder,
    Render,
}

const KINDS: usize = 2;

/// The kinds of thread to raise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Raise {
    pub recorders: bool,
    pub render: bool,
}

impl Raise {
    fn names(self, thread: Thread) -> bool {
        match thread {
            Thread::Recorder => self.recorders,
            Thread::Render => self.render,
        }
    }
}

/// The title's two thread helpers, of one form: function, argument, stack,
/// priority, processors (a mask, or a number for the render thread's), name,
/// last. They answer the thread's handle, or -1.
type Create = extern "system" fn(usize, usize, u32, i32, u32, u32, u32) -> isize;

/// The title's helper of each kind's call and the priority to give, set by
/// `install` before the call is redirected.
static CREATE: [AtomicUsize; KINDS] = [const { AtomicUsize::new(0) }; KINDS];
static PRIORITY: [AtomicI32; KINDS] = [const { AtomicI32::new(0) }; KINDS];

/// The priority for a thread that stands at `own`: the row's when it is
/// higher. `own` is read from the thread, not from the create's argument: the
/// title's helper may take another from its table of names. A thread whose
/// priority cannot be read answers the highest number and is left alone.
#[cfg(windows)]
fn given(own: i32, row: i32) -> Option<i32> {
    (row > own).then_some(row)
}

/// In place of the title's call that makes a thread of kind `KIND`, with its
/// arguments.
extern "system" fn create<const KIND: usize>(function: usize, argument: usize, stack: u32, priority: i32, processors: u32, name: u32, last: u32) -> isize {
    // SAFETY: the title's function, set before the call was redirected.
    let title = unsafe { std::mem::transmute::<usize, Create>(CREATE[KIND].load(Relaxed)) };
    let thread = title(function, argument, stack, priority, processors, name, last);
    #[cfg(windows)]
    if thread != -1 && thread != 0 {
        raise(KIND, thread);
    }
    thread
}

/// Gives the thread the title has just made its kind's priority.
#[cfg(windows)]
fn raise(kind: usize, thread: isize) {
    use windows_sys::Win32::System::Threading::{GetThreadPriority, SetThreadPriority};
    let recorder = kind == Thread::Recorder as usize;
    let who = if recorder { "recorders: a recording worker" } else { "render thread: it" };
    // SAFETY: the handle the title's helper has just made and answered.
    let own = unsafe { GetThreadPriority(thread as _) };
    let Some(give) = given(own, PRIORITY[kind].load(Relaxed)) else {
        tracing::info!("{who} already stands at priority {own}; left alone");
        return;
    };
    // SAFETY: as above.
    if unsafe { SetThreadPriority(thread as _, give) } == 0 {
        tracing::warn!("{who} could not be given priority {give}; it stays at {own}");
    } else if recorder {
        count!(RAISED);
        // The title makes its five in one loop: the first one says it.
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("recorders: the title made its recording workers with priority {own}; each now runs at {give}"));
    } else {
        count!(RENDER);
        tracing::info!("render thread: the title made it with priority {own}; it now runs at {give}");
    }
}
