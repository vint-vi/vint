//! Seam `policy/early-submit`: a list the title's render thread hands on
//! goes to the submit thread at once. The title puts a handed list aside in
//! a group and sends the group only at a list with its own flag (or at 32
//! entries, which the game never reaches), so finished lists wait for a later
//! one and the card has nothing to do.
//!
//! The title's hand-on runs first, unchanged; then, when entries are in the
//! group, the title's own send is called with the title's own group. Order,
//! waits and signals stay the title's.
//!
//! Off unless the settings file says `early_submit = on` (the contract's
//! "Switch"): then the row is not installed and no byte of the title changes.
//! The measuring build installs it also when off, to turn it within a run
//! (A/B trial `lists-sent-early`).

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use enginehook_telemetry::{count, counters};

pub use install::{audit, install, install_table};

/// Seam of the call.
pub const SEAM: &str = "policy/early-submit";

counters! {
    // Lists the render thread handed on.
    pub HANDED = "early-submit/handed";
    // Groups sent here, after a hand-on the title did not send at.
    pub SENT = "early-submit/sent";
}

/// The title's hand-on: the list's record in `rcx`.
type HandOn = extern "system" fn(usize, usize, usize, usize) -> usize;
/// The title's send: the group, a word for the token, a third it passes on.
type Send = extern "system" fn(usize, *mut u64, usize) -> i64;

/// The title's two functions, its group and the group's two counters, set by
/// `install` before the call is redirected.
static HAND_ON: AtomicUsize = AtomicUsize::new(0);
static SEND: AtomicUsize = AtomicUsize::new(0);
static GROUP: AtomicUsize = AtomicUsize::new(0);
static SENT_AT: AtomicUsize = AtomicUsize::new(0);
static PUT_AT: AtomicUsize = AtomicUsize::new(0);
/// The setting.
static ON: AtomicBool = AtomicBool::new(false);

/// The entries in the title's group: put less sent, both below 256.
///
/// # Safety
/// `group` is the title's group and the two offsets are its counters.
unsafe fn waiting(group: usize) -> u32 {
    // SAFETY: by contract; aligned 32-bit words the calling thread alone writes.
    let (sent, put) = unsafe { (((group + SENT_AT.load(Relaxed)) as *const u32).read_volatile(), ((group + PUT_AT.load(Relaxed)) as *const u32).read_volatile()) };
    put.wrapping_sub(sent) & 0xFF
}

/// In place of the walk's call of the hand-on, with its registers.
extern "system" fn hand_on(a: usize, b: usize, c: usize, d: usize) -> usize {
    let group = GROUP.load(Relaxed);
    // SAFETY: the title's group, set before the call was redirected.
    #[cfg(all(windows, feature = "telemetry"))]
    let (before, ran, from) = (unsafe { waiting(group) }, crate::record_phases::render_on_cpu(), enginehook_telemetry::stamp());
    // SAFETY: the title's functions, set before the call was redirected.
    let (title, send) = unsafe { (std::mem::transmute::<usize, HandOn>(HAND_ON.load(Relaxed)), std::mem::transmute::<usize, Send>(SEND.load(Relaxed))) };
    let answer = title(a, b, c, d);
    count!(HANDED);
    let on = enginehook_telemetry::ab_on!("lists-sent-early", ON.load(Relaxed));
    // SAFETY: the title's group, set before the call was redirected.
    if on && unsafe { waiting(group) } != 0 {
        let mut token = 0u64;
        send(group, &mut token, 0);
        count!(SENT);
    }
    // One line of a traced frame (`record-trace.tsv`): the entries put aside
    // before and after this hand-on, and the processor time it took.
    #[cfg(all(windows, feature = "telemetry"))]
    {
        let now = enginehook_telemetry::stamp();
        let ran = crate::record_phases::render_on_cpu().saturating_sub(ran);
        // SAFETY: as above.
        crate::record_phases::handed(before.into(), unsafe { waiting(group) }.into(), from, now, ran);
    }
    answer
}
