//! The queue's vtable slots, its table and the named stops they answer.

use super::submission::{run_compute_submission, run_submission};
use super::{ahead, at, present, slot, stop, stop_with, ConsoleQueue, QUEUE_IIDS, QUEUE_SLOTS};
use crate::console::fence as console_fence;
use crate::error::Error;
use crate::object::{self, Iid, Table, This, HRESULT, S_OK};

/// The one table every console queue answers with: the slots this file
/// implements, the reached-but-unported ones as named stops, and the object
/// base's `E_NOTIMPL` for the slots no known call site reaches.
pub static TABLE: Table<QUEUE_SLOTS> = Table(console_table());

/// The console table, built at compile time.
pub(super) const fn console_table() -> [*const (); QUEUE_SLOTS] {
    let mut table = object::missing_table::<{ object::console_slots::QUEUE }, QUEUE_SLOTS>();
    table[0] = query_interface as *const ();
    table[at(slot::RELEASE)] = object::release_boxed::<ConsoleQueue> as *const ();
    table[at(slot::SIGNAL)] = signal as *const ();
    table[at(slot::TIMESTAMP_FREQUENCY)] = timestamp_frequency as *const ();
    table[at(slot::SUSPEND_X)] = suspend_x as *const ();
    table[at(slot::RESUME_X)] = resume_x as *const ();
    table[at(slot::PRESENT_X)] = present_x as *const ();
    table[at(slot::EXECUTE_X)] = execute_command_lists_2x as *const ();
    table
}

/// Stops with the name `error` carries: the shape of a named refusal, or the
/// error's own name.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn stop_for(error: Error) -> ! {
    let shape = match &error {
        Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => *shape,
        other => other.name(),
    };
    let shown: &dyn std::fmt::Display = &error;
    match &error {
        Error::Hr { step, code } => stop_with(
            shape,
            &[("step", step.name().into()), ("hr", enginehook_contract::refusal::hresult(code.0))],
        ),
        _ => stop_with(shape, &[("step", error.step().name().into()), ("detail", shown.into())]),
    }
}

/// The typed `this` of a slot, or `None` for a null pointer.
pub(super) fn this_ref(this: This) -> Option<&'static ConsoleQueue> {
    // SAFETY: every slot answers with the box `create` published, which lives
    // until its final release.
    unsafe { this.cast::<ConsoleQueue>().as_ref() }
}


// --- the slots -------------------------------------------------------------

/// `IUnknown::QueryInterface`: serves the console queue and `IUnknown`.
pub(super) extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::query(this, iid, object::is(iid, &QUEUE_IIDS).then_some(this), out)
}

/// `GetTimestampFrequency(out)`: the one native direct queue's own frequency.
/// The frequency is a host fact the queue reports, not a title fact.
pub(super) extern "system" fn timestamp_frequency(this: This, out: *mut u64) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    if out.is_null() {
        stop("timestamp-out");
    }
    match unsafe { queue.queue.raw().GetTimestampFrequency() } {
        Ok(frequency) => {
            unsafe { out.write(frequency) };
            S_OK
        }
        Err(e) => stop_with(
            "timestamp-frequency",
            &[("hr", enginehook_contract::refusal::hresult(e.code().0))],
        ),
    }
}

/// `Signal(fence, value)`: the native queue raises the title's console fence at `value`, behind all it was
/// submitted before. The fence must be this crate's console object; a null or foreign pointer is
/// `console-fence`, and a failed native signal is `fence-signal`. The frame host's fence is a separate domain
/// and is not touched here.
pub(super) extern "system" fn signal(this: This, fence: This, value: u64) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    if let Err(error) = queue.suspension.admit() {
        stop_for(error);
    }
    enginehook_telemetry::timed!(crate::queue::TITLE_SIGNAL_TIME);
    let signalled = console_fence::signalled_on(fence, queue.clocks.engine(), queue.id(), value);
    match signalled {
        Ok(()) => S_OK,
        Err(error) => stop_for(error),
    }
}

/// `SuspendX(flags)` at the render thread's PLM task: every submission on this
/// queue completes before it answers (the queue's own order signals and the
/// CPU waits, [`suspend`](super::suspend)); then the queue refuses submissions
/// until `ResumeX`. The title ignores the HRESULT.
pub(super) extern "system" fn suspend_x(this: This, flags: u32) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    let drain = || match (queue.order.as_ref(), queue.compute.as_ref()) {
        (Some(order), _) => order.drain(),
        (None, Some(compute)) => compute.drain(),
        (None, None) => stop("queue-kind"),
    };
    match queue.suspension.suspend(flags, drain) {
        Ok(()) => S_OK,
        Err(error) => stop_for(error),
    }
}

/// `ResumeX`: the queue accepts submissions again.
pub(super) extern "system" fn resume_x(this: This) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    match queue.suspension.resume() {
        Ok(()) => S_OK,
        Err(error) => stop_for(error),
    }
}

/// `PresentX(planes, plane_parameters, parameters)`: the one plane's display
/// target copied into the window chain and presented by the process present
/// lane ([`present`]). The parameters block is not read (the immediate flag is
/// a no-op).
pub(super) extern "system" fn present_x(
    this: This,
    planes: u32,
    plane_parameters: *const u8,
    _parameters: *const u8,
) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    if let Err(error) = queue.suspension.admit() {
        stop_for(error);
    }
    present::present_x(queue, planes, plane_parameters)
}

/// `ExecuteCommandLists2X(count, lists, token, flags)`.
///
/// The batch's argument facts are decided first, then every submitted native
/// list is closed exactly once and submitted on the queues' timeline, and only
/// then recorded as the token's submission proof on the frame host's
/// own fence value. A refusal at any step is a named `STRICT STOP`: nothing
/// executes after it, and no proof is recorded. A compute queue has no frame
/// order and stops by name before any list is closed or executed.
pub(super) extern "system" fn execute_command_lists_2x(
    this: This,
    count: u32,
    lists: *const This,
    token: u64,
    flags: u32,
) -> HRESULT {
    let Some(queue) = this_ref(this) else {
        stop("console-queue");
    };
    if let Err(error) = queue.suspension.admit() {
        stop_for(error);
    }
    // A compute queue is proved by its own fence, never by the direct queue's
    // frame order; a direct queue is proved by the frame host's order.
    if let Some(compute) = queue.compute.as_ref() {
        return match run_compute_submission(compute, count, lists, token, flags) {
            Ok(_) => S_OK,
            Err(error) => stop_for(error),
        };
    }
    let Some(order) = queue.order.as_ref() else {
        stop("queue-kind")
    };
    match run_submission(order.as_ref(), &queue.ahead, &|lists| ahead::look(this, lists), count, lists, token, flags) {
        Ok(_) => S_OK,
        Err(error) => stop_for(error),
    }
}
