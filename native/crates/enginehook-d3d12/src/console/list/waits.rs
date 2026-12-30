//! Slots `0x248`/`0x250`, the console's GPU waits on a memory value
//! (`WaitOnMemory` 32/64-bit: `address, comparison, reference[, mask],
//! flags`; comparison 7 is `>=`).
//!
//! D3D12 has no wait inside a command list; the native form is `ID3D12CommandQueue::Wait` on a fence at a submit
//! boundary, signalled by the producer's own decision. The boot caller waits for the CPU's update counter, which the
//! update thread stores into its cell after write-back of its buffers. That one shape (64-bit, comparison 7 `>=`,
//! flags 1, on the cell [`crate::console::update`] registered at its allocation decision) becomes a pending wait on
//! the list: the queues' timeline holds the submission on the CPU until the update is stored. A wait on the engine's
//! label array (comparison 7, flags 0 or 1 = `SELECT_ENGINE_PFP`) is a label wait ([`super::labels`]). Every other
//! wait stops by name with every field: never a skipped wait, a CPU spin or a timeout.

use super::*;

/// The shape of every wait that is neither the update wait nor a label wait.
pub(super) const WAIT_UNPORTED: &str = "wait-value-unported";

/// The arguments of one memory wait, as the title passes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ValueWait {
    pub address: u64,
    pub comparison: u32,
    pub reference: u64,
    pub mask: Option<u32>,
    pub flags: u32,
}

/// Where `address` lies relative to the registered wait objects: the update
/// cell at `cell` and the label array at `base` (0: not registered), as the
/// signed byte offset from each, or the label index inside the array.
pub(super) fn near_registered(address: u64, cell: u64, base: u64) -> String {
    let offset = |from: u64| match address.checked_sub(from) {
        Some(after) => format!("+{after:#x}"),
        None => format!("-{:#x}", from - address),
    };
    let cell = match cell {
        0 => "update-cell=unregistered".to_owned(),
        cell => format!("update-cell={cell:#x}{}", offset(cell)),
    };
    let labels = match base {
        0 => "label-array=unregistered".to_owned(),
        base => match crate::console::labels::label_index(base, address) {
            Some(index) => format!("label-array={base:#x} label={index}"),
            None => format!(
                "label-array={base:#x}..{:#x} offset={}",
                base + crate::console::labels::LABELS as u64 * crate::console::labels::LABEL_BYTES,
                offset(base)
            ),
        },
    };
    format!("{cell} {labels}")
}

/// The named stop of both wait slots under `shape`: the list is faulted and
/// the stop names the address, comparison, reference, mask, flags, the list
/// kind and where the address lies relative to the registered wait objects.
pub(super) fn refuse_wait(this: This, offset: usize, shape: &str, wait: ValueWait) {
    fault(this);
    let near = near_registered(
        wait.address,
        crate::console::update::update_cell_registered(),
        crate::console::labels::label_array_registered(),
    );
    let queue = match this_ref(this).map(|list| list.kind) {
        Some(0) => "direct",
        Some(2) => "compute",
        Some(_) => "other",
        None => "none",
    };
    SLOT_REFUSALS.refuse(|| {
        format!(
            "slot={offset:#x} shape={shape} address={:#x} comparison={} reference={:#x} mask={:?} flags={:#x} queue={queue} near=[{near}]",
            wait.address, wait.comparison, wait.reference, wait.mask, wait.flags
        )
    });
}

/// `0x248`: the 32-bit wait `(address, comparison, reference, mask, flags)`.
pub(super) extern "system" fn wait_value_32(
    this: This,
    address: u64,
    comparison: u32,
    reference: u32,
    mask: u32,
    flags: u32,
) {
    let wait = ValueWait { address, comparison, reference: u64::from(reference), mask: Some(mask), flags };
    enginehook_telemetry::count!(WAIT_REQUESTS);
    enginehook_telemetry::count!(WAIT_REFUSED);
    refuse_wait(this, console_slot::WAIT_VALUE_32, WAIT_UNPORTED, wait);
}

const GREATER_EQUAL: u32 = 7;
const UPDATE_FLAGS: u32 = 1;

/// Whether `wait` is the update wait on the cell at `cell` (0: no cell yet).
pub(super) fn is_update_wait(cell: u64, wait: &ValueWait) -> bool {
    cell != 0
        && wait.address == cell
        && wait.comparison == GREATER_EQUAL
        && wait.flags == UPDATE_FLAGS
        && wait.mask.is_none()
}

/// `0x250`: the 64-bit wait `(address, comparison, reference, flags)`.
pub(super) extern "system" fn wait_value_64(
    this: This,
    address: u64,
    comparison: u32,
    reference: u64,
    flags: u32,
) {
    let wait = ValueWait { address, comparison, reference, mask: None, flags };
    enginehook_telemetry::count!(WAIT_REQUESTS);
    let cell = crate::console::update::update_cell_registered();
    if !is_update_wait(cell, &wait) {
        let base = crate::console::labels::label_array_registered();
        if let Some(label) = super::labels::label_wait(base, &wait) {
            return super::labels::record_label_wait(this, label, wait);
        }
        enginehook_telemetry::count!(WAIT_REFUSED);
        return refuse_wait(this, console_slot::WAIT_VALUE_64, WAIT_UNPORTED, wait);
    }
    let Some(list) = this_ref(this) else {
        enginehook_telemetry::count!(WAIT_REFUSED);
        return refuse_wait(this, console_slot::WAIT_VALUE_64, WAIT_UNPORTED, wait);
    };
    if list.faulted() || !list.recording_open() {
        enginehook_telemetry::count!(WAIT_REFUSED);
        refuse_not_recording(this);
        return;
    }
    list.wait_update(reference);
    enginehook_telemetry::count!(WAIT_APPLIED);
}
