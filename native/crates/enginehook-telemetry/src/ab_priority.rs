//! The A/B trials `recorders-priority` and `render-priority` (measuring build
//! only): in the blocks with the switch on, the title's recording workers, or
//! its render thread, run at the priority of its job workers; in the others
//! at their own. On the console each group had its own processors and the
//! order never mattered; on a PC the recorders are the lowest of the frame's
//! threads and stand ready without running, and once they are raised the
//! render thread, which hands their lists on, is the lower one.
//!
//! The trial's form, not the product's: the threads are raised from outside,
//! by the role the scanner gave them, with no byte of the title changed. The
//! value is read from a job worker at the turn, never written here, and no
//! thread is ever set above it: the title's audio threads stay above. The
//! product raises both kinds where the title makes them;
//! in a run whose trial turns or holds a switch it
//! leaves that kind alone ([`crate::ab::names`]), so the trial starts from the
//! title's own priority.
//!
//! Cost: at a block's start, and only when the side changes, one open, two
//! calls and one close per recorder. Nothing per frame, nothing per list.

use std::sync::{Mutex, PoisonError};

use crate::roles::Role;

/// The switches and the role each one raises.
pub const TRIALS: [(&str, Role); 2] = [("recorders-priority", Role::Record), ("render-priority", Role::Render)];
/// `GetThreadPriority` could not tell.
const UNKNOWN: i32 = 0x7FFF_FFFF;

/// The threads raised now: thread and the priority it had.
static RAISED: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());

/// What to give a recorder at `own` when the job workers are at `jobs`:
/// their value when it is higher, else nothing.
fn target(own: i32, jobs: i32) -> Option<i32> {
    (own != UNKNOWN && jobs != UNKNOWN && jobs > own).then_some(jobs)
}

/// The priority of thread `tid`, and with `give` the one it gets.
#[cfg(windows)]
fn priority(tid: u32, give: Option<i32>) -> i32 {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetThreadPriority, OpenThread, SetThreadPriority, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION};
    // SAFETY: plain open of a thread of this process; closed below.
    let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION | THREAD_SET_LIMITED_INFORMATION, 0, tid) };
    if handle.is_null() {
        return UNKNOWN;
    }
    // SAFETY: a live handle.
    let had = unsafe { GetThreadPriority(handle) };
    if let Some(give) = give {
        // SAFETY: a live handle.
        unsafe { SetThreadPriority(handle, give) };
    }
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(handle) };
    had
}

#[cfg(not(windows))]
fn priority(_tid: u32, _give: Option<i32>) -> i32 {
    UNKNOWN
}

/// The side changed: `on` raises the threads of every role in `roles`, off
/// gives each its own back.
pub(crate) fn turned(roles: &[Role], on: bool) {
    let mut raised = RAISED.lock().unwrap_or_else(PoisonError::into_inner);
    for (tid, own) in raised.drain(..) {
        priority(tid, Some(own));
    }
    if !on {
        return;
    }
    let Some(jobs) = crate::roles::threads(Role::Jobs0).first().map(|tid| priority(*tid, None)) else { return };
    for tid in roles.iter().flat_map(|role| crate::roles::threads(*role)) {
        if let Some(give) = target(priority(tid, None), jobs) {
            let own = priority(tid, Some(give));
            raised.push((tid, own));
        }
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        let own: Vec<i32> = raised.iter().map(|(_, own)| *own).collect();
        let names: Vec<&str> = roles.iter().map(|role| role.name()).collect();
        enginehook_contract::elog!(perf, info, "priority trial: {} threads of {names:?} run at the job workers' priority ({jobs}) in the blocks B; their own: {own:?}", own.len());
    });
}

/// Holds the threads of `roles` at the job workers' priority for the whole
/// run: raises those not raised yet, so a thread the scanner finds later gets
/// it at the next look. Nothing is given back; the run ends with them raised.
pub(crate) fn hold(roles: &[Role]) {
    let Some(jobs) = crate::roles::threads(Role::Jobs0).first().map(|tid| priority(*tid, None)) else { return };
    let mut raised = RAISED.lock().unwrap_or_else(PoisonError::into_inner);
    let before = raised.len();
    for tid in roles.iter().flat_map(|role| crate::roles::threads(*role)) {
        if raised.iter().any(|(one, _)| *one == tid) {
            continue;
        }
        if let Some(give) = target(priority(tid, None), jobs) {
            let own = priority(tid, Some(give));
            raised.push((tid, own));
        }
    }
    if raised.len() != before {
        let own: Vec<i32> = raised[before..].iter().map(|(_, own)| *own).collect();
        let names: Vec<&str> = roles.iter().map(|role| role.name()).collect();
        enginehook_contract::elog!(perf, info, "priority held: {} more threads of {names:?} run at the job workers' priority ({jobs}) for the whole run; their own: {own:?}", own.len());
    }
}

#[cfg(test)]
mod tests {
    use super::{UNKNOWN, target};

    #[test]
    fn a_recorder_gets_the_job_workers_value_and_never_more() {
        assert_eq!(target(0, 2), Some(2));
        assert_eq!(target(2, 2), None);
        assert_eq!(target(15, 2), None);
        assert_eq!(target(UNKNOWN, 2), None);
        assert_eq!(target(0, UNKNOWN), None);
    }

    #[test]
    fn each_priority_trial_names_one_role_of_the_title() {
        use crate::roles::Role;
        assert_eq!(super::TRIALS, [("recorders-priority", Role::Record), ("render-priority", Role::Render)]);
    }
}
