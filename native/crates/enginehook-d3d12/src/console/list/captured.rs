//! The capture build's side of a dispatch or draw slot: a listed program's
//! call goes into a native list part of its own ([`super::cut`]), recorded as
//! the slot always records it, and [`crate::measure::capture`] is told what it was.

use std::cell::Cell;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandSignature, ID3D12Resource};
use windows::core::Interface;

use super::*;
use crate::measure::capture::bound::Call;

thread_local! {
    /// The pipeline of the call being recorded alone on this thread, 0 for none.
    static ALONE: Cell<usize> = const { Cell::new(0) };
    /// That call was a draw the list left out.
    static LEFT_OUT: Cell<bool> = const { Cell::new(false) };
}

/// The draw the slot was called for is not recorded: there is no call to keep.
pub(super) fn left_out() {
    LEFT_OUT.set(true);
}

/// Whether the slot is to record its call alone: the list is cut and the slot
/// calls itself once more, then [`end`]. A list that cannot be cut here
/// records as always.
pub(super) fn begin(this: This) -> bool {
    if ALONE.get() != 0 {
        return false;
    }
    let Some(list) = super::recording::this_ref(this) else { return false };
    let bound = list.carry.get();
    let raw = bound.pipeline_raw();
    // Two cuts, and the room a late label wait still needs.
    let room = list.parts.len() + 4 < super::cut::MAX_PARTS;
    if raw == 0 || list.faulted() || !list.recording_open() || !room || bound.check().is_err() || !crate::measure::capture::begin_call(raw) {
        return false;
    }
    if !cut(this) {
        crate::measure::capture::end_call(raw, None);
        return false;
    }
    ALONE.set(raw);
    LEFT_OUT.set(false);
    true
}

/// The call is recorded: the part ends after it.
pub(super) fn end(this: This, compute: bool, call: Option<Call>) {
    let raw = ALONE.replace(0);
    let call = call.filter(|_| !LEFT_OUT.get());
    let state = super::recording::this_ref(this).map(|list| list.carry.get().state(compute));
    let done = cut(this);
    let part = super::recording::this_ref(this).filter(|_| done).and_then(|list| list.parts.last()).map(|part| crate::measure::capture::registry::identity(part.raw()));
    crate::measure::capture::end_call(raw, part.zip(state).zip(call).map(|((part, state), call)| (part, state, call)));
}

fn cut(this: This) -> bool {
    // SAFETY: a live console list box the caller proved recording, on its one
    // recording thread (as `cut::cut_at_wait`).
    let list = unsafe { &mut *this.cast::<ConsoleList>().cast_mut() };
    match list.cut() {
        Ok(()) => true,
        Err(shape) => {
            super::refusal::refuse_shape(this, 0, &format!("shader-capture-{shape}"));
            false
        }
    }
}

/// An `ExecuteIndirect` as the capture takes it, or `None` for a signature
/// with more than one argument.
pub(super) fn indirect(signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64) -> Option<Call> {
    fn owned<T: Interface + Clone>(raw: &This) -> Option<T> {
        let raw = raw.cast_mut().cast();
        // SAFETY: the slot's own live native object, or null.
        unsafe { T::from_raw_borrowed(&raw) }.cloned()
    }
    let signature: ID3D12CommandSignature = owned(&signature)?;
    let (work, stride) = crate::measure::capture::signature(&signature)?;
    let mesh = super::indirect_mesh::is_mesh_signature(signature.as_raw() as usize);
    Some(Call::Indirect {
        first_word: mesh && !super::indirect_mesh::host_records(),
        signature,
        work,
        stride,
        max,
        arguments: (owned::<ID3D12Resource>(&arguments)?, offset),
        count: owned::<ID3D12Resource>(&count).map(|count| (count, count_offset)),
    })
}
