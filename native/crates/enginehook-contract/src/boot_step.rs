//! What the preparation before play is doing now, for the stall report: the
//! stage, what it works on (an archive, a pass) and how far it is. Set at
//! most once per group of work, never during play. A step that begins, moves
//! or ends is progress for the watchdog ([`Signal::Convert`]), whatever the
//! stage; the same step set again is not.

use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, TryLockError};

use crate::progress::{Signal, note};

/// The stage and its source; `None` outside the preparation.
static STEP: Mutex<Option<(&'static str, String)>> = Mutex::new(None);
/// Between [`begin`] and [`end`].
static ACTIVE: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

/// Never a wait: the report runs while another thread may hold anything.
fn step() -> Option<MutexGuard<'static, Option<(&'static str, String)>>> {
    match STEP.try_lock() {
        Ok(step) => Some(step),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// `stage` starts; its source is not known yet.
pub fn begin(stage: &'static str) {
    *STEP.lock().unwrap_or_else(|e| e.into_inner()) = Some((stage, String::new()));
    DONE.store(0, Relaxed);
    TOTAL.store(0, Relaxed);
    ACTIVE.store(true, Relaxed);
    note(Signal::Convert);
}

/// The stage works on `source`, `done` of `total` (0: not counted yet).
pub fn at(source: &str, done: u64, total: u64) {
    let mut moved = DONE.swap(done, Relaxed) != done;
    moved |= TOTAL.swap(total, Relaxed) != total;
    if let Some(mut step) = step()
        && let Some((_, have)) = step.as_mut()
        && have != source
    {
        source.clone_into(have);
        moved = true;
    }
    if moved {
        note(Signal::Convert);
    }
}

/// Whether the preparation runs now.
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

/// The preparation is over: the title's own time without progress starts here.
pub fn end() {
    *STEP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Before the flag goes: the time without work starts from here.
    note(Signal::Convert);
    ACTIVE.store(false, Relaxed);
}

/// One line on the current step, prefixed with `lead`; nothing outside the
/// preparation.
#[cold]
pub fn render(lead: &str, out: &mut String) {
    let Some(step) = step() else {
        let _ = writeln!(out, "{lead}being changed");
        return;
    };
    if let Some((stage, source)) = step.as_ref() {
        let source = if source.is_empty() { "-" } else { source };
        let _ = writeln!(out, "{lead}{stage}: {source}, {} of {}", DONE.load(Relaxed), TOTAL.load(Relaxed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ONE: Mutex<()> = Mutex::new(());

    /// One test: the step and the counter are process state.
    #[test]
    fn a_step_that_moves_is_progress_and_one_set_again_is_not() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let noted = |f: &dyn Fn()| {
            let before = crate::progress::snapshot().get(Signal::Convert);
            f();
            crate::progress::snapshot().get(Signal::Convert) - before
        };
        assert_eq!(noted(&|| begin("Shaders")), 1);
        assert_eq!(noted(&|| at("All shaders", 0, 9)), 1);
        assert_eq!(noted(&|| at("All shaders", 1, 9)), 1);
        assert_eq!(noted(&|| at("All shaders", 1, 9)), 0, "a poll of a step that stands still");
        assert_eq!(noted(&|| at("Mesh shaders", 1, 9)), 1);
        assert_eq!(noted(&end), 1);
    }

    #[test]
    fn the_report_names_the_stage_and_the_source() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let text = || {
            let mut out = String::new();
            render("[hang] preparing ", &mut out);
            out
        };
        assert_eq!(text(), "");
        at("ignored.rpf", 1, 2);
        assert_eq!(text(), "", "no stage began");
        begin("Archive pieces");
        assert_eq!(text(), "[hang] preparing Archive pieces: -, 0 of 0\n");
        at("anim.rpf", 64, 130);
        assert_eq!(text(), "[hang] preparing Archive pieces: anim.rpf, 64 of 130\n");
        end();
        assert_eq!(text(), "");
    }
}
