//! The pixel-order and quad-mask console calls of the draw flush:
//! `SetPixelShaderDepthForceZOrderX` (`+0x258`) and `OMSetSampleMaskX` (`+0x470`).
//!
//! # `+0x258`: a counted no-op checked against the bound pipeline
//!
//! The force flag is a per-pixel-shader fact (stage record byte `0x0D` bit 6) and the engine
//! sends it only when the bound pixel shader's flag changes. The host form is in the pipeline:
//! the pixel stage was translated with the flag ([`crate::pipeline::PixelForm`]), so the call has
//! no host operation. It is checked against the bound pipeline (one pointer read and one byte)
//! and a disagreement is counted and warned once, never guessed around: `0` and `1` are the only
//! values the engine passes, any other is the named `z-order-value`.
//!
//! # `+0x470`: the 2x2 quad mask
//!
//! The argument is the 64-bit `QuadSampleMask` (`rdx = [ctx+0x12360]`, re-read): 16 sample bits
//! per pixel of the quad, lanes `X0Y0, X1Y0, X0Y1, X1Y1` (`PA_SC_AA_MASK_X0Y0_X1Y0/X0Y1_X1Y1`).
//! On a 1x target each pixel has one sample, bit 0 of its lane, so the mask folds to four pixel
//! bits. `-1` (the default) and every fold to `0b1111` draw every pixel: the plain pipeline. A
//! partial fold binds the pipeline's masked variant, whose pixel program discards by its quad
//! position against the 4-bit root constant the root-signature create appended
//! ([`crate::pipeline::append_mask_param`]).
//!
//! Per-draw cost: the engine re-sends the mask each draw while it is partial,
//! so an unchanged value is one byte load and a compare. A change writes the
//! 4-byte root constant and, between full and partial, switches the bound
//! pipeline (the variant is a pointer the base object holds). The flush binds a
//! draw's pipeline before it sends the draw's mask, so a bind under a partial
//! mask cannot know the variant: it binds the base with [`DEFERRED`] set, and
//! the draw takes the variant if the mask is still partial. A variant left
//! for later is asked for at the base's first bind.
//!
//! # A masked draw whose variant is not there
//!
//! It is left out: with the plain
//! pipeline it would be solid, and no recording thread waits for a make. The
//! decision is [`settle`]'s, in `count_draw`, before the first native call of
//! the draw: the slot returns as for a recorded one, and nothing of the list
//! changes, so the next draw decides again. A dispatch comes there too, but its
//! pipeline has no masked variant and is never late.
//!
//! # Limited mesh draws
//!
//! A small ring record is drawn with the bound pipeline's limited variant
//! ([`super::mesh_limit`]), once that exists: until then ([`limited_now`]) the
//! record keeps its `ExecuteIndirect` with the base bound, the same draw, and
//! the variant is loaded meanwhile. [`LIMITED`] in the mask byte says the host list
//! holds it while the title believes in the base: [`limit`] sets it and binds
//! the variant once, so consecutive limited draws of one pipeline bind nothing;
//! the next draw of any other kind binds the base back ([`settle`], one byte
//! test in `count_draw`), or the masked one. A `SetPipelineState` the engine's flush makes inside
//! a ring execute binds the variant at once.
//!
//! State per list: the bound pipeline pointer, the mask byte and the bound
//! root signature's constant index. They are the binding facts this layer needs
//! to answer the next call, not a record of the engine's state; a list reset
//! clears them (D3D12's own reset returns the list to "nothing bound").

use std::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize};

use super::*;
use crate::pipeline::measure::first_used;
use crate::pipeline::{NO_MASK_PARAM, NO_MESH_LIMIT_PARAM, PipelineObject, RootSignatureObject};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

/// No root signature bound on this list yet.
const NO_ROOT_SIGNATURE: u32 = NO_MASK_PARAM - 1;

/// The full mask: every pixel of the quad drawn.
const FULL: u8 = 0b1111;

/// The partial-mask flag in [`PixelDraw::mask`]; the low four bits are the mask.
const PARTIAL: u8 = 0x10;

/// The host list holds the bound pipeline's limited variant, in
/// [`PixelDraw::mask`].
const LIMITED: u8 = 0x20;

/// The mask is partial and the host list holds the plain pipeline: the next
/// draw binds the variant. Never set together with [`LIMITED`].
const DEFERRED: u8 = 0x40;

/// The list's pixel-draw binding facts.
#[derive(Debug)]
pub struct PixelDraw {
    /// The [`PipelineObject`] bound by the last `SetPipelineState`, or 0.
    bound: AtomicUsize,
    /// 0 for the full mask, else [`PARTIAL`] | the four pixel bits; with
    /// [`LIMITED`] while the limited variant is bound, or [`DEFERRED`].
    mask: AtomicU8,
    /// The bound graphics root signature's mask constant index,
    /// [`NO_MASK_PARAM`] when it has none, [`NO_ROOT_SIGNATURE`] before any.
    param: AtomicU32,
    /// Its record-address index, or `NO_MESH_LIMIT_PARAM`.
    limit_param: AtomicU32,
}

impl PixelDraw {
    pub const fn new() -> Self {
        Self {
            bound: AtomicUsize::new(0),
            mask: AtomicU8::new(0),
            param: AtomicU32::new(NO_ROOT_SIGNATURE),
            limit_param: AtomicU32::new(NO_MESH_LIMIT_PARAM),
        }
    }

    /// Back to "nothing bound, full mask" at a list reset.
    pub fn reset(&self) {
        self.bound.store(0, Ordering::Relaxed);
        self.mask.store(0, Ordering::Relaxed);
        self.param.store(NO_ROOT_SIGNATURE, Ordering::Relaxed);
        self.limit_param.store(NO_MESH_LIMIT_PARAM, Ordering::Relaxed);
    }

    /// Whether a draw that is not a limited one needs another host pipeline
    /// than the list holds.
    #[inline]
    pub(super) fn unsettled(&self) -> bool {
        self.mask.load(Ordering::Relaxed) & (LIMITED | DEFERRED) != 0
    }

    /// Whether the mask leaves out some pixels of each quad.
    #[inline]
    pub(super) fn partial(&self) -> bool {
        self.mask.load(Ordering::Relaxed) & PARTIAL != 0
    }

    /// The host list was cleared: it holds the pipeline the clear named.
    pub(super) fn forget_unsettled(&self) {
        self.mask.store(self.mask.load(Ordering::Relaxed) & !(LIMITED | DEFERRED), Ordering::Relaxed);
    }

    /// The bound pipeline's parts for the mesh group histogram.
    #[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
    pub(super) fn change_key(&self) -> crate::measure::mesh_change::Key {
        self.bound().map(|object| object.change_key).unwrap_or_default()
    }

    /// The bound pipeline's programs, for the hang report's trail.
    pub(super) fn programs(&self) -> crate::measure::gpu_trail::Programs {
        self.bound().map(|object| object.programs).unwrap_or_default()
    }

    /// Which root parameters the bound pipeline's programs read.
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    pub(super) fn reads(&self) -> Option<&'static crate::pipeline::Reads> {
        self.bound().map(|object| &object.reads)
    }

    fn bound(&self) -> Option<&'static PipelineObject> {
        let at = self.bound.load(Ordering::Relaxed);
        // SAFETY: the pointer a `SetPipelineState` on this list proved; the
        // engine keeps a pipeline it bound alive while the list records.
        (at != 0).then(|| unsafe { &*(at as *const PipelineObject) })
    }
}

impl Default for PixelDraw {
    fn default() -> Self {
        Self::new()
    }
}

static Z_ORDER_CALLS: Site = Site::new("console/list", "z-order-in-pipeline");
static Z_ORDER_MISMATCH: Site = Site::new("console/list", "z-order-pipeline-mismatch");
static MASK_CALLS: Site = Site::new("console/list", "quad-mask");

enginehook_telemetry::counters! {
    pub Z_ORDER_CHECKED = "console/list-z-order-checked";
    pub Z_ORDER_DISAGREES = "console/list-z-order-disagrees";
    pub QUAD_MASK_CALLS = "console/list-quad-mask-calls";
    pub QUAD_MASK_CHANGES = "console/list-quad-mask-changes";
    // An occlusion query that ended under a partial mask. A masked program
    // that keeps the early depth test lets it count the pixels the mask
    // leaves out, which the console does not.
    pub MASKED_IN_OCCLUSION = "console/list-masked-in-occlusion";
    // Draws left out because their masked variant was not there yet, and those
    // of them inside an open query, which counts nothing for them.
    pub MASKED_LEFT_OUT = "console/list-masked-left-out";
    pub LEFT_OUT_IN_QUERY = "console/list-masked-left-out-in-query";
}

/// The four pixel bits of a 64-bit quad mask on a 1x target: bit 0 of each
/// 16-bit lane, lane `i` at bit `i` (`x | y << 1` inside the quad).
pub const fn fold(quad_mask: u64) -> u8 {
    let mut bits = 0;
    let mut lane = 0;
    while lane < 4 {
        bits |= (((quad_mask >> (16 * lane)) & 1) as u8) << lane;
        lane += 1;
    }
    bits
}

/// `SetPixelShaderDepthForceZOrderX(force)`: the counted no-op above.
pub(super) extern "system" fn set_pixel_shader_depth_force_z_order_x(this: This, force: i32) -> HRESULT {
    let Some(list) = this_ref(this) else {
        return E_INVALIDARG;
    };
    let force = match force {
        0 => false,
        1 => true,
        _ => return refuse_shape(this, console_slot::SET_PIXEL_SHADER_DEPTH_FORCE_Z_ORDER_X, "z-order-value"),
    };
    enginehook_telemetry::count!(Z_ORDER_CHECKED);
    Z_ORDER_CALLS.observe(|| format!("force={force}"));
    if let Some(bound) = list.draw.bound()
        && bound.force_z_order() != force
    {
        enginehook_telemetry::count!(Z_ORDER_DISAGREES);
        Z_ORDER_MISMATCH.ignore(|| format!("force={force} pipeline={}", bound.force_z_order()));
    }
    S_OK
}

/// `OMSetSampleMaskX(quadMask)`: the quad mask above.
pub(super) extern "system" fn sample_mask(this: This, quad_mask: u64) -> HRESULT {
    let Ok(direct) = recording_state(this) else {
        return E_INVALIDARG;
    };
    let Some(list) = this_ref(this) else {
        return E_INVALIDARG;
    };
    enginehook_telemetry::count!(QUAD_MASK_CALLS);
    let bits = fold(quad_mask);
    let next = if bits == FULL { 0 } else { PARTIAL | bits };
    let held = list.draw.mask.load(Ordering::Relaxed);
    let deferred = held & DEFERRED != 0;
    let (before, mut limited) = (held & !(LIMITED | DEFERRED), held & LIMITED);
    if next == before {
        return S_OK;
    }
    // The limited form for the new mask is not there: back to the base's; a
    // limited draw decides again (`limit`).
    if limited != 0 && list.draw.bound().is_none_or(|bound| limited_now(bound, next).is_none()) {
        limited = 0;
    }
    if bits == FULL && quad_mask != u64::MAX && list.draw.bound().is_some_and(|p| p.masked().samples() > 1) {
        // Sample bits past bit 0 matter on a multisampled target.
        return refuse_shape(this, console_slot::SAMPLE_MASK, "sample-mask-multisampled");
    }
    enginehook_telemetry::count!(QUAD_MASK_CHANGES);
    MASK_CALLS.observe(|| format!("mask={quad_mask:#018x}"));
    let still = if deferred && next != 0 { DEFERRED } else { 0 };
    list.draw.mask.store(next | limited | still, Ordering::Relaxed);
    // A masked draw is shaded pixel by pixel, the next full one at the title's rate.
    super::shading_rate::settle(list);
    if next != 0 && !write_mask(this, direct, list.draw.param.load(Ordering::Relaxed), bits) {
        return E_INVALIDARG;
    }
    // Deferred, the list holds the plain pipeline already.
    if !deferred
        && (before == 0) != (next == 0)
        && let Some(bound) = list.draw.bound()
    {
        let host = match pipeline_for(this, bound, next | limited) {
            Host::Is(host) => host,
            // Not there yet: the draws under this mask decide, each for itself.
            Host::Late => {
                list.draw.mask.store(next | DEFERRED, Ordering::Relaxed);
                if held & LIMITED == 0 {
                    return S_OK;
                }
                // What the list holds is not the plain one, which DEFERRED says.
                bound.host()
            }
            Host::Refused => return E_INVALIDARG,
        };
        set_host(this, direct, bound, host);
    }
    S_OK
}

/// The pipeline `SetPipelineState` binds for `object`; `None` after a named
/// refusal. Under a partial mask it is the plain one: the mask is the last
/// draw's, and this draw's own may still come ([`DEFERRED`]).
pub(super) fn bind_pipeline(this: This, object: &'static PipelineObject) -> Option<&'static ID3D12PipelineState> {
    let list = this_ref(this)?;
    if object.prepare() {
        first_used::note(object.programs, list.trail.pass(), 0);
    }
    list.draw.bound.store(object as *const PipelineObject as usize, Ordering::Relaxed);
    let held = list.draw.mask.load(Ordering::Relaxed);
    let mut mask = held & !(LIMITED | DEFERRED);
    if mask & PARTIAL != 0 {
        list.draw.mask.store(mask | DEFERRED, Ordering::Relaxed);
        return Some(object.host());
    }
    // A bind inside a ring execute: the draw it is for is this record's.
    if object.limited().is_some()
        && super::indirect_mesh::ring_bound().is_some_and(super::mesh_limit::small)
        && limited_now(object, mask).is_some()
    {
        mask |= LIMITED;
    }
    if mask != held {
        list.draw.mask.store(mask, Ordering::Relaxed);
    }
    match pipeline_for(this, object, mask) {
        Host::Is(host) => Some(host),
        // The mask is full here, and only a masked variant is late.
        Host::Late | Host::Refused => None,
    }
}

/// Notes the first bind of `object` for the measuring build's table; one that
/// bound its masked variant is noted there as well ([`pipeline_for`]).
#[cfg(feature = "telemetry")]
#[cold]
pub(super) fn note_first_bind(this: This, object: &PipelineObject) {
    use crate::pipeline::measure::first_use::{Form, bound};
    let deferred = this_ref(this).is_some_and(|list| list.draw.mask.load(Ordering::Relaxed) & DEFERRED != 0);
    let host = windows::core::Interface::as_raw(object.host()) as usize;
    bound(object, host, if deferred { Form::UnderMask } else { Form::Plain });
}

/// Binds `host`, a form of `object`, on the list outside a `SetPipelineState` of the title.
fn set_host(this: This, direct: &DirectList, object: &PipelineObject, host: &ID3D12PipelineState) {
    let host = object.turned(host);
    object.bind_host(direct.raw(), host);
    if let Some(carried) = super::bound(this) {
        carried.pipeline(host);
    }
    super::depth_bias::after_bind(this, object);
}

/// The bound pipeline's root signature is not the one bound: its record
/// address has no parameter.
pub(super) const LIMIT_ROOT: &str = "indirect-mesh-limit-root";

/// Decides one ring record of at most `bound` groups: the root parameter of
/// its address with the limited variant bound, or `None` for a record that
/// stays an `ExecuteIndirect`.
pub(super) fn limit(this: This, bound: u32) -> std::result::Result<Option<u32>, &'static str> {
    if !super::mesh_limit::small(bound) {
        enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_NOT_BOUND);
        return Ok(None);
    }
    let Some(list) = this_ref(this) else { return Ok(None) };
    let Some(object) = list.draw.bound().filter(|object| object.limited().is_some()) else {
        enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_NOT_VARIANT);
        return Ok(None);
    };
    let param = list.draw.limit_param.load(Ordering::Relaxed);
    if param == NO_MESH_LIMIT_PARAM {
        return Err(LIMIT_ROOT);
    }
    let held = list.draw.mask.load(Ordering::Relaxed);
    if held & LIMITED == 0 {
        if limited_now(object, held).is_none() {
            return Ok(None);
        }
        let direct = recording_state(this).map_err(|_| "indirect-mesh-limit-list")?;
        let Host::Is(host) = pipeline_for(this, object, held | LIMITED) else {
            return Err("indirect-mesh-limit-pipeline");
        };
        list.draw.mask.store((held | LIMITED) & !DEFERRED, Ordering::Relaxed);
        set_host(this, direct, object, host);
        enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_BINDS);
    }
    Ok(Some(param))
}

/// Binds the base or masked pipeline before a draw that is not a limited one:
/// back from the limited one, or the masked one a bind left out. `false`: the
/// masked one is not there yet, and the draw is to be left out. The list and
/// what is known of it stay as they are.
#[cold]
#[must_use]
pub(super) fn settle(this: This, list: &ConsoleList) -> bool {
    let held = list.draw.mask.load(Ordering::Relaxed);
    let mask = held & !(LIMITED | DEFERRED);
    let host = match (recording_state(this), list.draw.bound()) {
        (Ok(direct), Some(object)) => match pipeline_for(this, object, mask) {
            Host::Is(host) => Some((direct, object, host)),
            Host::Late => {
                enginehook_telemetry::count!(MASKED_LEFT_OUT);
                if bound(this).is_some_and(|bound| bound.query_open()) {
                    enginehook_telemetry::count!(LEFT_OUT_IN_QUERY);
                }
                return false;
            }
            // The run stops there.
            Host::Refused => None,
        },
        _ => None,
    };
    list.draw.mask.store(mask, Ordering::Relaxed);
    if let Some((direct, object, host)) = host {
        set_host(this, direct, object, host);
        if held & LIMITED != 0 {
            enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_UNBINDS);
        }
    }
    true
}

/// The limited form of `object` for a list under `mask`, if it exists now;
/// `None` asks for it, and the draw keeps its `ExecuteIndirect`. A pipeline
/// without a masked variant refuses or draws plain under a partial mask,
/// limited or not; one that has it has the limited one of it too.
fn limited_now(object: &'static PipelineObject, mask: u8) -> Option<std::result::Result<&'static ID3D12PipelineState, &'static str>> {
    let limited = object.limited()?;
    if mask & PARTIAL == 0 {
        return limited.plain();
    }
    match object.masked().applies() {
        Ok(true) => limited.masked(),
        Ok(false) => Some(Ok(object.host())),
        Err(shape) => Some(Err(shape)),
    }
}

/// A list takes the variant `form` of `object`: its first time is kept for the
/// removal report.
#[inline]
fn variant_bound(this: This, object: &PipelineObject, form: u8) {
    if object.first_variant_bind(form) {
        first_used::note(object.programs, this_ref(this).map_or(0, |list| list.trail.pass()), form);
    }
}

/// What [`pipeline_for`] answers.
enum Host {
    Is(&'static ID3D12PipelineState),
    /// The masked variant is not there yet.
    Late,
    /// A named refusal was given.
    Refused,
}

/// The host pipeline of `object` under `mask`; with [`LIMITED`] in it only
/// after [`limited_now`] answered (what exists stays).
fn pipeline_for(this: This, object: &'static PipelineObject, mask: u8) -> Host {
    let limited = if mask & LIMITED != 0 { limited_now(object, mask) } else { None };
    if mask & PARTIAL == 0 {
        return match limited {
            None => Host::Is(object.host()),
            Some(Ok(host)) => {
                variant_bound(this, object, first_used::LIMITED);
                Host::Is(host)
            }
            Some(Err(shape)) => {
                refuse_shape(this, console_slot::EXECUTE_INDIRECT, shape);
                Host::Refused
            }
        };
    }
    let limited_bound = limited.is_some();
    match limited.map_or_else(|| object.masked().ready(), |limited| Some(limited.map(Some))) {
        Some(Ok(Some(masked))) => {
            super::pass_time::quad_variant(this);
            variant_bound(this, object, first_used::MASKED | if limited_bound { first_used::LIMITED } else { 0 });
            #[cfg(feature = "telemetry")]
            if !limited_bound {
                object.name_masked(masked);
            }
            Host::Is(masked)
        }
        Some(Ok(None)) => Host::Is(object.host()),
        None => Host::Late,
        Some(Err(shape)) => {
            refuse_shape(this, console_slot::SAMPLE_MASK, shape);
            Host::Refused
        }
    }
}

/// Records the bound graphics root signature's constant index, and writes a
/// partial mask into it (a new signature starts with no root arguments).
pub(super) fn bind_root_signature(this: This, direct: &DirectList, object: &RootSignatureObject) {
    let Some(list) = this_ref(this) else {
        return;
    };
    let param = object.mask_param();
    list.draw.param.store(param, Ordering::Relaxed);
    list.draw.limit_param.store(object.mesh_limit_param(), Ordering::Relaxed);
    let mask = list.draw.mask.load(Ordering::Relaxed);
    if mask & PARTIAL != 0 {
        write_mask(this, direct, param, mask & FULL);
    } else if crate::gpu_build::MASK_IN_EVERY_STAGE && param != NO_MASK_PARAM {
        // For the bits above the mask, which are always 0.
        write_mask(this, direct, param, FULL);
    }
}

/// Writes the 4-bit mask into the root constant; `false` after a named refusal.
/// Before any root signature the write waits for the signature's bind.
fn write_mask(this: This, direct: &DirectList, param: u32, bits: u8) -> bool {
    match param {
        NO_ROOT_SIGNATURE => true,
        NO_MASK_PARAM => {
            refuse_shape(this, console_slot::SAMPLE_MASK, "sample-mask-root-signature-full");
            false
        }
        _ => {
            // SAFETY: a live, open host list whose bound graphics root
            // signature has the 1-DWORD constant at `param`.
            unsafe { direct.raw().SetGraphicsRoot32BitConstant(param, u32::from(bits), 0) };
            if let Some(bound) = bound(this) {
                bound.root_constants(false, param, 0, &[u32::from(bits)]);
            }
            true
        }
    }
}
