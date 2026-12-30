//! A library the title calls with its context's current list records into
//! that list's native D3D12 list (the FidelityFX SDK under the title's own
//! FidelityFX technique).
//!
//! The SDK binds its own root signature, pipelines and descriptor heaps on the
//! native list. The title resets its own state cache right after the call, so
//! its next binds are re-issued. Two facts of this layer about the native list
//! end with the library's recording: "the shader-visible heaps are bound",
//! cleared by [`foreign_recorded`] so the next table bind sets them again, and
//! what the list holds ([`super::carry::Bound::forget_native`]), so that no
//! bind of the title is left out.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use super::{ConsoleList, ListKind};

/// The pointer is not one of this layer's console lists.
pub const FOREIGN_LIST: Refusal = Refusal::new("fsr4-list-foreign");
/// The list is not a direct list (the completion proof is the direct
/// queue's fence).
pub const FOREIGN_LIST_KIND: Refusal = Refusal::new("fsr4-list-kind");
/// The list is faulted, closed or has no open native recording.
pub const FOREIGN_LIST_CLOSED: Refusal = Refusal::new("fsr4-list-closed");

/// The console list `list` (checked by its table), if it is an open direct
/// list.
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list.
unsafe fn open_direct(list: *mut c_void) -> Result<&'static ConsoleList, Refusal> {
    // SAFETY: a non-null engine pointer: the first word of every console
    // object is its table; only this layer's lists hold `TABLE` there.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(FOREIGN_LIST);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    if console.kind() != Some(ListKind::Direct) {
        return Err(FOREIGN_LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(FOREIGN_LIST_CLOSED);
    }
    Ok(console)
}

/// The open native list a library records into, for the console list
/// `list`.
///
/// # Safety
/// As [`open_direct`]; the answer is used only on the calling thread, before
/// the title records again on `list`.
pub unsafe fn foreign_recording(list: *mut c_void) -> Result<ID3D12GraphicsCommandList, Refusal> {
    // SAFETY: by this function's contract.
    let console = unsafe { open_direct(list) }?;
    console.carry.get().forget_native();
    console.native().map(|native| native.raw().clone()).ok_or(FOREIGN_LIST_CLOSED)
}

/// After a library recorded on `list`'s native list: the heaps it bound are
/// not the title's, so the next table bind binds the title's again.
///
/// # Safety
/// As [`foreign_recording`].
pub unsafe fn foreign_recorded(list: *mut c_void) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    let console = unsafe { open_direct(list) }?;
    console.heaps_bound.store(false, Ordering::Relaxed);
    Ok(())
}
