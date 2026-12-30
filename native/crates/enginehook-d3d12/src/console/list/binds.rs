//! The draw-path binds: pipeline, root signatures, render targets and clears.
//!
//! Every object these slots receive is already native, so each slot is one
//! check and the host call:
//! - **Pipeline** (`0xc8`): the title passes the pipeline object the device's
//!   pipeline slots published
//!   ([`PipelineObject`](crate::pipeline::PipelineObject)); the host
//!   `ID3D12PipelineState` is its `+0x30` field. The object is proved by its
//!   table's `QueryInterface` entry before `+0x30` is read.
//! - **Root signature** (`0x108`/`0x110`): the
//!   [`RootSignatureObject`](crate::pipeline::RootSignatureObject) the device
//!   published, proved by its table, host signature at `+0x10`.
//! - **Render targets / clears** (`0x190`, `0x198`, `0x1a0`): the handles are
//!   native CPU handles of the plain RTV/DSV heaps device slot `0x70` created
//!   (the view
//!   object's `+0x20`). Each handle is range-checked against
//!   the heap registry ([`crate::descriptor::heaps`]) and passed unchanged.
//!   The title's "no depth" is a pointer to the 8-byte sentinel
//!   `0x0000FFFFFFFFFFFF`, which is the host's null DSV.
//!
//! Cost: a pointer test, one or two dependent loads (object proof) or one
//! registry scan of at most six live heaps plus one subtraction per handle,
//! then the host call. Nothing allocates, locks or is remembered.

use super::*;
use crate::descriptor::heaps;
use crate::pipeline::{PipelineObject, RootSignatureObject, NO_WORDS_PARAM};
use crate::machine::memory::target_use::{self, Use};
use windows::Win32::Graphics::Direct3D12::{ID3D12PipelineState, D3D12_CLEAR_FLAGS};

/// The title's null depth handle: the low 48 bits all set
/// (`{dword 0xFFFFFFFF, word 0xFFFF}`).
pub(super) const NULL_DEPTH: u64 = 0x0000_FFFF_FFFF_FFFF;
/// The eight colour targets a pipeline covers.
const MAX_TARGETS: u32 = 8;
/// `D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL` (SDK values 1 and 2).
const CLEAR_FLAGS: u32 = 0x3;

/// The host pipeline of the console pipeline object `pointer`, or `None` when
/// the pointer is not one the device published.
///
/// The proof is the object's table: its slot 0 is the pipeline object's own
/// `QueryInterface`, which no other table carries.
#[inline]
pub(super) fn pipeline_of(pointer: This) -> Option<&'static ID3D12PipelineState> {
    pipeline_object_of(pointer).map(PipelineObject::host)
}

/// The console pipeline object `pointer`, proved as in [`pipeline_of`].
#[inline]
pub(super) fn pipeline_object_of(pointer: This) -> Option<&'static PipelineObject> {
    if pointer.is_null() || (pointer as usize) % std::mem::align_of::<Object>() != 0 {
        return None;
    }
    // SAFETY: a non-null aligned object pointer the title passes; its first
    // word is the object base's table pointer, read before any other field.
    let table = unsafe { *pointer.cast::<*const *const ()>() };
    if table.is_null() {
        return None;
    }
    // SAFETY: a published object's table has at least its `QueryInterface`.
    let query = unsafe { *table };
    if !std::ptr::eq(query, crate::pipeline::pipeline_query_interface as *const ()) {
        return None;
    }
    // SAFETY: the table proved the box is a `PipelineObject`, which lives
    // until its final release.
    Some(unsafe { &*pointer.cast::<PipelineObject>() })
}

/// Binds the two shader-visible heaps on the list once per recording
/// generation, before the first root signature or table needs them. `false`
/// while either heap does not exist yet.
#[inline]
pub(super) fn heaps_once(
    list: &ConsoleList,
    native: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList,
) -> bool {
    if list.heaps_bound.load(Ordering::Relaxed) {
        return true;
    }
    if !heaps::bind_to(native) {
        return false;
    }
    list.heaps_bound.store(true, Ordering::Relaxed);
    true
}

/// The native handles of one `OMSetRenderTargets`: up to eight colour
/// handles (one with `single`) and the optional depth handle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NativeTargets {
    pub(super) colors: [D3D12_CPU_DESCRIPTOR_HANDLE; MAX_TARGETS as usize],
    pub(super) depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
}

/// The decision of one `OMSetRenderTargets`: at most eight targets; every
/// engine colour handle translated to its native RTV handle
/// ([`heaps::native_rtv`]; with `single`, the one range start, whose index
/// range the identity RTV heap keeps contiguous); the depth handle, unless it
/// is the title's null sentinel (bound as null), translated with
/// [`heaps::native_dsv`]. A handle outside the live heaps is named. No
/// allocation: the answer is a stack array.
pub(super) fn render_targets_plan(
    targets: &[D3D12_CPU_DESCRIPTOR_HANDLE],
    count: u32,
    single: bool,
    depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
) -> std::result::Result<NativeTargets, &'static str> {
    if count > MAX_TARGETS {
        return Err("render-targets-count");
    }
    let mut colors = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); MAX_TARGETS as usize];
    let used = if single { targets.len().min(1) } else { targets.len() };
    for (slot, target) in targets.iter().take(used).enumerate() {
        colors[slot] = heaps::native_rtv(*target).ok_or("render-target-outside-heap")?;
    }
    let depth = match depth {
        Some(handle) if handle.ptr as u64 & NULL_DEPTH != NULL_DEPTH => {
            Some(heaps::native_dsv(handle).ok_or("depth-stencil-outside-heap")?)
        }
        _ => None,
    };
    Ok(NativeTargets { colors, depth })
}

/// `SetPipelineState(pipeline)`: the host pipeline the console object holds,
/// on either list kind. A pointer that is not a published pipeline object is
/// the named `pipeline-foreign`.
///
/// While a partial quad mask is set (`OMSetSampleMaskX`, [`super::quad_mask`])
/// the draw binds the pipeline's masked variant, if the mask is still partial
/// then: the engine sends a draw's mask after its pipeline.
pub(super) extern "system" fn set_pipeline_state(this: This, pipeline: This) {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(native) = recording_state_any(this) else {
        return;
    };
    let Some(object) = pipeline_object_of(pipeline) else {
        refuse_shape(this, console_slot::SET_PIPELINE_STATE, "pipeline-foreign");
        return;
    };
    #[cfg(feature = "diagnostics")]
    crate::present::probe::log_pipeline(windows::core::Interface::as_raw(object.host()) as usize);
    super::pass_time::pipeline(this, windows::core::Interface::as_raw(object.host()) as usize);
    let Some(host) = super::quad_mask::bind_pipeline(this, object) else {
        return;
    };
    // A run's trial of a tuning: the frame's form of the program.
    let host = object.turned(host);
    super::trail::bound(this);
    #[cfg(feature = "telemetry-full")]
    note_pipeline_set(this, object, host);
    #[cfg(feature = "telemetry")]
    if object.first_bind() {
        enginehook_telemetry::count!(super::PIPELINES_FIRST_BOUND);
        super::quad_mask::note_first_bind(this, object);
    }
    // The pipeline the native list holds already: D3D12 would change nothing.
    let bound = bound(this);
    if !bound.as_deref().is_some_and(|held| held.holds_pipeline(host)) {
        object.bind_host(native.raw(), host);
        if let Some(bound) = bound {
            bound.pipeline(host);
        }
    }
    // The object's own depth bias, where the list sets it: after the bind,
    // and for another object on the pipeline the list holds.
    super::depth_bias::after_bind(this, object);
}

/// The telemetry build's pipeline-switch counts: every set, the sets
/// naming the pipeline the list already holds.
#[cfg(feature = "telemetry-full")]
#[inline]
fn note_pipeline_set(this: This, object: &PipelineObject, host: &ID3D12PipelineState) {
    enginehook_telemetry::count!(super::PIPELINE_SETS);
    if bound(this).is_some_and(|held| held.holds_pipeline(host)) {
        enginehook_telemetry::count!(super::PIPELINE_REPEATS);
    }
}

/// The telemetry build's root-signature switch counts, read before the
/// bind replaces the held signature.
#[cfg(feature = "telemetry-full")]
#[inline]
fn note_signature_set(held: &super::carry::Bound, compute: bool, object: &RootSignatureObject) {
    enginehook_telemetry::count!(super::ROOT_SIGNATURE_SETS);
    if held.holds_signature(compute, object) {
        enginehook_telemetry::count!(super::ROOT_SIGNATURE_REPEATS);
    }
}

/// The view-words root SRV a root-signature bind sets after the signature
/// (`descriptor/view_word.rs`): its index and the identity heap's words
/// buffer. `None` for a signature without it; before the identity heap the
/// named refusal `view-words-missing`.
#[inline]
fn view_words(this: This, slot: usize, object: &RootSignatureObject) -> Option<(u32, u64)> {
    let param = object.words_param();
    if param == NO_WORDS_PARAM {
        return None;
    }
    match crate::descriptor::identity::get() {
        Some(heap) => Some((param, heap.words_va())),
        None => {
            refuse_shape(this, slot, "view-words-missing");
            None
        }
    }
}

/// `SetComputeRootSignature(root)`: on either list kind.
pub(super) extern "system" fn set_compute_root_signature(this: This, root: This) {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(native) = recording_state_any(this) else {
        return;
    };
    let Some(object) = RootSignatureObject::from_console_pointer(root as usize as u64) else {
        refuse_shape(this, console_slot::SET_COMPUTE_ROOT_SIGNATURE, "root-signature-foreign");
        return;
    };
    if let Some(list) = this_ref(this) {
        heaps_once(list, native.raw());
    }
    let mut bound = bound(this);
    // The signature the native list holds already: D3D12 keeps it and its
    // arguments.
    if !bound.as_deref().is_some_and(|held| held.holds_signature(true, object)) {
        // SAFETY: a live, open host list and a live host root signature.
        unsafe { native.raw().SetComputeRootSignature(object.host()) };
    }
    if let Some(bound) = bound.as_deref_mut() {
        #[cfg(feature = "telemetry-full")]
        note_signature_set(bound, true, object);
        bound.root_signature(true, object);
    }
    if let Some((param, va)) = view_words(this, console_slot::SET_COMPUTE_ROOT_SIGNATURE, object)
        && !bound.as_deref().is_some_and(|held| held.holds_srv(true, param, va))
    {
        // SAFETY: the bound signature declares the root SRV at `param`; the
        // words buffer lives for the process.
        unsafe { native.raw().SetComputeRootShaderResourceView(param, va) };
        if let Some(bound) = bound {
            bound.root_view(true, param, va, false);
        }
    }
}

/// `SetGraphicsRootSignature(root)`: on the direct list.
pub(super) extern "system" fn set_graphics_root_signature(this: This, root: This) {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(direct) = recording_state(this) else {
        return;
    };
    let Some(object) = RootSignatureObject::from_console_pointer(root as usize as u64) else {
        refuse_shape(this, console_slot::SET_GRAPHICS_ROOT_SIGNATURE, "root-signature-foreign");
        return;
    };
    if let Some(list) = this_ref(this) {
        heaps_once(list, direct.raw());
    }
    let mut bound = bound(this);
    // As for the compute bind.
    if !bound.as_deref().is_some_and(|held| held.holds_signature(false, object)) {
        // SAFETY: a live, open host list and a live host root signature.
        unsafe { direct.raw().SetGraphicsRootSignature(object.host()) };
    }
    super::pass_time::root_signature(this, windows::core::Interface::as_raw(object.host()) as usize);
    if let Some(bound) = bound.as_deref_mut() {
        #[cfg(feature = "telemetry-full")]
        note_signature_set(bound, false, object);
        bound.root_signature(false, object);
    }
    if let Some((param, va)) = view_words(this, console_slot::SET_GRAPHICS_ROOT_SIGNATURE, object)
        && !bound.as_deref().is_some_and(|held| held.holds_srv(false, param, va))
    {
        // SAFETY: as for the compute bind.
        unsafe { direct.raw().SetGraphicsRootShaderResourceView(param, va) };
        if let Some(bound) = bound {
            bound.root_view(false, param, va, false);
        }
    }
    // A new signature starts with no root arguments: a partial quad mask is
    // written again into its constant.
    super::quad_mask::bind_root_signature(this, direct, object);
}

/// `OMSetRenderTargets(count, handles, single, depth)` (`r8=&handles`,
/// `r9=FALSE`, stack `&dsv`).
pub(super) extern "system" fn om_set_render_targets(
    this: This,
    count: u32,
    handles: *const D3D12_CPU_DESCRIPTOR_HANDLE,
    single: i32,
    depth: *const D3D12_CPU_DESCRIPTOR_HANDLE,
) {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(direct) = recording_state(this) else {
        return;
    };
    if count > MAX_TARGETS {
        refuse_shape(this, console_slot::OM_SET_RENDER_TARGETS, "render-targets-count");
        return;
    }
    if count > 0 && handles.is_null() {
        refuse_shape(this, console_slot::OM_SET_RENDER_TARGETS, "render-targets-null");
        return;
    }
    let single = single != 0;
    // SAFETY: the SDK prototype names `count` handles (one with `single`) or
    // null, and an optional depth handle.
    let targets = unsafe { items(handles, if single { count.min(1) } else { count }) };
    let depth_value = unsafe { depth.as_ref() }.copied();
    let plan = match render_targets_plan(targets, count, single, depth_value) {
        Ok(plan) => plan,
        Err(shape) => {
            refuse_shape(this, console_slot::OM_SET_RENDER_TARGETS, shape);
            return;
        }
    };
    enginehook_telemetry::count!(super::RT_SETS);
    #[cfg(feature = "diagnostics")]
    crate::present::probe::log_targets(&plan.colors[..count as usize], plan.depth.is_some());
    // SAFETY: a live, open host list; `plan` holds the translated native
    // handles and lives for the call; the list copies what it keeps.
    unsafe {
        direct.raw().OMSetRenderTargets(
            count,
            (count > 0).then_some(plan.colors.as_ptr()),
            single,
            plan.depth.as_ref().map(std::ptr::from_ref),
        )
    };
    let used = if single { count.min(1) } else { count };
    for color in &plan.colors[..used as usize] {
        target_use::used(color.ptr, Use::Target);
    }
    if let Some(depth) = plan.depth {
        target_use::used(depth.ptr, Use::Depth);
    }
    super::pass_time::targets(this, direct.raw(), &plan.colors[..used as usize], plan.depth);
    if let Some(bound) = bound(this) {
        bound.targets(count, &plan.colors, single, plan.depth);
    }
}

/// `ClearRenderTargetView(rtv, color, count, rects)`.
pub(super) extern "system" fn clear_render_target_view(
    this: This,
    rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
    color: *const [f32; 4],
    count: u32,
    rects: *const D3D12_RECT,
) {
    let Ok(direct) = recording(this) else {
        return;
    };
    let Some(rtv) = heaps::native_rtv(rtv) else {
        refuse_shape(this, console_slot::CLEAR_RENDER_TARGET_VIEW, "render-target-outside-heap");
        return;
    };
    // SAFETY: the SDK prototype names four floats.
    let Some(color) = (unsafe { color.as_ref() }) else {
        refuse_shape(this, console_slot::CLEAR_RENDER_TARGET_VIEW, "clear-color-null");
        return;
    };
    // SAFETY: the SDK prototype names `count` rects or null.
    let rects = unsafe { items(rects, count) };
    enginehook_telemetry::count!(super::RT_CLEARS);
    target_use::used(rtv.ptr, Use::Clear);
    crate::texture::clear::check_color(rtv.ptr, color, rects.is_empty());
    #[cfg(feature = "diagnostics")]
    crate::present::probe::log_clear(rtv, color);
    #[cfg(feature = "diagnostics")]
    crate::present::probe::log_wide_clear(rtv);
    // SAFETY: a live, open host list; a checked RTV handle; caller arrays that
    // live for the call.
    unsafe {
        direct
            .raw()
            .ClearRenderTargetView(rtv, color, (!rects.is_empty()).then_some(rects))
    };
    super::pass_time::cmd(this, super::pass_time::Cmd::Clear);
}

/// `ClearDepthStencilView(dsv, flags, depth, stencil, count, rects)`. `flags`
/// must name depth, stencil or both (`clear-depth-flags` otherwise).
pub(super) extern "system" fn clear_depth_stencil_view(
    this: This,
    dsv: D3D12_CPU_DESCRIPTOR_HANDLE,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const D3D12_RECT,
) {
    let Ok(direct) = recording(this) else {
        return;
    };
    if flags == 0 || flags & !CLEAR_FLAGS != 0 {
        refuse_shape(this, console_slot::CLEAR_DEPTH_STENCIL_VIEW, "clear-depth-flags");
        return;
    }
    let Some(dsv) = heaps::native_dsv(dsv) else {
        refuse_shape(this, console_slot::CLEAR_DEPTH_STENCIL_VIEW, "depth-stencil-outside-heap");
        return;
    };
    // SAFETY: the SDK prototype names `count` rects or null.
    let rects = unsafe { items(rects, count) };
    crate::texture::clear::check_depth(dsv.ptr, flags, depth, stencil, rects.is_empty());
    target_use::used(dsv.ptr, Use::Clear);
    // SAFETY: a live, open host list; a checked DSV handle; a caller slice
    // that lives for the call.
    unsafe {
        direct.raw().ClearDepthStencilView(
            dsv,
            D3D12_CLEAR_FLAGS(flags as i32),
            depth,
            stencil,
            (!rects.is_empty()).then_some(rects),
        )
    };
    super::pass_time::cmd(this, super::pass_time::Cmd::Clear);
}

/// `ClearState(pipeline)`: the host `ClearState` on the direct list, with the
/// optional pipeline resolved as in `SetPipelineState`. The host clear unbinds
/// the descriptor heaps, so the next root bind binds them again. No call site
/// on the five lists.
pub(super) extern "system" fn clear_state(this: This, pipeline: This) {
    let Ok(direct) = recording_state(this) else {
        return;
    };
    let host = if pipeline.is_null() {
        None
    } else {
        match pipeline_of(pipeline) {
            Some(host) => Some(host),
            None => {
                refuse_shape(this, console_slot::CLEAR_STATE, "pipeline-foreign");
                return;
            }
        }
    };
    // SAFETY: a live, open host list and an optional live host pipeline.
    unsafe { direct.raw().ClearState(host) };
    if let Some(list) = this_ref(this) {
        list.draw.forget_unsettled();
        // The host clear puts the rate back to 1x1.
        super::shading_rate::count_draws(list);
        list.rate.reset();
    }
    if let Some(bound) = bound(this) {
        bound.clear_state(host);
    }
    if let Some(object) = pipeline_object_of(pipeline) {
        super::depth_bias::after_bind(this, object);
    }
    if let Some(list) = this_ref(this) {
        list.heaps_bound.store(false, Ordering::Relaxed);
    }
}
