//! `SuspendX` / `ResumeX`: the queue's PLM pause, the PC way.
//!
//! The title's one caller is the render thread's PLM task: it takes its own
//! render lock, calls `SuspendX(0)` (queue slot `0xb8`, `edx = 0`), hands the
//! PLM thread its "suspended" semaphore and blocks until resume, then calls
//! `ResumeX` (slot `0xc0`) and rebuilds its present record. Neither HRESULT is
//! read.
//!
//! A desktop queue has no GPU suspend. The native equivalent of `SuspendX` is
//! that every submission on this queue has completed: the queue's own order
//! signals its next value and the CPU waits for it (a real completion, never a
//! success answered over running work). While suspended, a submission on this
//! queue (`ExecuteCommandLists2X`, `Signal`, `PresentX`) is the named refusal
//! `submit-while-suspended`; `ResumeX` accepts submissions again.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, Result, Step};

/// The one flags word the title passes (`xor edx, edx`).
pub const SUSPEND_FLAGS: u32 = 0;

/// The bound of the suspend's CPU wait: a queue that does not finish its work
/// in this time stops by the fence wait's own name, never answers suspended.
pub const SUSPEND_DRAIN_MS: u32 = 10_000;

/// The suspend's named refusals.
pub const SUSPEND_REFUSALS: [&str; 5] = [
    "suspend-flags",
    "suspend-nested",
    "resume-not-suspended",
    "submit-while-suspended",
    "queue-drain-unported",
];

fn named(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Execute, shape }
}

/// Whether the queue is suspended: one flag, set by `SuspendX` and cleared by
/// `ResumeX`. Not a second queue state: the work itself is proved by the
/// queue's fence.
#[derive(Default)]
pub(crate) struct Suspension(AtomicBool);

impl Suspension {
    /// `SuspendX(flags)`: refuses an undocumented flags word and a nested
    /// suspend, then marks the queue suspended and runs `drain`, the queue's
    /// own signal-and-wait. A failed drain answers its own error.
    pub(super) fn suspend(&self, flags: u32, drain: impl FnOnce() -> Result<()>) -> Result<()> {
        if flags != SUSPEND_FLAGS {
            return Err(named("suspend-flags"));
        }
        if self.0.swap(true, Ordering::AcqRel) {
            return Err(named("suspend-nested"));
        }
        drain()
    }

    /// `ResumeX()`: the queue accepts submissions again; a resume with no
    /// suspend before it is `resume-not-suspended`.
    pub(super) fn resume(&self) -> Result<()> {
        if !self.0.swap(false, Ordering::AcqRel) {
            return Err(named("resume-not-suspended"));
        }
        Ok(())
    }

    /// The submission gate: one load; a suspended queue refuses by name.
    #[inline]
    pub(super) fn admit(&self) -> Result<()> {
        if self.0.load(Ordering::Acquire) {
            return Err(named("submit-while-suspended"));
        }
        Ok(())
    }
}

/// The order that cannot wait for its own work: the named refusal a
/// [`FrameOrder`](super::FrameOrder) answers when it has no fence to drain.
pub(super) fn drain_unported() -> Result<()> {
    Err(named("queue-drain-unported"))
}
