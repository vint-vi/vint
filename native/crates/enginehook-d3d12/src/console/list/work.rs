//! The work slots: barriers, copies, `ExecuteIndirect`, queries and dispatch.
//!
//! The shapes are the console's (`D3D12GraphicsCommandList_Function_Table`): the desktop prototypes.
//! Every object they receive is already native: a resource is the
//! `ID3D12Resource` the buffer and texture creates write to the engine record's
//! `+0x20`; a command signature and a
//! query heap are the native interfaces device slots `0x148` and `0x138`
//! answer; the query readback buffer is the native resource of slot `0xd8`.
//! So each slot passes the pointers through, borrowed (no reference count
//! traffic), after a null check.
//!
//! The one translation is the barrier: the console record is the desktop
//! `D3D12_RESOURCE_BARRIER` layout (32 bytes, `{Type, Flags, union}`). A state
//! or flag bit the desktop does not define is a named refusal. It is
//! translated once per call into stack batches of [`BATCH`] host barriers, no
//! heap allocation, and routed onto the one barrier model
//! ([`barrier_states`]): a title texture never takes a legacy barrier.

use super::*;
use crate::resource::buffer_view::lead_of;
use crate::target_format;
use std::ffi::c_void;
use std::mem::{ManuallyDrop, MaybeUninit};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12GraphicsCommandList7, ID3D12QueryHeap, ID3D12Resource, D3D12_BARRIER_GROUP,
    D3D12_BARRIER_GROUP_0, D3D12_BARRIER_TYPE_GLOBAL, D3D12_GLOBAL_BARRIER, D3D12_QUERY_TYPE, D3D12_QUERY_TYPE_TIMESTAMP,
    D3D12_TEXTURE_BARRIER,
    D3D12_RESOURCE_ALIASING_BARRIER, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_FLAGS, D3D12_RESOURCE_BARRIER_TYPE, D3D12_RESOURCE_STATES,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RESOURCE_UAV_BARRIER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// The console barrier record (`D3D12_RESOURCE_BARRIER`, `{kind u32, flags u32, first ptr, second u64, last u64}`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleBarrier {
    /// `D3D12_RESOURCE_BARRIER_TYPE`: 0 transition, 1 aliasing, 2 UAV.
    pub kind: u32,
    /// `D3D12_RESOURCE_BARRIER_FLAGS`.
    pub flags: u32,
    /// Transition/UAV resource, or the aliasing "before" resource.
    pub first: *mut c_void,
    /// Transition: `Subresource` (low) and `StateBefore` (high); aliasing:
    /// the "after" resource.
    pub second: u64,
    /// Transition: `StateAfter` (low 32 bits).
    pub third: u64,
}

const _: () = assert!(std::mem::size_of::<ConsoleBarrier>() == 32);
const _: () = assert!(std::mem::size_of::<D3D12_RESOURCE_BARRIER>() == 32);

/// Host barriers recorded per `ResourceBarrier` call before the batch is
/// flushed; a longer console call is recorded in order in several batches.
pub(super) const BATCH: usize = 16;

/// The desktop states (`0x1`..`0x2000`, video
/// `0x10000`..`0x800000`, present, acceleration structure, shading rate).
const STATE_DESKTOP: u32 = 0x0000_3FFF | 0x01FF_0000;
/// `BEGIN_ONLY | END_ONLY`.
const FLAG_SPLIT: u32 = 0x3;

/// One translated console barrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Translated {
    /// The host barrier: type, flags and the three union words.
    Host { kind: u32, flags: u32, first: usize, second: u64, third: u64 },
}

/// A desktop state word, or the named refusal for a bit it does not define.
#[inline]
fn host_state(state: u32) -> std::result::Result<u32, &'static str> {
    if state & !STATE_DESKTOP != 0 {
        return Err("barrier-state");
    }
    Ok(state)
}

/// Translates one console barrier. Pure, so a test asserts each case.
pub(super) fn translate_barrier(barrier: &ConsoleBarrier) -> std::result::Result<Translated, &'static str> {
    if barrier.flags & !FLAG_SPLIT != 0 || barrier.flags & FLAG_SPLIT == FLAG_SPLIT {
        return Err("barrier-flags");
    }
    let flags = barrier.flags & FLAG_SPLIT;
    // A null resource is legal only in an aliasing barrier and in a UAV
    // barrier, where the D3D12 record (shared by the console) means "every
    // UAV access": the same global UAV barrier [`route`] records for any UAV
    // barrier. A transition needs its resource.
    if barrier.first.is_null() && barrier.kind == 0 {
        return Err("barrier-resource-null");
    }
    match barrier.kind {
        0 => {
            let subresource = barrier.second as u32;
            let before_console = (barrier.second >> 32) as u32;
            let after_console = barrier.third as u32;
            if before_console == after_console {
                // The console itself named no state change; its meaning is
                // not documented, so it is not guessed.
                return Err("barrier-same-state");
            }
            let before = host_state(before_console)?;
            let after = host_state(after_console)?;
            Ok(Translated::Host {
                kind: 0,
                flags,
                first: barrier.first as usize,
                second: u64::from(subresource) | (u64::from(before) << 32),
                third: u64::from(after),
            })
        }
        1 => {
            if barrier.second == 0 {
                return Err("barrier-alias-destination-null");
            }
            Ok(Translated::Host { kind: 1, flags, first: barrier.first as usize, second: barrier.second, third: 0 })
        }
        2 => Ok(Translated::Host { kind: 2, flags, first: barrier.first as usize, second: 0, third: 0 }),
        _ => Err("barrier-type"),
    }
}

/// A borrowed host resource field: the pointer as the host struct holds it,
/// with no reference added (the `ManuallyDrop` never releases it).
#[inline]
fn borrowed(pointer: usize) -> ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: `Option<ID3D12Resource>` is one nullable interface pointer; the
    // `ManuallyDrop` keeps the borrow from releasing the title's reference.
    ManuallyDrop::new(unsafe { std::mem::transmute::<usize, Option<ID3D12Resource>>(pointer) })
}

/// The host barrier of a translated one.
#[inline]
fn host_barrier(kind: u32, flags: u32, first: usize, second: u64, third: u64) -> D3D12_RESOURCE_BARRIER {
    let union = match kind {
        0 => D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: borrowed(first),
                Subresource: second as u32,
                StateBefore: D3D12_RESOURCE_STATES((second >> 32) as i32),
                StateAfter: D3D12_RESOURCE_STATES(third as u32 as i32),
            }),
        },
        1 => D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                pResourceBefore: borrowed(first),
                pResourceAfter: borrowed(second as usize),
            }),
        },
        _ => D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: borrowed(first) }),
        },
    };
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE(kind as i32),
        Flags: D3D12_RESOURCE_BARRIER_FLAGS(flags as i32),
        Anonymous: union,
    }
}

/// One checked record of a `ResourceBarrier` call, as the host records it.
enum Routed {
    /// A buffer transition or a buffer aliasing barrier: legacy.
    Legacy(D3D12_RESOURCE_BARRIER),
    /// A texture transition: enhanced ([`barrier_states`]).
    Texture(D3D12_TEXTURE_BARRIER),
    /// A UAV barrier: enhanced global.
    Global(D3D12_GLOBAL_BARRIER),
}

/// Routes one console barrier onto the one barrier model, or names why not.
/// `enhanced`: the list has `ID3D12GraphicsCommandList7`.
fn route(record: &ConsoleBarrier, enhanced: bool) -> std::result::Result<Routed, &'static str> {
    let Translated::Host { kind, flags, first, second, third } = translate_barrier(record)?;
    let texture = match kind {
        0 => barrier_states::is_texture(first),
        // A UAV barrier is recorded as the global UAV barrier whatever it names.
        2 => true,
        1 => (first != 0 && barrier_states::is_texture(first)) || barrier_states::is_texture(second as usize),
        _ => true,
    };
    if !texture {
        return Ok(Routed::Legacy(host_barrier(kind, flags, first, second, third)));
    }
    if !enhanced {
        return Err("enhanced-barriers-unsupported");
    }
    match kind {
        0 => barrier_states::texture_transition(flags, first, second, third).map(Routed::Texture),
        1 => Err("barrier-alias-texture"),
        _ => barrier_states::uav_global(flags).map(Routed::Global),
    }
}

/// `ResourceBarrier(count, barriers)` (`0xd0`): every record routed onto the
/// one barrier model ([`barrier_states`]): texture transitions and UAV
/// barriers as enhanced barriers, buffer transitions and buffer aliasing as
/// legacy ones, recorded in order in stack batches, either list kind. Answers
/// 0: the host driver performs the cache actions itself. A record the routing refuses stops by name before
/// anything of the call is recorded. The title's ray-tracing builds call it
/// with one UAV record that names no resource.
pub(super) extern "system" fn resource_barrier(this: This, count: u32, barriers: *const ConsoleBarrier) -> u64 {
    let Ok(native) = recording_any(this) else {
        return 0;
    };
    if count > 0 && barriers.is_null() {
        refuse_shape(this, console_slot::RESOURCE_BARRIER, "barrier-null");
        return 0;
    }
    let list7 = this_ref(this).and_then(|list| list.barriers.as_ref());
    // SAFETY: the SDK prototype names `count` records.
    let records = unsafe { items(barriers, count) };
    // Validate the whole call first: a refusal records nothing of it.
    for record in records {
        if let Err(shape) = route(record, list7.is_some()) {
            refuse_shape(this, console_slot::RESOURCE_BARRIER, shape);
            return 0;
        }
    }
    let mut pending = Pending::new();
    for record in records {
        match route(record, list7.is_some()) {
            Ok(Routed::Legacy(barrier)) => {
                // Order: the enhanced records before it are recorded first.
                pending.flush_enhanced(list7);
                pending.legacy[pending.l].write(barrier);
                pending.l += 1;
                if pending.l == BATCH {
                    pending.flush_legacy(native);
                }
            }
            Ok(Routed::Texture(barrier)) => {
                pending.flush_legacy(native);
                if pending.g > 0 || pending.t == BATCH {
                    pending.flush_enhanced(list7);
                }
                pending.textures[pending.t].write(barrier);
                pending.t += 1;
            }
            Ok(Routed::Global(barrier)) => {
                pending.flush_legacy(native);
                if pending.t > 0 || pending.g == BATCH {
                    pending.flush_enhanced(list7);
                }
                pending.globals[pending.g].write(barrier);
                pending.g += 1;
            }
            // Refused above, before anything was recorded.
            Err(_) => {}
        }
    }
    pending.flush_legacy(native);
    pending.flush_enhanced(list7);
    enginehook_telemetry::count!(BARRIERS, u64::from(count));
    super::pass_time::cmd(this, super::pass_time::Cmd::Barrier);
    0
}

/// The stack batches of one `ResourceBarrier` call; one kind is pending at a
/// time, so the host records them in the title's order.
struct Pending {
    legacy: [MaybeUninit<D3D12_RESOURCE_BARRIER>; BATCH],
    textures: [MaybeUninit<D3D12_TEXTURE_BARRIER>; BATCH],
    globals: [MaybeUninit<D3D12_GLOBAL_BARRIER>; BATCH],
    l: usize,
    t: usize,
    g: usize,
}

impl Pending {
    fn new() -> Self {
        Pending {
            legacy: [const { MaybeUninit::uninit() }; BATCH],
            textures: [const { MaybeUninit::uninit() }; BATCH],
            globals: [const { MaybeUninit::uninit() }; BATCH],
            l: 0,
            t: 0,
            g: 0,
        }
    }

    fn flush_legacy(&mut self, native: &ListHandle) {
        flush(native, &self.legacy, self.l);
        self.l = 0;
    }

    /// Records the pending enhanced barriers (`list7` is present whenever one
    /// is pending: [`route`] refused them otherwise).
    fn flush_enhanced(&mut self, list7: Option<&ID3D12GraphicsCommandList7>) {
        let Some(list7) = list7 else {
            return;
        };
        if self.t > 0 {
            // SAFETY: the first `t` entries were written; borrowed pointers only.
            let barriers =
                unsafe { std::slice::from_raw_parts(self.textures.as_ptr().cast::<D3D12_TEXTURE_BARRIER>(), self.t) };
            crate::texture::layout::record(list7, barriers);
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::note_barriers(list7, barriers);
            self.t = 0;
        }
        if self.g > 0 {
            let group = D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_GLOBAL,
                NumBarriers: self.g as u32,
                Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: self.globals.as_ptr().cast() },
            };
            // SAFETY: an open list; the first `g` entries were written.
            unsafe { list7.Barrier(std::slice::from_ref(&group)) };
            self.g = 0;
        }
    }
}

/// Records the first `filled` barriers of `batch`.
#[inline]
fn flush(native: &ListHandle, batch: &[MaybeUninit<D3D12_RESOURCE_BARRIER>; BATCH], filled: usize) {
    if filled == 0 {
        return;
    }
    // SAFETY: the first `filled` entries were written; the struct holds only
    // borrowed pointers, so the slice needs no drop.
    let barriers = unsafe { std::slice::from_raw_parts(batch.as_ptr().cast::<D3D12_RESOURCE_BARRIER>(), filled) };
    // SAFETY: a live, open host list; the resources are the title's live
    // native resources; the list copies the barriers before returning.
    unsafe { native.raw().ResourceBarrier(barriers) };
}

/// The borrowed host object behind a raw interface pointer the title passes.
#[inline]
fn native_ref<'a, T: Interface>(pointer: &'a This) -> Option<&'a T> {
    // SAFETY: the pointer is the title's live native interface (see the
    // module note); a null pointer is `None`.
    unsafe { T::from_raw_borrowed(&*std::ptr::from_ref(pointer).cast::<*mut c_void>()) }
}

/// `Dispatch(x, y, z)`: the host `Dispatch` on either list kind (a direct list
/// may dispatch). No call site on the five lists. The SDK slot
/// is `void`; the `HRESULT` in `rax` is for the host's own tests and the title
/// never reads it. More than 65,535 groups in x run as they are, up to the
/// tested [`MAX_WIDE_GROUPS`]; any other count past the D3D12 limit is the
/// named `dispatch-groups-over-limit` stop.
pub(super) extern "system" fn dispatch(this: This, x: u32, y: u32, z: u32) -> HRESULT {
    #[cfg(feature = "shader-capture")]
    if super::captured::begin(this) {
        let answer = dispatch(this, x, y, z);
        super::captured::end(this, true, Some(crate::measure::capture::bound::Call::Dispatch([x, y, z])));
        return answer;
    }
    match recording_any(this) {
        Ok(_) if groups_over_limit(x, y, z) && !wide_in_x(x, y, z) => refuse_groups(this, console_slot::DISPATCH, [x, y, z]),
        Ok(native) => {
            if let Some(copy) = super::depth_copy::take() {
                match super::depth_copy::record(this, &copy, [x, y, z]) {
                    Ok(true) => return S_OK,
                    Ok(false) => {}
                    Err(shape) => return refuse_with(this, console_slot::DISPATCH, &format!("{shape} {copy:?} groups={x}x{y}x{z}")),
                }
            }
            enginehook_telemetry::count_hot!(super::DISPATCHES);
            count_dispatch(this);
            #[cfg(feature = "telemetry")]
            super::unset_args::check(this, true);
            #[cfg(feature = "diagnostics")]
            super::traced_work::check(this, true, "dispatch");
            super::pass_time::work(this, native.raw(), crate::measure::gpu_time::Work::Dispatch);
            super::pass_time::dispatch_groups(this, [x, y, z]);
            // SAFETY: a live, open host list; plain group counts.
            let record = || unsafe { native.raw().Dispatch(x, y, z) };
            #[cfg(feature = "diagnostics")]
            super::trail::step(this, native, crate::measure::gpu_trail::steps::Work::Dispatch([x, y, z]), None, record);
            #[cfg(not(feature = "diagnostics"))]
            record();
            // VINT, 2026-12-30. The title producer always executes first.
            if let Err(shape) = super::reflections::after(this, native.raw()) {
                return refuse_shape(this, console_slot::DISPATCH, shape);
            }
            S_OK
        }
        Err(answer) => answer,
    }
}

/// The offsets of a buffer copy in the resources that hold the buffers: the
/// engine's own, past the bytes a chunk view's resource holds before it
/// ([`lead_of`]).
#[inline]
fn led_offsets((dst, dst_offset): (&ID3D12Resource, u64), (src, src_offset): (&ID3D12Resource, u64)) -> std::result::Result<(u64, u64), &'static str> {
    Ok((dst_offset + lead_of(dst)?, src_offset + lead_of(src)?))
}

/// Refuses a whole-resource copy with a buffer whose resource starts before
/// it: the copy would take the bytes of its neighbours.
#[inline]
pub(super) fn whole_resources(dst: &ID3D12Resource, src: &ID3D12Resource) -> std::result::Result<(), &'static str> {
    if lead_of(dst)? | lead_of(src)? == 0 { Ok(()) } else { Err("copy-resource-chunk-view") }
}

/// `CopyBufferRegion(dst, dstOffset, src, srcOffset, bytes)`: pass-through on
/// either list kind (five title sites, the generic resource copy among them).
pub(super) extern "system" fn copy_buffer_region(
    this: This,
    dst: This,
    dst_offset: u64,
    src: This,
    src_offset: u64,
    bytes: u64,
) {
    let Ok(native) = recording_any(this) else {
        return;
    };
    let (Some(dst), Some(src)) = (native_ref::<ID3D12Resource>(&dst), native_ref::<ID3D12Resource>(&src)) else {
        refuse_shape(this, console_slot::COPY_BUFFER_REGION, "copy-resource-null");
        return;
    };
    let (dst_offset, src_offset) = match led_offsets((dst, dst_offset), (src, src_offset)) {
        Ok(offsets) => offsets,
        Err(shape) => {
            refuse_shape(this, console_slot::COPY_BUFFER_REGION, shape);
            return;
        }
    };
    // SAFETY: a live, open host list and two live native resources.
    unsafe { native.raw().CopyBufferRegion(dst, dst_offset, src, src_offset, bytes) };
    crate::machine::memory::target_use::copy(dst.as_raw() as usize, src.as_raw() as usize);
    super::pass_time::cmd(this, super::pass_time::Cmd::Copy);
    title_readback_copy(this, dst);
}

/// A title copy into a buffer the title then reads on the CPU
/// (`crate::resource::readback_copy`): the list and its recording carry it.
/// One counter load while no such buffer is live.
#[inline]
fn title_readback_copy(this: This, dst: &ID3D12Resource) {
    if !crate::resource::readback_copy::any() {
        return;
    }
    if let Some(list) = this_ref(this) {
        if crate::resource::readback_copy::recorded(dst.as_raw() as usize, this as usize, list.generation()) {
            list.readback.note_title();
        }
    }
}

/// `CopyResource(dst, src)`: pass-through on either list kind. No call site on
/// the five lists.
pub(super) extern "system" fn copy_resource(this: This, dst: This, src: This) {
    let Ok(native) = recording_any(this) else {
        return;
    };
    let (Some(dst), Some(src)) = (native_ref::<ID3D12Resource>(&dst), native_ref::<ID3D12Resource>(&src)) else {
        refuse_shape(this, console_slot::COPY_RESOURCE, "copy-resource-null");
        return;
    };
    // SAFETY: live native resources; `GetDesc` reads their descriptions.
    let formats = unsafe { target_format::copies(|| dst.GetDesc().Format.0, || src.GetDesc().Format.0) };
    if let Err(shape) = formats.and_then(|()| whole_resources(dst, src)) {
        refuse_shape(this, console_slot::COPY_RESOURCE, shape);
        return;
    }
    // SAFETY: a live, open host list and two live native resources.
    unsafe { native.raw().CopyResource(dst, src) };
    crate::machine::memory::target_use::copy(dst.as_raw() as usize, src.as_raw() as usize);
    super::pass_time::cmd(this, super::pass_time::Cmd::Copy);
    title_readback_copy(this, dst);
}

/// `ResolveSubresource(dst, dstSub, src, srcSub, format)`: pass-through on the
/// direct list. No call site on the five lists.
pub(super) extern "system" fn resolve_subresource(
    this: This,
    dst: This,
    dst_subresource: u32,
    src: This,
    src_subresource: u32,
    format: u32,
) {
    let Ok(direct) = recording(this) else {
        return;
    };
    let (Some(dst), Some(src)) = (native_ref::<ID3D12Resource>(&dst), native_ref::<ID3D12Resource>(&src)) else {
        refuse_shape(this, console_slot::RESOLVE_SUBRESOURCE, "copy-resource-null");
        return;
    };
    // SAFETY: live native resources; `GetDesc` reads their descriptions.
    if let Err(shape) = unsafe { target_format::copies(|| dst.GetDesc().Format.0, || src.GetDesc().Format.0) } {
        refuse_shape(this, console_slot::RESOLVE_SUBRESOURCE, shape);
        return;
    }
    // The source is a target: its texels are in the format it was made in.
    let format = target_format::of(format);
    // SAFETY: a live, open host list and two live native resources.
    unsafe {
        direct
            .raw()
            .ResolveSubresource(dst, dst_subresource, src, src_subresource, DXGI_FORMAT(format as i32))
    };
    crate::machine::memory::target_use::copy(dst.as_raw() as usize, src.as_raw() as usize);
    super::pass_time::cmd(this, super::pass_time::Cmd::Resolve);
}

/// `ExecuteIndirect(signature, max, arguments, offset, count, countOffset)`:
/// the native command signature device slot `0x148` answered and the native
/// argument resource, passed through on either list kind.
pub(super) extern "system" fn execute_indirect(
    this: This,
    signature: This,
    max: u32,
    arguments: This,
    offset: u64,
    count: This,
    count_offset: u64,
) {
    // A small ring record is a direct draw of another pipeline, with a root
    // view of its own: not a call the capture describes.
    #[cfg(feature = "shader-capture")]
    if !super::indirect_mesh::ring_bound().is_some_and(super::mesh_limit::small) && super::captured::begin(this) {
        execute_indirect(this, signature, max, arguments, offset, count, count_offset);
        let call = super::captured::indirect(signature, max, arguments, offset, count, count_offset);
        let compute = matches!(&call, Some(crate::measure::capture::bound::Call::Indirect { work: crate::measure::capture::file::Work::Dispatch, .. }));
        super::captured::end(this, compute, call);
        return;
    }
    let Ok(native) = recording_any(this) else {
        return;
    };
    let Some(signature) = native_ref::<ID3D12CommandSignature>(&signature) else {
        refuse_shape(this, console_slot::EXECUTE_INDIRECT, "indirect-signature-null");
        return;
    };
    let Some(arguments) = native_ref::<ID3D12Resource>(&arguments) else {
        refuse_shape(this, console_slot::EXECUTE_INDIRECT, "indirect-arguments-null");
        return;
    };
    let count = native_ref::<ID3D12Resource>(&count);
    #[cfg(feature = "diagnostics")]
    for (what, buffer) in [("indirect-arguments", Some(arguments)), ("indirect-count", count)] {
        let Some(at) = buffer.map(|b| windows::core::Interface::as_raw(b) as usize) else { continue };
        if !crate::measure::va_check::holds_resource(at)
            && super::arena_cpu::refuse_outside_resource(this, console_slot::EXECUTE_INDIRECT, what, |user| {
                crate::measure::va_check::outside_resource(at, user)
            })
            .is_some()
        {
            return;
        }
    }
    // A mesh signature's record is its first count alone:
    // run as `(x, 1, 1)`.
    let mesh = super::indirect_mesh::is_mesh_signature(signature.as_raw() as usize);
    // The call site's decision (adapter seam `list/indirect-mesh`): its
    // producer stores host records. Only a mesh execute can carry it.
    let records = super::indirect_mesh::site_records();
    if records != super::indirect_mesh::Records::Console && !mesh {
        refuse_shape(this, console_slot::EXECUTE_INDIRECT, "indirect-mesh-host-not-mesh");
        return;
    }
    let mut plan = if mesh {
        match super::indirect_mesh::mesh_plan(max, count.is_some(), offset, records) {
            Ok(plan) => Some(plan),
            Err(shape) => {
                refuse_shape(this, console_slot::EXECUTE_INDIRECT, shape);
                return;
            }
        }
    } else {
        None
    };
    // A small record of the batch-cull ring: a direct draw of its limited
    // pipeline (`mesh_limit`), decided once here.
    let limit = match super::indirect_mesh::ring_bound() {
        Some(bound) => match super::quad_mask::limit(this, bound) {
            Ok(param) => param.map(|param| super::indirect_mesh::Records::Limited { bound, param }),
            Err(shape) => {
                refuse_shape(this, console_slot::EXECUTE_INDIRECT, shape);
                return;
            }
        },
        None => None,
    };
    enginehook_telemetry::count_hot!(super::EXECUTE_INDIRECTS);
    #[cfg(feature = "telemetry")]
    super::unset_args::check_indirect(this);
    #[cfg(feature = "diagnostics")]
    super::traced_work::check_indirect(this);
    match (limit, plan.as_mut()) {
        (Some(records), Some(plan)) => {
            plan.records = records;
            count_limited_draw(this);
        }
        // What came before only read: left out here, the record leaves nothing.
        _ if !count_draw(this) => return,
        _ => {}
    }
    // Graphics consumers may also arrive through mesh or indirect draws.
    let _reflection = super::reflections::bind(this, native.raw());
    if let Some(plan) = plan {
        let list = this_ref(this);
        // Full measuring tier only: the execute joins the list's run of
        // consecutive mesh executes, timed per run (`gpu_time::mesh`).
        super::pass_time::mesh(this, native.raw(), arguments.as_raw() as usize, offset);
        #[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
        if let Some(list) = list {
            crate::measure::mesh_groups::executed(this as usize, list.draw.change_key());
        }
        let recorded = super::indirect_mesh::record(
            native.raw(),
            list.and_then(|list| list.barriers.as_ref()),
            list.and_then(|list| list.data_allocator()),
            signature,
            arguments,
            plan,
            |at| {
                if at == 0 {
                    super::pass_time::mesh_sample(this, native.raw(), arguments, offset);
                }
            },
        );
        if let Err(shape) = recorded {
            refuse_shape(this, console_slot::EXECUTE_INDIRECT, shape);
        }
        return;
    }
    super::pass_time::work(this, native.raw(), crate::measure::gpu_time::Work::Indirect);
    super::pass_time::indirect_groups(this, native.raw(), signature.as_raw() as usize, arguments, offset);
    // SAFETY: a live, open host list; live native signature and resources.
    let record = || unsafe {
        native
            .raw()
            .ExecuteIndirect(signature, max, arguments, offset, count, count_offset)
    };
    #[cfg(feature = "diagnostics")]
    {
        // SAFETY: a live buffer.
        let at = unsafe { arguments.GetGPUVirtualAddress() } + offset;
        super::trail::step(this, native, crate::measure::gpu_trail::steps::Work::Indirect(at), Some((arguments, offset)), record);
    }
    #[cfg(not(feature = "diagnostics"))]
    record();
}

/// The query types both SDKs share (`OCCLUSION` .. `SO_STATISTICS_STREAM3`);
/// the console-only `PREDICATION_STATUS` (12) has no host query.
const LAST_QUERY_TYPE: u32 = 7;

/// The refusal a `BeginQuery` type answers, or `None` for a type the host
/// begins. Beyond [`LAST_QUERY_TYPE`] is `query-type` (as `EndQuery`);
/// `TIMESTAMP` (2) is `begin-query-timestamp`: both SDKs only *end* a
/// timestamp, so a begin on one is a shape the host cannot take.
pub(super) fn begin_query_refusal(kind: u32) -> Option<&'static str> {
    if kind > LAST_QUERY_TYPE {
        Some("query-type")
    } else if kind == D3D12_QUERY_TYPE_TIMESTAMP.0 as u32 {
        Some("begin-query-timestamp")
    } else {
        None
    }
}

/// `BeginQuery(heap, type, index)`: the query record's `+0x58` heap and
/// `+0x68` type. The native query heap the device slot `0x138` answered,
/// passed through like [`end_query`]. The record creator fixes the type by
/// record kind `+0x3a`: 1 -> `OCCLUSION` (0) on an occlusion heap, 4 ->
/// `PIPELINE_STATISTICS` (3) on a statistics heap; kind 2 is the value-write
/// form and never reaches this slot. Any other type stops by name.
pub(super) extern "system" fn begin_query(this: This, heap: This, kind: u32, index: u32) {
    let Ok(native) = recording_any(this) else {
        return;
    };
    if let Some(shape) = begin_query_refusal(kind) {
        refuse_shape(this, console_slot::BEGIN_QUERY, &format!("{shape} type={kind} index={index}"));
        return;
    }
    let Some(heap) = native_ref::<ID3D12QueryHeap>(&heap) else {
        refuse_shape(this, console_slot::BEGIN_QUERY, "query-heap-null");
        return;
    };
    // SAFETY: a live, open host list and a live native query heap.
    unsafe { native.raw().BeginQuery(heap, D3D12_QUERY_TYPE(kind as i32), index) };
    if let Some(bound) = bound(this) {
        bound.begin_query();
    }
}

/// `EndQuery(heap, type, index)`: the native query heap device slot `0x138`
/// answered, passed through on either list kind.
pub(super) extern "system" fn end_query(this: This, heap: This, kind: u32, index: u32) {
    let Ok(native) = recording_any(this) else {
        return;
    };
    if kind > LAST_QUERY_TYPE {
        refuse_shape(this, console_slot::END_QUERY, "query-type");
        return;
    }
    let Some(heap) = native_ref::<ID3D12QueryHeap>(&heap) else {
        refuse_shape(this, console_slot::END_QUERY, "query-heap-null");
        return;
    };
    // SAFETY: a live, open host list and a live native query heap.
    unsafe { native.raw().EndQuery(heap, D3D12_QUERY_TYPE(kind as i32), index) };
    if kind < D3D12_QUERY_TYPE_TIMESTAMP.0 as u32 && this_ref(this).is_some_and(|list| list.draw.partial()) {
        enginehook_telemetry::count!(super::quad_mask::MASKED_IN_OCCLUSION);
    }
    // A timestamp is only ended; every other type closes its `BeginQuery`.
    if kind != D3D12_QUERY_TYPE_TIMESTAMP.0 as u32
        && let Some(bound) = bound(this)
    {
        bound.end_query();
    }
}

/// `ResolveQueryData(heap, type, start, count, buffer, offset)`: the native
/// query heap and the native readback resource, passed through. The offset
/// must be 8-byte aligned, as both SDKs require (`query-resolve-offset`).
pub(super) extern "system" fn resolve_query_data(
    this: This,
    heap: This,
    kind: u32,
    start: u32,
    count: u32,
    buffer: This,
    offset: u64,
) {
    let Ok(native) = recording_any(this) else {
        return;
    };
    if kind > LAST_QUERY_TYPE {
        refuse_shape(this, console_slot::RESOLVE_QUERY_DATA, "query-type");
        return;
    }
    if offset % 8 != 0 {
        refuse_shape(this, console_slot::RESOLVE_QUERY_DATA, "query-resolve-offset");
        return;
    }
    let (Some(heap), Some(buffer)) = (native_ref::<ID3D12QueryHeap>(&heap), native_ref::<ID3D12Resource>(&buffer)) else {
        refuse_shape(this, console_slot::RESOLVE_QUERY_DATA, "query-heap-null");
        return;
    };
    // SAFETY: a live, open host list, a live query heap and a live resource.
    unsafe {
        native
            .raw()
            .ResolveQueryData(heap, D3D12_QUERY_TYPE(kind as i32), start, count, buffer, offset)
    };
}
