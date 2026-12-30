//! The four FidelityFX import entries: each handles the title's call or
//! stops by name. `requests = applied + refused` per import (a refusal is a
//! `STRICT STOP`).
//!
//! Context lifetime: one live context (the title's `obj+0x128`). Its destroy
//! is deferred until two frame ends after the title's destroy, then a signal
//! on the direct queue and a bounded wait prove that every list that used it
//! completed (the list recording the last dispatch is submitted by the
//! frame's end; the one direct queue runs in order).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};
use enginehook_d3d12::upscale::ffx::{
    CreatePlan, DISPATCH_LIST_AT, DISPATCH_RESOURCES_AT, DISPATCH_UPSCALE_SIZE, Header, RESOURCE_SIZE,
    RETURN_OK, Sdk,
};
// VINT, 2026-12-30. Record mask generation inside the SDK's direct-list
// interval and retire its resources with that context.
use enginehook_d3d12::framegen;
use enginehook_d3d12::upscale::frame_inputs::Snapshots;
use enginehook_d3d12::upscale::masks::{Masks, Sample};
use enginehook_settings::model::FsrMasks;
use enginehook_d3d12::upscale::model::{self as upscale_model, Model};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::decode::{DispatchFacts, RESOURCES, create_plan, dispatch_facts, dispatch_known, query_known};
use super::install::FIDELITYFX_TECHNIQUE;
use super::{Choice, PERCENT, SEAM, choice};

/// The hook ran before the device seam published the device.
const NO_DEVICE: Refusal = Refusal::new("fsr4-device-unpublished");
/// The hooks ran while the taken choice is not FSR 4, or not installed.
const NOT_CHOSEN: Refusal = Refusal::new("fsr4-not-chosen");
/// A create while a context is live.
const CONTEXT_TWICE: Refusal = Refusal::new("fsr4-context-twice");
/// A context the SDK did not give the title.
const CONTEXT_UNKNOWN: Refusal = Refusal::new("fsr4-context-unknown");
/// A dispatch resource that is not a booked native resource.
const RESOURCE_UNBOOKED: Refusal = Refusal::new("fsr4-resource-unbooked");
/// The SDK refused a dispatch or a query.
const CALL_FAILED: Refusal = Refusal::new("fsr4-call-failed");
/// The retirement wait did not complete.
const RETIRE_WAIT: Refusal = Refusal::new("fsr4-retire-wait");
/// The flags and the API version of [`check`]'s context: high dynamic range,
/// inverted depth and auto exposure, version 4.1.1: what the title's own
/// create asks in play (its `upscale: fsr4` line).
const CHECK_FLAGS: u32 = 1 | 8 | 0x20;
const CHECK_VERSION: u32 = 0x0100_1001;
/// Bound of the retirement wait.
const RETIRE_WAIT_MS: u32 = 5000;
/// The dispatches of a context whose description is logged: the first (the
/// history starts there) and one in steady play.
const LOGGED: [u32; 2] = [1, 600];

struct Retired {
    context: usize,
    closes: u64,
    _masks: Option<Box<Masks>>,
    _snapshots: Option<Box<Snapshots>>,
}

struct State {
    sdk: Sdk,
    live: usize,
    retired: Vec<Retired>,
    /// Which FSR 4 model the DLL takes (set by [`prepare`]).
    model: &'static str,
    /// The live context's dispatches, and those that asked a history reset.
    dispatched: u32,
    resets: u32,
    masks: Option<Box<Masks>>,
    sharpness: Option<u8>,
    snapshots: Option<Box<Snapshots>>,
    capture_failed: bool,
}

fn requested(mode: FsrMasks) -> [bool; 2] {
    [
        matches!(mode, FsrMasks::Reactive | FsrMasks::Both),
        matches!(mode, FsrMasks::Composition | FsrMasks::Both),
    ]
}

/// The version id the known effect DLL's FSR 4 providers register.
const DLL_FSR4_ID: u64 = 0xF5A5_CA1E_0100_1002;

/// Makes the loaded effect DLL take the user's model and names the one it
/// will take. A refusal changes nothing in the DLL; `Auto` leaves a module it
/// cannot identify untouched.
fn apply_model(sdk: &Sdk, model: Model, device: &ID3D12Device) -> Result<&'static str, Refusal> {
    upscale_model::apply(sdk, model, device)
}

/// The SDK loaded (once) and set to `choice`'s model: what a create under
/// `choice` runs on. The title's create and the menu's [`check`] both come
/// through here.
fn prepare<'a>(slot: &'a mut Option<State>, choice: &Choice, device: &ID3D12Device) -> Result<&'a mut State, Refusal> {
    let state = match slot {
        Some(state) => state,
        None => slot.insert(State {
            sdk: Sdk::load(&choice.dll_dir)?, live: 0, retired: Vec::new(), model: "", dispatched: 0, resets: 0,
            masks: None, sharpness: None, snapshots: None, capture_failed: false,
        }),
    };
    enginehook_settings::model::set_own_upscaler(state.sdk.origin.is_own());
    state.model = apply_model(&state.sdk, choice.model, device)?;
    Ok(state)
}

/// Before the title starts: whether the card runs the saved FSR 4 model, by the
/// preparation of the title's own create (the DLLs stay loaded for it). A
/// refusal stops here, with what the player can change: the title's create
/// would stop for it minutes later. The choice is never changed for them.
pub fn stop_unless_the_model_runs(choice: &Choice, device: &ID3D12Device) {
    if let Err(refusal) = prepare(&mut lock(), choice, device) {
        let model = model_name(choice.model);
        stop_with(SEAM, refusal, &[("model", Value::Name(model)), ("help", Value::Show(&start_help(refusal, model)))]);
    }
}

/// What a player reads in the launcher when the saved model stops the start.
pub(super) fn start_help(refusal: Refusal, model: &str) -> String {
    if refusal == upscale_model::MODEL_UNSUPPORTED {
        format!("this graphics card does not run the FSR 4 model {model}: set FSR 4 model to Auto in the launcher's settings")
    } else {
        crate::upscaler::in_words(refusal).to_owned()
    }
}

/// Whether a create under `choice` works on `device` at `render` -> `display`:
/// the preparation of the title's own create, then a context made and
/// destroyed unused. `running` is what the DLL is given back to when the
/// answer is no.
pub fn check(
    choice: &Choice,
    running: Option<&Choice>,
    device: &ID3D12Device,
    render: (u32, u32),
    display: (u32, u32),
) -> Result<(), Refusal> {
    let mut guard = lock();
    let tried = prepare(&mut guard, choice, device).and_then(|state| {
        let plan = CreatePlan { flags: CHECK_FLAGS, max_render: render, max_upscale: display, version: CHECK_VERSION };
        let (context, _) = state.sdk.create(device, &plan).map_err(|(refusal, _)| refusal)?;
        // SAFETY: the context just made, never used on a list.
        match unsafe { state.sdk.destroy(context) } {
            RETURN_OK => Ok(()),
            _ => Err(CALL_FAILED),
        }
    });
    if let (Err(_), Some(running), Some(state)) = (&tried, running, guard.as_mut()) {
        state.model = apply_model(&state.sdk, running.model, device)?;
    }
    tried
}

// VINT uses the same size query and calling convention in both renderers.
// The original runs first to retain its bookkeeping. Adjust the title's own
// outputs so all downstream buffers, including motion and depth, agree.
pub(super) static ORIGINAL_SIZE: AtomicUsize = AtomicUsize::new(0);

pub(super) unsafe extern "system" fn render_size(
    technique: usize,
    width: *mut i32,
    height: *mut i32,
    out_width: i32,
    out_height: i32,
) -> i32 {
    let entry = ORIGINAL_SIZE.load(Ordering::Acquire);
    if entry == 0 {
        stop(SEAM, NOT_CHOSEN);
    }
    type Original = extern "system" fn(usize, *mut i32, *mut i32, i32, i32) -> i32;
    // SAFETY: verified render_size entry for the supported image.
    let original: Original = unsafe { std::mem::transmute(entry) };
    let answer = original(technique, width, height, out_width, out_height);
    let percent = PERCENT.load(Ordering::Acquire);
    if percent == 0 || out_width < 16 || out_height < 16 {
        return answer;
    }
    let (w, h) = enginehook_settings::model::fsr4_render((out_width as u32, out_height as u32), percent);
    // SAFETY: these are the title's writable results just filled by original.
    unsafe {
        width.write(w as i32);
        height.write(h as i32);
    }
    h as i32
}

/// The engine's own pick (the displaced entry), set by the detour.
pub static ORIGINAL_PICK: AtomicUsize = AtomicUsize::new(0);

/// The technique the title makes and sizes: FidelityFX (7) under FSR 4, else
/// the title's own pick. No argument, the type in `eax`.
pub extern "system" fn pick() -> u32 {
    if PERCENT.load(Ordering::Acquire) != 0 {
        return FIDELITYFX_TECHNIQUE;
    }
    let original = ORIGINAL_PICK.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_CHOSEN);
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the engine's own pick, same signature.
    let engine: extern "system" fn() -> u32 = unsafe { std::mem::transmute(original) };
    engine()
}

/// A context waits to be destroyed (the frame hook's one load).
static RETIRING: AtomicBool = AtomicBool::new(false);

/// Whether a context of an earlier choice waits to be destroyed.
#[inline]
pub fn retire_waiting() -> bool {
    RETIRING.load(Ordering::Relaxed)
}

/// Destroys the contexts whose last list is proven complete: the render
/// thread's frame, for a choice that leaves no FSR 4 create or dispatch
/// behind it.
pub fn retire_when_done() {
    if let Some(state) = lock().as_mut() {
        retire_ready(state, owner(), false);
    }
}

/// Destroys them inside the title's frame reset, once the queue is proven
/// empty; else [`retire_when_done`] does it later.
pub fn retire_when_quiet() {
    if let Some(state) = lock().as_mut().filter(|state| !state.retired.is_empty()) {
        let owner = owner();
        retire_ready(state, owner, crate::device::settle::quiet(owner));
    }
}

fn model_name(model: Model) -> &'static str {
    match model {
        Model::Auto => "auto",
        Model::Int8 => "int8",
        Model::Int8Lite => "int8-lite",
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn owner() -> &'static crate::device::DeviceOwner {
    crate::device::owner().unwrap_or_else(|| stop(SEAM, NO_DEVICE))
}

fn frame_closes(owner: &crate::device::DeviceOwner) -> u64 {
    owner.frame().frames()
}

/// Destroys the retired contexts whose last list is proven complete: all of
/// them when the queue is `quiet` ([`crate::device::settle::quiet`]).
fn retire_ready(state: &mut State, owner: &crate::device::DeviceOwner, quiet: bool) {
    if state.retired.is_empty() {
        return;
    }
    let closes = frame_closes(owner);
    let (ready, waiting): (Vec<Retired>, Vec<Retired>) =
        state.retired.drain(..).partition(|r| quiet || closes >= r.closes + 2);
    state.retired = waiting;
    RETIRING.store(!state.retired.is_empty(), Ordering::Relaxed);
    if ready.is_empty() {
        return;
    }
    let value = owner.frame().signal_next().unwrap_or_else(|_| stop(SEAM, RETIRE_WAIT));
    if let Err(why) = owner.frame().timeline().wait_for(value, RETIRE_WAIT_MS) {
        stop_with(SEAM, why.wait_refusal(RETIRE_WAIT), &[("value", Value::U(value)), ("detail", Value::Show(&why))]);
    }
    for retired in ready {
        // SAFETY: a context of this SDK; the fence above covers every list
        // submitted before it, and no list still open can name it (two
        // frame ends since the title's destroy, or a quiet queue).
        let code = unsafe { state.sdk.destroy(retired.context) };
        if code != RETURN_OK {
            stop_with(SEAM, CALL_FAILED, &[("call", Value::Name("ffxDestroyContext")), ("code", Value::Hex(code.into()))]);
        }
        enginehook_telemetry::count!(super::RETIRED);
    }
}

fn lock() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The live context the title passes (`*context`), checked.
///
/// # Safety
/// `context` is null or the title's `obj+0x128`.
unsafe fn live(state: &State, context: *mut usize) -> usize {
    // SAFETY: by this function's contract.
    let value = if context.is_null() { 0 } else { unsafe { context.read() } };
    if value == 0 || value != state.live {
        stop_with(SEAM, CONTEXT_UNKNOWN, &[("context", Value::Hex(value as u64))]);
    }
    value
}

/// `ffxCreateContext(context, desc, memCb)`.
pub extern "C" fn create_context(context: *mut usize, desc: *mut Header, allocator: *const c_void) -> u32 {
    enginehook_telemetry::count!(super::CREATE_REQUESTS);
    let choice = choice().unwrap_or_else(|| stop(SEAM, NOT_CHOSEN));
    let owner = owner();
    if context.is_null() || !allocator.is_null() {
        stop(SEAM, super::decode::DESC_UNKNOWN);
    }
    // SAFETY: the title's create chain on its stack for this call.
    let plan = unsafe { create_plan(desc, owner.console_device()) }.unwrap_or_else(|r| stop(SEAM, r));
    let mut guard = lock();
    let state = prepare(&mut guard, &choice, owner.open().device()).unwrap_or_else(|r| {
        let dir = leak(&choice.dll_dir.display().to_string());
        stop_with(SEAM, r, &[("dir", Value::Name(dir)), ("model", Value::Name(model_name(choice.model)))])
    });
    if state.live != 0 {
        stop(SEAM, CONTEXT_TWICE);
    }
    // The old context leaves before the new one is made (in a reset the queue
    // is empty).
    let quiet = !state.retired.is_empty() && crate::device::settle::quiet(owner);
    retire_ready(state, owner, quiet);
    let (handle, provider) = state
        .sdk
        .create(owner.open().device(), &plan)
        .unwrap_or_else(|(r, code)| stop_with(SEAM, r, &[("code", Value::Hex(code.into())), ("upscaler", Value::Name(state.sdk.origin.text()))]));
    state.live = handle;
    (state.dispatched, state.resets) = (0, 0);
    // SAFETY: checked non-null; the title's `obj+0x128`.
    unsafe { context.write(handle) };
    enginehook_telemetry::count!(super::CREATES);
    let own = state.sdk.origin.is_own();
    state.sharpness = if own { None } else { choice.sharpness };
    if own && choice.sharpness.is_some() {
        tracing::warn!("upscale: FSR sharpening override skipped for a custom upscaler");
    }
    // VINT, 2026-12-30. Capture only the depth and vector convention
    // supported by the frame generation context, on the shipped provider.
    state.capture_failed = false;
    state.snapshots = if !framegen::enabled() {
        None
    } else if own || !super::decode::frame_inputs_supported(plan.flags) {
        tracing::warn!(own, flags = plan.flags, "upscale: frame generation cannot use this provider or input convention");
        None
    } else {
        Some(Box::default())
    };
    let slots = requested(choice.masks);
    state.masks = if !slots.contains(&true) {
        None
    } else if own {
        tracing::warn!("upscale: FSR mask generation skipped for a custom upscaler");
        None
    } else {
        Some(Box::new(Masks::new(slots)))
    };
    let model = if own || provider.id == DLL_FSR4_ID { state.model } else { "driver-provided provider: model not identified" };
    enginehook_settings::model::set_fsr4_active(Some(model));
    tracing::info!(
        provider = %provider.name,
        model,
        model_choice = model_name(choice.model),
        requested_masks = ?choice.masks,
        requested_sharpness_percent = ?choice.sharpness,
        upscaler_blake3 = %state.sdk.upscaler_blake3,
        provider_id = format_args!("{:#x}", provider.id),
        upscaler_dll = %state.sdk.upscaler.display(),
        upscaler_version = state.sdk.upscaler_version.as_deref().unwrap_or("none"),
        loader_dll = %state.sdk.loader.display(),
        render = ?plan.max_render,
        display = ?plan.max_upscale,
        percent = choice.percent,
        flags = format_args!("{:#x}", plan.flags),
        source = state.sdk.origin.text(),
        "upscale: fsr4"
    );
    if own {
        tracing::info!(
            provider = %provider.name,
            loader_dll = %state.sdk.loader.display(),
            upscaler_dll = %state.sdk.upscaler.display(),
            "upscale: the user's own upscaler is in place; which one draws the picture (DLSS, XeSS, FSR or another) is its choice, and the provider name may not say it"
        );
    }
    RETURN_OK
}

/// A text for a stop line (the process ends right after).
fn leak(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

/// `ffxDestroyContext(context, memCb)`: the context is retired; its SDK
/// destroy runs once its lists are proven complete.
pub extern "C" fn destroy_context(context: *mut usize, _allocator: *const c_void) -> u32 {
    let owner = owner();
    let mut guard = lock();
    let state = guard.as_mut().unwrap_or_else(|| stop(SEAM, CONTEXT_UNKNOWN));
    // SAFETY: the title's `obj+0x128`.
    let handle = unsafe { live(state, context) };
    state.live = 0;
    enginehook_d3d12::ray_regeneration::upscale([0; 2], [0; 2], true);
    let masks = state.masks.take();
    let snapshots = state.snapshots.take();
    if snapshots.is_some() {
        framegen::invalidate();
    }
    state.retired.push(Retired {
        context: handle, closes: frame_closes(owner), _masks: masks, _snapshots: snapshots,
    });
    RETIRING.store(true, Ordering::Relaxed);
    enginehook_telemetry::count!(super::DESTROYS);
    RETURN_OK
}

/// `ffxQuery(context, desc)`: the three query types the title asks, as the
/// SDK answers them.
pub extern "C" fn query(context: *mut usize, desc: *mut Header) -> u32 {
    if desc.is_null() {
        stop(SEAM, super::decode::DESC_UNKNOWN);
    }
    // SAFETY: the title's query header on its stack.
    let head = unsafe { desc.read_unaligned() };
    query_known(&head).unwrap_or_else(|r| stop_with(SEAM, r, &[("type", Value::Hex(head.kind))]));
    let guard = lock();
    let state = guard.as_ref().unwrap_or_else(|| stop(SEAM, CONTEXT_UNKNOWN));
    // SAFETY: the title's `obj+0x128`.
    let handle = unsafe { live(state, context) };
    // SAFETY: a live context and a known query of the SDK layout.
    let code = unsafe {
        state.sdk.clear_unwritten(desc);
        state.sdk.query(handle, desc)
    };
    if code != RETURN_OK {
        stop_with(SEAM, CALL_FAILED, &[("call", Value::Name("ffxQuery")), ("type", Value::Hex(head.kind)), ("code", Value::Hex(code.into())), ("upscaler", Value::Name(state.sdk.origin.text()))]);
    }
    enginehook_telemetry::count!(super::QUERIES);
    RETURN_OK
}

/// The dispatch description, copied once with the native list in place of
/// the console list.
#[repr(C, align(8))]
struct DispatchCopy([u8; DISPATCH_UPSCALE_SIZE]);

/// Logs what the title tells FSR in the dispatches of [`LOGGED`].
fn log_dispatch(state: &mut State, facts: DispatchFacts, generated: [bool; 2]) {
    state.dispatched = state.dispatched.saturating_add(1);
    state.resets = state.resets.saturating_add(facts.reset.into());
    if !LOGGED.contains(&state.dispatched) {
        return;
    }
    tracing::info!(
        dispatch = state.dispatched,
        resets = state.resets,
        render = ?facts.render,
        output = ?facts.output,
        optional_inputs = ?facts.optional_given(),
        generated_reactive = generated[0],
        generated_composition = generated[1],
        jitter = ?facts.jitter,
        vector_scale = ?facts.vector_scale,
        sharpness = ?facts.sharpness,
        pre_exposure = facts.pre_exposure,
        frame_ms = facts.frame_time,
        near = facts.near,
        far = facts.far,
        fov = facts.fov,
        reset = facts.reset,
        "upscale: fsr4 inputs"
    );
}

/// `ffxDispatch(context, desc)`: FSR 4 records into the native list of the
/// title's current console list.
pub extern "C" fn dispatch(context: *mut usize, desc: *const Header) -> u32 {
    enginehook_telemetry::count!(super::DISPATCH_REQUESTS);
    let owner = owner();
    if desc.is_null() {
        stop(SEAM, super::decode::DESC_UNKNOWN);
    }
    // SAFETY: the title's dispatch description (0x1B0 bytes on its stack).
    let mut copy = DispatchCopy(unsafe { desc.cast::<[u8; DISPATCH_UPSCALE_SIZE]>().read_unaligned() });
    // SAFETY: the copy's first 16 bytes are the header.
    let head = unsafe { copy.0.as_ptr().cast::<Header>().read() };
    dispatch_known(&head).unwrap_or_else(|r| stop_with(SEAM, r, &[("type", Value::Hex(head.kind))]));
    let word = |at: usize| usize::from_le_bytes(copy.0[at..at + 8].try_into().unwrap_or([0; 8]));
    for (index, (name, required)) in RESOURCES.iter().enumerate() {
        let resource = word(DISPATCH_RESOURCES_AT + index * RESOURCE_SIZE);
        if (resource == 0 && *required) || (resource != 0 && owner.keys().get(resource).is_none()) {
            stop_with(SEAM, RESOURCE_UNBOOKED, &[("input", Value::Name(name)), ("resource", Value::Hex(resource as u64))]);
        }
    }
    let list = word(DISPATCH_LIST_AT) as *mut c_void;
    // SAFETY: the title's context list (`[ctx+0x127C8]`), checked by table.
    let native = unsafe { enginehook_d3d12::console::list::foreign_recording(list) }
        .unwrap_or_else(|r| stop_with(SEAM, r, &[("list", Value::Hex(list as u64))]));
    copy.0[DISPATCH_LIST_AT..DISPATCH_LIST_AT + 8]
        .copy_from_slice(&(windows::core::Interface::as_raw(&native) as usize).to_le_bytes());
    let mut guard = lock();
    let state = guard.as_mut().unwrap_or_else(|| stop(SEAM, CONTEXT_UNKNOWN));
    // SAFETY: the title's `obj+0x128`.
    let handle = unsafe { live(state, context) };
    retire_ready(state, owner, false);
    super::decode::apply_sharpness(&mut copy.0, state.sharpness);
    let facts = dispatch_facts(&copy.0);
    enginehook_d3d12::ray_regeneration::upscale(facts.render, facts.output, facts.reset);
    let event = enginehook_d3d12::measure::gpu_events::own::scope(&native, &enginehook_d3d12::measure::gpu_events::own::UPSCALER);
    let snapshot = if let Some(pool) = &mut state.snapshots {
        if facts.reset {
            framegen::invalidate();
        }
        // SAFETY: the native list and both temporal inputs are verified
        // above. The pool and its heap retire with the SDK context. The
        // consumer owns a separate Arc through the final present fence.
        let captured = unsafe {
            pool.capture(owner.open().device(), &native, owner.frame(), &copy.0, facts.render, |depth, vectors| {
                framegen::Inputs {
                    depth, vectors, render: facts.render, output: facts.output,
                    jitter: facts.jitter, vectors_scale: facts.vector_scale,
                    planes: [facts.near, facts.far], fov: facts.fov, frame_ms: facts.frame_time,
                    reset: facts.reset, camera: framegen::current_camera(),
                }
            })
        };
        match captured {
            Ok(inputs) => {
                if state.capture_failed || state.dispatched == 0 {
                    tracing::info!(render = ?inputs.render, "upscale: frame generation inputs captured");
                }
                state.capture_failed = false;
                Some(inputs)
            }
            Err(reason) => {
                if !state.capture_failed {
                    tracing::warn!(%reason, "upscale: no frame generation until temporal inputs are available");
                }
                state.capture_failed = true;
                framegen::invalidate();
                None
            }
        }
    } else {
        None
    };
    let generated = state.masks.as_mut().map_or([false; 2], |masks| {
        let sample = Sample {
            render: facts.render, jitter: facts.jitter, vector_scale: facts.vector_scale,
            pre_exposure: facts.pre_exposure, reset: facts.reset,
        };
        // SAFETY: the list and title resources passed the checks above. The
        // SDK context holds every private resource through queue retirement.
        unsafe { masks.apply(owner.open().device(), &native, owner.frame(), &mut copy.0, sample) }
    });
    log_dispatch(state, facts, generated);
    // SAFETY: a live context, an open direct list and booked title resources
    // or the private masks just recorded on that same list.
    let code = unsafe { state.sdk.dispatch(handle, copy.0.as_mut_ptr().cast()) };
    if code == RETURN_OK {
        if let Some(inputs) = snapshot {
            framegen::publish(&native, inputs);
        }
    }
    drop(event);
    let source = state.sdk.origin;
    drop(guard);
    // SAFETY: as `foreign_recording` above, same thread, before the title
    // records again.
    unsafe { enginehook_d3d12::console::list::foreign_recorded(list) }.unwrap_or_else(|r| stop(SEAM, r));
    if code != RETURN_OK {
        stop_with(SEAM, CALL_FAILED, &[("call", Value::Name("ffxDispatch")), ("code", Value::Hex(code.into())), ("upscaler", Value::Name(source.text()))]);
    }
    enginehook_telemetry::count!(super::DISPATCHES);
    RETURN_OK
}
