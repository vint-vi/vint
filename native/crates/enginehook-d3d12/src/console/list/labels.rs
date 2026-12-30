//! The list side of the engine's sync labels: slots `0x250` (wait) and
//! `0x240` (plain value write) on the label array decode once into the list's
//! pending [`LabelSync`](crate::console::labels::LabelSync).
//!
//! - Wait: the engine passes `(label, 7, frame, 0)`:
//!   `D3D12_COMPARISON_FUNC_GREATER_EQUAL`, `D3D12XBOX_WAIT_FLAG_NONE`. The
//!   flag only picks the console engine that stalls (the prefetch parser); the
//!   queue-level `Wait` before the execute is at least as strong.
//! - Write: `D3D12XBOX_FLUSH_BOP_TEXTURE_L2_WRITEBACK`, a plain value. The
//!   flush needs no host command: the queue's `Signal` after the execute orders
//!   all prior work and its memory.
//!
//! - Order: a wait on a label the current part wrote at least that high is
//!   met by the list's own order (one native UAV barrier,
//!   [`ordered_barrier`]); a wait after a write on another label is late:
//!   the list ends its native list there and the wait opens the next part
//!   ([`super::cut`]), unless the label's fence already completed the value
//!   at record (the producer finished: nothing to order, no cut).
//!
//! Any other shape keeps its own named stop with every field.

use super::*;
use crate::console::labels::{label_index, WaitAnswer};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_UAV_BARRIER,
};

const GREATER_EQUAL: u32 = 7;
/// `D3D12XBOX_WAIT_FLAG_NONE` and `D3D12XBOX_WAIT_FLAG_SELECT_ENGINE_PFP`.
const WAIT_FLAG_NONE: u32 = 0;
const WAIT_FLAG_SELECT_ENGINE_PFP: u32 = 1;
/// The label write's flush (`BOP_TEXTURE_L2_WRITEBACK`) and flags.
const WRITE_FLUSH: u32 = 0x800;
const WRITE_FLAGS: u32 = 0;

/// The label index of a wait on the array at `base`, or `None` for any
/// other shape.
pub(super) fn label_wait(base: u64, wait: &ValueWait) -> Option<u8> {
    let flags = matches!(wait.flags, WAIT_FLAG_NONE | WAIT_FLAG_SELECT_ENGINE_PFP);
    if wait.comparison != GREATER_EQUAL || !flags || wait.mask.is_some() {
        return None;
    }
    label_index(base, wait.address)
}

/// The label index of a plain value write on the array at `base`, or `None`
/// for any other shape.
pub(super) fn label_write(base: u64, write: &ValueWrite) -> Option<u8> {
    if write.flush != WRITE_FLUSH || write.flags != WRITE_FLAGS {
        return None;
    }
    label_index(base, write.address)
}

/// Whether `this` may record: a live list, not faulted, open.
fn recording(this: This) -> Option<&'static ConsoleList> {
    this_ref(this).filter(|list| !list.faulted() && list.recording_open())
}

/// `0x250` on a label: recorded, or stopped by name. A wait the list's own
/// earlier write already meets records one barrier in the native list and
/// nothing at the queue.
pub(super) fn record_label_wait(this: This, label: u8, wait: ValueWait) {
    let Some(list) = recording(this) else {
        enginehook_telemetry::count!(WAIT_REFUSED);
        refuse_not_recording(this);
        return;
    };
    #[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
    list.sort_label(label, false);
    match list.record_label(|sync| sync.record_wait(label, wait.reference)) {
        Ok(WaitAnswer::Pending) => enginehook_telemetry::count!(LABEL_WAITS),
        // The producer already finished: the work this list submits later
        // runs after it, so the wait needs no cut and no queue wait.
        Ok(WaitAnswer::Late) if list.label_reached(label, wait.reference) => {
            enginehook_telemetry::count!(LABEL_LATE_WAITS_MET);
        }
        Ok(WaitAnswer::Late) => super::cut::cut_at_wait(this, label, wait),
        Ok(WaitAnswer::Ordered) => match list.native() {
            Some(native) => {
                // SAFETY: the list's own open native list; the barrier array
                // lives for the call.
                unsafe { native.raw().ResourceBarrier(&[ordered_barrier()]) };
                enginehook_telemetry::count!(LABEL_ORDERED_WAITS);
                list.pass_cmd(super::pass_time::Cmd::Own);
            }
            None => {
                enginehook_telemetry::count!(WAIT_REFUSED);
                refuse_wait(this, console_slot::WAIT_VALUE_64, "label-ordered-native-missing", wait);
            }
        },
        Err(shape) => {
            enginehook_telemetry::count!(WAIT_REFUSED);
            refuse_wait(this, console_slot::WAIT_VALUE_64, shape, wait);
        }
    }
}

/// The native form of a label wait the same list's earlier write meets: the
/// console write is bottom-of-pipe with `BOP_TEXTURE_L2_WRITEBACK` and the
/// wait stalls the reader until it lands, so the reader sees every prior
/// write. In one D3D12 list that is a UAV barrier on every resource (a null
/// resource): all prior unordered writes finish and are visible before any
/// later access. Render-target, depth and copy writes keep the engine's own
/// transitions, which this layer records as the title issues them.
pub(super) fn ordered_barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: std::mem::ManuallyDrop::new(None),
            }),
        },
    }
}

/// `0x240` plain value write: on a label it is recorded, anything else is
/// `write64-value-unported` with every field.
pub(super) fn write_label(this: This, write: ValueWrite) -> HRESULT {
    let offset = console_slot::WRITE_64BIT_VALUE_BOTTOM_OF_PIPE_X;
    let base = crate::console::labels::label_array_registered();
    let Some(label) = label_write(base, &write) else {
        return refuse_write(this, offset, "write64-value-unported", write);
    };
    let Some(list) = recording(this) else {
        return refuse_not_recording(this);
    };
    #[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
    list.sort_label(label, true);
    match list.record_label(|sync| sync.record_write(label, write.value)) {
        Ok(()) => {
            enginehook_telemetry::count!(LABEL_WRITES);
            S_OK
        }
        Err(shape) => refuse_write(this, offset, shape, write),
    }
}
