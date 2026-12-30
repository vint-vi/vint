//! The copy of a texture whose readback child is copied at the engine's own
//! write-end call (`crate::texture::readback::Child::at_write_end`).
//!
//! The query records' Dispatch writes the record texture as a UAV and the
//! engine then marks the write done; no barrier leaves the UAV layout before
//! the CPU reads the result two frames later. So the adapter's write-end row
//! records, on the context's current console list right after the Dispatch, on
//! that list: the direct list of a kind 1 or 2 context, or the async compute
//! list of the kind 0 context (held at `TLS+0x1108`) when the engine runs the
//! Dispatch there:
//!
//! - texture `UNORDERED_ACCESS -> COPY_SOURCE` (`COMPUTE_SHADING -> COPY`,
//!   `UNORDERED_ACCESS -> COPY_SOURCE`, subresource 0);
//! - `CopyTextureRegion` subresource 0 -> the child at its footprint;
//! - texture `COPY_SOURCE -> UNORDERED_ACCESS` (the layout the engine tracks).
//!
//! The same three commands on either list kind. Enhanced barriers spec:
//! `UNORDERED_ACCESS` and `COPY_SOURCE` are layouts a compute queue may
//! transition (only `RENDER_TARGET`, the depth layouts and the
//! `DIRECT_QUEUE_*` ones are refused there), and `COMPUTE_SHADING` and `COPY`
//! are compute-queue sync scopes; the `COMPUTE_QUEUE_*` layouts are only an
//! optimisation and would bind the texture to compute queues. A texture ->
//! buffer copy is a compute-queue command.
//!
//! **Completion.** The list notes the copy (`ConsoleList::recorded_readback`:
//! `readback::recorded(at, list, generation)`); only that list's submission
//! stamps it, with its own queue's clock and value
//! ([`ConsoleList::stamp_clock`]): a direct batch stamps clock 0 at the
//! direct fence value (`submit_batch`), a compute batch the compute clock
//! `index + 1` at its slot value `base + raw` (`run_compute_submission`,
//! `ComputeOrder::clock_value`). The direct clock never stamps a compute
//! list's copy (the stamp is keyed by the list and its recording). The
//! reader's gate (`slot_gate` -> `readback::ready`) takes
//! `Taken::Compute { clock, value }` and waits, bounded, on the fence that
//! issued that value on that compute queue (`EngineClocks::wait_compute`);
//! before the batch is submitted the take is `NotSubmitted`, a named stop.
//!
//! A buffer child's copy stays direct-only (its locks compare the copy with
//! the direct queue alone).
//!
//! These commands are legal on a compute queue and clean on the debug layer
//! ([`emit_copy`], device test).

use crate::measure::gpu_events::own;
use std::ffi::c_void;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_RENDER_TARGET, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_RENDER_TARGET, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
    D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_RENDER_TARGET,
};

use super::barrier_groups::{ConsoleBuffer, ConsoleGroup, ConsoleTexture, GROUP_BUFFER, emit, emit_textures};
use super::barrier_readback::copy_locations;
use super::{ConsoleList, ListKind};
use crate::texture::readback;

/// The pointer is not one of this layer's console lists.
pub const LIST_FOREIGN: Refusal = Refusal::new("texture-readback-write-end-list-foreign");
/// A texture copy: the list's kind word names neither a direct nor a compute
/// list. A buffer copy: the list is not a direct list (the fence its reader
/// waits on is the direct queue's).
pub const LIST_KIND: Refusal = Refusal::new("texture-readback-write-end-list-kind");
/// The list is faulted, closed or has no open recording.
pub const NOT_RECORDING: Refusal = Refusal::new("texture-readback-write-end-not-recording");
/// The device lacks enhanced barriers.
pub const NO_BARRIERS: Refusal = Refusal::new("texture-readback-write-end-no-enhanced-barriers");
/// The texture has no child copied at the write-end call.
pub const NO_CHILD: Refusal = Refusal::new("texture-readback-write-end-no-child");

/// A render-target clear's copy: the texture has no produced child
/// (`readback::produced`).
pub const CLEAR_NO_CHILD: Refusal = Refusal::new("texture-readback-clear-no-child");

/// A produced write's copy: the texture has no produced child
/// (`readback::produced`).
pub const NO_PRODUCED_CHILD: Refusal = Refusal::new("texture-readback-produced-no-child");

/// The buffer has no child copied at the write-end call.
pub const NO_BUFFER_CHILD: Refusal = Refusal::new("buffer-readback-write-end-no-child");

/// The three barriers-and-copy of the module note, as host texture barriers.
pub(super) fn barriers(texture: *mut c_void) -> [ConsoleTexture; 2] {
    let (ua, source) = (D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32);
    let (compute, copy) = (D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    let (uav, read) = (D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    let first = [0, 1, 0, 1, 0, 1];
    let to_copy = ConsoleTexture {
        sync: [compute, copy],
        access: [uav, read],
        layout: [ua, source],
        resource: texture,
        range: first,
        flags: 0,
    };
    let back = ConsoleTexture { sync: [copy, compute], access: [read, uav], layout: [source, ua], ..to_copy };
    [to_copy, back]
}

/// The two barriers around the copy that ends a render-target clear: the
/// clear's writes before the copy reads (`RENDER_TARGET -> COPY`,
/// `RENDER_TARGET -> COPY_SOURCE`), then back to the layout the engine
/// tracks (`RENDER_TARGET`); subresource 0.
pub(super) fn clear_barriers(texture: *mut c_void) -> [ConsoleTexture; 2] {
    let (rt, source) = (D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32);
    let (target, copy) = (D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    let (written, read) = (D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    let to_copy = ConsoleTexture {
        sync: [target, copy],
        access: [written, read],
        layout: [rt, source],
        resource: texture,
        range: [0, 1, 0, 1, 0, 1],
        flags: 0,
    };
    let back = ConsoleTexture { sync: [copy, target], access: [read, written], layout: [source, rt], ..to_copy };
    [to_copy, back]
}

/// Records, on the direct console list `list` right after the engine
/// cleared `texture` as a render target (the writer's mode 0), the copy of
/// the cleared texture into its barrier child: the clear is the whole write
/// and no barrier ends it before the reader. Stamped at the list's
/// submission like every other readback copy.
///
/// The texture is in `RENDER_TARGET` at this point of the list by the clear's
/// own contract, stated by the caller (the engine's state tracking was on for
/// the clear): the engine asks state 0x11D (`RENDER_TARGET`) for the bound
/// target, either as an immediate barrier flushed before the clear or, at the
/// context's first use of the texture, as a first-use record that the
/// submission resolves into a barrier on the fixup context, submitted before
/// this list. That fixup barrier is recorded after this call, so the layout is
/// not read from the barriers recorded so far.
///
/// Answers whether a copy was recorded: `false` when the child already holds
/// the same clear ([`readback::holds_clear`]).
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list; `texture` is a live native resource the engine just cleared as a
/// render target with its state tracking on.
pub unsafe fn record_clear_end_copy(list: *mut c_void, texture: *mut c_void) -> Result<bool, Refusal> {
    // SAFETY: as in `record_write_end_copy`: only this layer's lists hold
    // `TABLE` in their first word.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(LIST_FOREIGN);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    // A render-target clear is a direct-list command.
    if console.kind() != Some(ListKind::Direct) {
        return Err(LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(NOT_RECORDING);
    }
    let host = console.barriers.as_ref().ok_or(NO_BARRIERS)?;
    let (at, child) = readback::produced(texture).ok_or(CLEAR_NO_CHILD)?;
    if enginehook_telemetry::ab_on!("slot-clear-copy-once", true) && readback::holds_clear(at) {
        return Ok(false);
    }
    #[cfg(feature = "diagnostics")]
    readback::trace::copy(at, "clear-copy", list as usize);
    emit_clear_copy(host, texture, &child);
    enginehook_telemetry::count!(super::READBACK_COPIES);
    console.recorded_readback(at);
    readback::recorded_clear(at);
    Ok(true)
}

/// The barrier out of `RENDER_TARGET`, the copy of subresource 0 into
/// `child` and the barrier back, on the direct list `host`.
pub(super) fn emit_clear_copy(
    host: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7,
    texture: *mut c_void,
    child: &readback::Child,
) {
    let _event = own::scope(host, &own::READBACK);
    let [to_copy, back] = clear_barriers(texture);
    emit_textures(host, std::slice::from_ref(&to_copy));
    let [dst, src] = copy_locations(texture, child);
    // SAFETY: live booked resources; the texture is in COPY_SOURCE, the
    // readback buffer is a copy destination by its heap.
    unsafe { host.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    emit_textures(host, std::slice::from_ref(&back));
}

/// Records the copy of `texture` into its write-end child on the console
/// list `list` (the engine context's current list).
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list; `texture` is a live native resource.
pub unsafe fn record_write_end_copy(list: *mut c_void, texture: *mut c_void) -> Result<(), Refusal> {
    // SAFETY: a non-null engine pointer: the COM prefix's first word is the
    // table pointer of every console object; only this layer's lists hold
    // `TABLE` there.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(LIST_FOREIGN);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    // Direct or compute: the same commands (module note); the submission
    // stamps the copy with that list's own queue clock. Any other kind word
    // is no list this layer records on.
    if console.kind().is_none() {
        return Err(LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(NOT_RECORDING);
    }
    let host = console.barriers.as_ref().ok_or(NO_BARRIERS)?;
    let (at, child) = readback::at_write_end(texture).ok_or(NO_CHILD)?;
    emit_copy(host, texture, &child);
    enginehook_telemetry::count!(super::READBACK_COPIES);
    console.recorded_readback(at);
    Ok(())
}

/// Records, on the direct console list `list`, the copy of `texture` into its
/// write-end child with no barrier: the engine's own state request just moved
/// the texture to `COPY_SOURCE` on that list, and tracks it there.
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list; `texture` is a live native resource the engine just asked the copy
/// source state of, flushed on that list.
pub unsafe fn record_requested_copy(list: *mut c_void, texture: *mut c_void) -> Result<(), Refusal> {
    // SAFETY: as in `record_write_end_copy`: only this layer's lists hold
    // `TABLE` in their first word.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(LIST_FOREIGN);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    if console.kind() != Some(ListKind::Direct) {
        return Err(LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(NOT_RECORDING);
    }
    let host = console.barriers.as_ref().ok_or(NO_BARRIERS)?;
    let (at, child) = readback::at_write_end(texture).ok_or(NO_CHILD)?;
    emit_requested_copy(host, texture, &child);
    enginehook_telemetry::count!(super::READBACK_COPIES);
    console.recorded_readback(at);
    Ok(())
}

/// The copy of subresource 0 of `texture`, in `COPY_SOURCE`, into `child`.
pub(super) fn emit_requested_copy(
    host: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7,
    texture: *mut c_void,
    child: &readback::Child,
) {
    let _event = own::scope(host, &own::READBACK);
    let [dst, src] = copy_locations(texture, child);
    // SAFETY: live booked resources; the texture is in COPY_SOURCE, the
    // readback buffer is a copy destination by its heap.
    unsafe { host.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
}

/// Records, on the console list `list` (the engine context's current list,
/// direct or async compute) right after a hooked producer's Dispatch wrote
/// `texture` as a UAV, the copy into its produced child: the commands of
/// [`record_write_end_copy`] (`UNORDERED_ACCESS -> COPY_SOURCE`, the copy,
/// back to `UNORDERED_ACCESS`, the layout the engine tracks after the
/// Dispatch). Stamped at the list's submission with that list's own queue
/// clock; the gate waits that queue's fence.
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list; `texture` is a live native resource the engine just wrote as a UAV
/// on that list.
pub unsafe fn record_produced_copy(list: *mut c_void, texture: *mut c_void) -> Result<(), Refusal> {
    // SAFETY: as in `record_write_end_copy`: only this layer's lists hold
    // `TABLE` in their first word.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(LIST_FOREIGN);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    if console.kind().is_none() {
        return Err(LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(NOT_RECORDING);
    }
    let host = console.barriers.as_ref().ok_or(NO_BARRIERS)?;
    let (at, child) = readback::produced(texture).ok_or(NO_PRODUCED_CHILD)?;
    #[cfg(feature = "diagnostics")]
    readback::trace::copy(at, "dispatch-copy", list as usize);
    emit_copy(host, texture, &child);
    enginehook_telemetry::count!(super::READBACK_COPIES);
    console.recorded_readback(at);
    Ok(())
}

/// The barrier, the copy of subresource 0 into `child` and the barrier back,
/// on `host` (a direct or a compute list).
pub(super) fn emit_copy(
    host: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7,
    texture: *mut c_void,
    child: &readback::Child,
) {
    let _event = own::scope(host, &own::READBACK);
    let [to_copy, back] = barriers(texture);
    emit_textures(host, std::slice::from_ref(&to_copy));
    let [dst, src] = copy_locations(texture, child);
    // SAFETY: live booked resources; the texture is in COPY_SOURCE, the
    // readback buffer is a copy destination by its heap.
    unsafe { host.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    emit_textures(host, std::slice::from_ref(&back));
}

/// The two buffer barriers around a write-end buffer copy: the Dispatch's
/// UAV writes before the copy reads (`COMPUTE_SHADING -> COPY`,
/// `UNORDERED_ACCESS -> COPY_SOURCE`), then back to the access the engine
/// tracks (UAV). Buffers have no layout.
pub(super) fn buffer_barriers(buffer: *mut c_void) -> [ConsoleBuffer; 2] {
    let (compute, copy) = (D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    let (uav, read) = (D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    let to_copy = ConsoleBuffer { sync: [compute, copy], access: [uav, read], resource: buffer, offset: 0, size: u64::MAX };
    let back = ConsoleBuffer { sync: [copy, compute], access: [read, uav], ..to_copy };
    [to_copy, back]
}

fn emit_buffer(list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7, barrier: &ConsoleBuffer) {
    let group = ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(barrier).cast() };
    emit(list, std::slice::from_ref(&group));
}

/// Records the copy of the GPU-written buffer `buffer` (its UAV writes just
/// recorded) into its write-end child on the console list `list` (the
/// engine context's current list): barrier, `CopyBufferRegion` of the whole
/// buffer, barrier back.
///
/// # Safety
/// `list` is null or a pointer the engine holds as its context's current
/// list; `buffer` is a live native buffer.
pub unsafe fn record_write_end_buffer_copy(list: *mut c_void, buffer: *mut c_void) -> Result<(), Refusal> {
    // SAFETY: as in `record_write_end_copy`: only this layer's lists hold
    // `TABLE` in their first word.
    if list.is_null() || unsafe { *list.cast::<*const *const ()>() } != super::TABLE.0.as_ptr() {
        return Err(LIST_FOREIGN);
    }
    // SAFETY: one of this layer's live console list boxes (table checked).
    let console = unsafe { &*list.cast::<ConsoleList>() };
    if console.kind() != Some(ListKind::Direct) {
        return Err(LIST_KIND);
    }
    if console.faulted() || !console.recording_open() || console.native().is_none() {
        return Err(NOT_RECORDING);
    }
    let host = console.barriers.as_ref().ok_or(NO_BARRIERS)?;
    let (at, child) = readback::at_write_end(buffer).ok_or(NO_BUFFER_CHILD)?;
    readback::recorded_buffer(at, list as usize, console.generation())?;
    console.readback.note(at);
    let _event = own::scope(host, &own::READBACK);
    let [to_copy, back] = buffer_barriers(buffer);
    emit_buffer(host, &to_copy);
    let (dst, src) = (super::barrier_readback::borrowed(child.buffer), super::barrier_readback::borrowed(buffer));
    // SAFETY: live booked buffers; the source is a copy source after the
    // barrier, the readback buffer is a copy destination by its heap.
    unsafe { host.CopyBufferRegion(dst.as_ref(), 0, src.as_ref(), 0, u64::from(child.width)) };
    emit_buffer(host, &back);
    enginehook_telemetry::count!(super::READBACK_COPIES);
    Ok(())
}
