//! AMD FSR in place of the title's FidelityFX upscaler
//! (on by default; `VINT_UPSCALER=off` leaves the title as it is).
//!
//! The title calls FidelityFX through four imports of
//! `amd_fidelityfx_loader_xbox.dll`; `apps/vint` puts [`create_context`],
//! [`destroy_context`], [`query`] and [`dispatch`] in their slots, so the
//! console's FidelityFX code never runs. The descriptions are FidelityFX's
//! public API (`ffx_api.h`, `ffx_upscale.h`): a context is an object of
//! ours around AMD's PC runtime's ([`crate::fsr`]), which answers its
//! queries and records its dispatches into the title's host list where they
//! stand. The title picks the FidelityFX path only on a Series S;
//! `apps/vint` detours its pick, after [`crate::fsr::prepare`] said FSR is
//! ready.
//!
//! Which upscaler answers (the title's own or FSR), and at what part
//! of the output size the title renders for FSR, is asked for at any
//! time ([`ask_upscaler`], [`ask_preset`]) and taken up
//! where the title takes up its own
//! settings: at its start and at its frame reset, which makes the
//! render-size targets, the upscaler and its context again from sizes it
//! asks for anew: every reset
//! destroys the title's FidelityFX context and makes it again (its callback
//! 18, "FidelityFX upscaler (FSR)"). The reset's
//! callback that sets those sizes is detoured ([`resetting`]) and what is
//! asked is taken there, so every size the reset reads is the new one and
//! none read before it is; outside a reset the title is answered as it was
//! at the last. A change asks the title for the reset by the request its
//! own settings raise, on the title's render thread as it begins a frame
//! ([`render_frame_begins`]). The thread matters: the render thread tests
//! the request twice at a frame's end, before and after it lets the update
//! thread go on. A reset found at the first test runs while the update
//! thread waits; one found only at the second runs while the update thread
//! builds the next frame, which is then recorded with pointers the reset
//! freed (the cascade shadows' shader instance, for one). Raised on the
//! render thread at its frame's begin, the request is there at the first test.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::object::This;

/// The title's upscaler is answered by FSR where the host has it
/// (checked when the title loads; without it, the title keeps its own).
/// `VINT_UPSCALER=off` leaves the title's own, unhooked.
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("VINT_UPSCALER").map_or(true, |v| !v.trim().eq_ignore_ascii_case("off"))
    })
}

/// The upscalers: the title's own (TAA2) and FSR. The numbers are the
/// settings' values; 1 and 3 named upscalers that are gone, and are the
/// default now.
pub const OWN: u32 = 0;
pub const FSR: u32 = 2;
/// Asked for: the default ([`ask_upscaler`]).
const DEFAULT: u32 = u32::MAX;

/// What is asked for: the upscaler, and the render size as a part of the
/// output size (an `f32`'s bits).
static ASKED_UPSCALER: AtomicU32 = AtomicU32::new(DEFAULT);
// Zero denotes Auto. Resolve it only once the actual output is known.
static ASKED_SCALE: AtomicU32 = AtomicU32::new(0);

/// What the title is answered with: the scale's bits, the upscaler above
/// them ([`UPSCALER_SHIFT`]); nothing until the title first asks.
static TAKEN: AtomicU64 = AtomicU64::new(NOT_TAKEN);
const NOT_TAKEN: u64 = u64::MAX;
const UPSCALER_SHIFT: u32 = 32;

/// Why FSR cannot answer in this run.
static MISSING: OnceLock<String> = OnceLock::new();

/// The title's request for its frame reset (`g_frame_reset_request`, a
/// byte), as an address; 0 where the reset is not hooked, and what is asked
/// later than the start is then for the next start.
static RESET_REQUEST: AtomicUsize = AtomicUsize::new(0);

/// The title's render thread tells its frames' begins
/// ([`render_frame_begins`]); without them the request is not raised.
static RENDER_THREAD: AtomicBool = AtomicBool::new(false);

// Live grid changes after a frame used both AMD effects have caused
// intermittent device loss, even when the presenter stopped interpolation
// and waited for its fence first. Keep title-initiated resets on this grid
// until the process restarts. A configured but unused provider is harmless.
static GRID_LOCKED: AtomicBool = AtomicBool::new(false);

fn record_generation(locked: &AtomicBool, ray: bool) {
    if ray {
        locked.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// FSR generated a frame of the layer's own frame generation.
pub(crate) fn generated_frame() {
    if !GRID_LOCKED.load(Relaxed) {
        record_generation(&GRID_LOCKED, crate::ray_regeneration::enabled());
    }
}

/// F10 must save upscaler changes for the next launch after FSR frame
/// generation and Ray Regeneration have run together in this process.
pub fn grid_restart_required() -> bool {
    GRID_LOCKED.load(std::sync::atomic::Ordering::Acquire)
}

/// Why no upscaler of the layer's answers in this run, where none can.
static NOT_USED: OnceLock<String> = OnceLock::new();

/// Both sides of the title's render size are multiples of this: it makes
/// targets of a half, a quarter and a sixteenth of the size rounding down
/// and counts the 16-pixel tiles they hold rounding up.
const GRID: i32 = 16;

/// Whether `upscaler` can answer in this run.
fn ready(upscaler: u32) -> bool {
    match upscaler {
        FSR => crate::fsr::ready(),
        _ => true,
    }
}

fn name(upscaler: u32) -> &'static str {
    match upscaler {
        FSR => "FSR",
        _ => "the title's own",
    }
}

/// The upscaler of what is asked or taken.
fn upscaler_of(taken: u64) -> u32 {
    ((taken >> UPSCALER_SHIFT) & 0xFF) as u32
}

/// Where FSR's asked version ([`crate::fsr::asked_version_key`]) lies in what is asked: a change of it alone raises
/// the title's frame reset too, at which the title makes its upscaler context again with it.
const FSR_VERSION_SHIFT: u32 = 40;

/// The upscaler asked for, as it can answer: the default is FSR where it
/// is ready, else the title's own; FSR asked for and not ready leaves the
/// title's own ([`status`] says why).
fn asked_upscaler() -> u32 {
    match ASKED_UPSCALER.load(Relaxed) {
        DEFAULT if ready(FSR) => FSR,
        DEFAULT => OWN,
        u if ready(u) => u,
        _ => OWN,
    }
}

fn asked_for() -> u64 {
    u64::from(ASKED_SCALE.load(Relaxed))
        | u64::from(asked_upscaler()) << UPSCALER_SHIFT
        | u64::from(crate::fsr::asked_version_key() & 0xFF_FFFF) << FSR_VERSION_SHIFT
}

/// The upscaler asked for as it stands ([`ask_upscaler`]'s last, its default as `None`): the settings' FSR line puts
/// it back when set back to its default.
pub fn asked_upscaler_now() -> Option<u32> {
    match ASKED_UPSCALER.load(Relaxed) {
        DEFAULT => None,
        u => Some(u),
    }
}

/// Asks for an upscaler: [`OWN`] or [`FSR`]. `None` (or any other number, as
/// that of a removed upscaler) for the default. From any thread, taken at the title's frame
/// reset (module comment).
pub fn ask_upscaler(which: Option<u32>) {
    ASKED_UPSCALER.store(known(which), Relaxed);
}

fn known(which: Option<u32>) -> u32 {
    which
        .filter(|w| matches!(*w, OWN | FSR))
        .unwrap_or(DEFAULT)
}

/// Why FSR cannot answer in this run, for [`status`].
pub fn missing(why: &str) {
    let _ = MISSING.set(why.to_owned());
}

/// Queue the named preset's ratio, or Auto, for the next frame reset.
pub fn ask_preset(preset: Option<f64>) {
    ASKED_SCALE.store((preset.unwrap_or(0.0) as f32).to_bits(), Relaxed);
}

/// The title's frame reset is hooked ([`resetting`] is called from it) and
/// its request is the byte at `request`.
pub fn reset_hooked(request: usize) {
    RESET_REQUEST.store(request, Relaxed);
}

/// The begin of the render thread's frames is hooked
/// ([`render_frame_begins`] is called from it).
pub fn render_thread_hooked() {
    RENDER_THREAD.store(true, Relaxed);
}

/// No upscaler of the layer's can answer in this run: why, for [`status`].
pub fn not_used(why: &str) {
    let _ = NOT_USED.set(why.to_owned());
}

/// What is asked for is taken while the title runs.
pub fn live() -> bool {
    NOT_USED.get().is_none()
        && RESET_REQUEST.load(Relaxed) != 0
        && RENDER_THREAD.load(Relaxed)
        && !grid_restart_required()
}

/// For the settings menu: how the upscaler stands against what was asked
/// for: which answers (and FSR's version), why one asked is not there, or
/// when what is asked is taken; empty with nothing to say.
pub fn status() -> String {
    if let Some(why) = NOT_USED.get() {
        return vint_core::i18n::format("status.not_there", &[why]);
    }
    let mut said = Vec::new();
    let asked = ASKED_UPSCALER.load(Relaxed);
    if asked == FSR && !ready(FSR) {
        let why = MISSING
            .get()
            .map(String::as_str)
            .unwrap_or_else(|| vint_core::i18n::text("status.not_readied"));
        said.push(vint_core::i18n::format(
            "status.upscaler_missing",
            &[&name(asked), &why],
        ));
    }
    match TAKEN.load(Relaxed) {
        taken if taken != NOT_TAKEN && taken != asked_for() => {
            let key = if live() {
                "status.waits_frame_reset"
            } else {
                "status.taken_next_start"
            };
            said.push(vint_core::i18n::text(key).to_owned());
        }
        taken => match upscaler_of(if taken == NOT_TAKEN {
            asked_for()
        } else {
            taken
        }) {
            FSR => said.push(match crate::fsr::version() {
                Some(v) => vint_core::i18n::format("status.fsr_version_answers", &[&v]),
                None => vint_core::i18n::text("status.fsr_answers").to_owned(),
            }),
            _ => {}
        },
    }
    said.join(" ")
}

/// What the title is answered with: at its first question what is asked,
/// from then on what its last frame reset took ([`resetting`]).
fn taken() -> u64 {
    let asked = asked_for();
    match TAKEN.compare_exchange(NOT_TAKEN, asked, Relaxed, Relaxed) {
        Ok(_) => asked,
        Err(taken) => taken,
    }
}

/// The title's render thread begins a frame: while what is asked is not
/// what the title was answered with, its request for the frame reset is
/// raised, here and on this thread so that the frame's end finds it at its
/// first test (module comment), and at every frame until the reset has
/// taken it.
pub fn render_frame_begins() {
    let request = RESET_REQUEST.load(Relaxed);
    let taken = TAKEN.load(Relaxed);
    if request != 0 && taken != NOT_TAKEN && taken != asked_for() && !grid_restart_required() {
        // SAFETY: the title's global in its mapped image, a byte its own
        // code sets to 1 (`frame_reset_request`) and reads on its update
        // and render threads.
        unsafe { (request as *mut u8).write_volatile(1) };
    }
}

/// The upscaler that answers as the title was last told, or as asked
/// before it was told anything (for the settings menu): [`OWN`] or
/// [`FSR`].
pub(crate) fn upscaler() -> u32 {
    upscaler_of(match TAKEN.load(Relaxed) {
        NOT_TAKEN => asked_for(),
        taken => taken,
    })
}

/// FSR answers as the title was last told, or as asked before it
/// was told anything (for the settings menu).
pub(crate) fn on() -> bool {
    upscaler() != OWN
}

// The first choice has no earlier frame. A general title reset can also
// repeat the current choice without changing the generator's inputs.
fn take_choice(
    previous: &AtomicU64,
    choice: u64,
    locked: bool,
    generating: bool,
    reset_inputs: impl FnOnce(),
) -> bool {
    if locked {
        // Another setting or the title itself can request a reset between
        // the menu edit and this callback. Preserve the original grid.
        return previous
            .compare_exchange(NOT_TAKEN, choice, Relaxed, Relaxed)
            .is_ok();
    }
    let was = previous.swap(choice, Relaxed);
    if was == choice {
        return false;
    }
    if was != NOT_TAKEN && generating {
        reset_inputs();
    }
    true
}

/// The title's frame reset is about to set its output and render size, the
/// first thing it makes again: what is asked is taken from here on.
pub fn resetting() {
    crate::slotfree::frame_reset();
    let asked = asked_for();
    if take_choice(
        &TAKEN,
        asked,
        grid_restart_required(),
        crate::framegen::generated_each() != 0,
        crate::framegen::render_reset,
    ) {
        tracing::info!(
            upscaler = name(upscaler_of(asked)),
            preset_ratio = ?((asked as u32 != 0).then(|| f32::from_bits(asked as u32))),
            "upscaler: the settings' choice taken at the title's frame reset"
        );
    }
}

/// FSR answers in place of the title's own upscaler (for the
/// detour of its pick): the layer answers the title's FidelityFX path.
pub fn answers() -> bool {
    upscaler_of(taken()) != OWN
}

/// The render size on the path FSR answers for an output of `width` x
/// `height`: each side the scale taken of the output's, to the nearest
/// line of the title's 16-pixel grid that is not past the output's.
pub fn render_size(width: i32, height: i32) -> (i32, i32) {
    preset_size(width, height, f32::from_bits(taken() as u32))
}

fn preset_size(width: i32, height: i32, preset: f32) -> (i32, i32) {
    // Auto picks a standard mode from output resolution, independently
    // of the desktop and monitor. Explicit choices always win.
    let scale = if preset != 0.0 {
        f64::from(preset)
    } else if height <= 1080 {
        1.0
    } else if height >= 2160 {
        0.5
    } else {
        1.0 / 1.5
    };
    let side = |output: i32| {
        let lines = (f64::from(output) * scale / f64::from(GRID) + 0.5).floor() as i32;
        lines.min(output / GRID).max(1) * GRID
    };
    (side(width), side(height))
}

#[cfg(test)]
mod preset_tests {
    use super::*;

    #[test]
    fn combined_fsr_frames_require_a_new_process_for_a_new_grid() {
        let locked = AtomicBool::new(false);
        record_generation(&locked, false);
        assert!(!locked.load(Relaxed));
        record_generation(&locked, true);
        record_generation(&locked, false);
        assert!(locked.load(Relaxed));

        let previous = AtomicU64::new(NOT_TAKEN);
        assert!(take_choice(&previous, 1, true, false, || unreachable!()));
        assert!(!take_choice(&previous, 2, true, true, || unreachable!()));
        assert_eq!(previous.load(Relaxed), 1);
    }

    #[test]
    fn a_removed_upscalers_number_asks_for_the_default() {
        assert_eq!(known(Some(1)), DEFAULT);
        assert_eq!(known(Some(3)), DEFAULT);
        assert_eq!(known(None), DEFAULT);
        assert_eq!(known(Some(OWN)), OWN);
        assert_eq!(known(Some(FSR)), FSR);
    }

    #[test]
    fn only_changing_an_active_generation_stream_resets_its_inputs() {
        let previous = AtomicU64::new(NOT_TAKEN);
        let quality = (u64::from(FSR) << UPSCALER_SHIFT) | u64::from((1.0_f32 / 1.5).to_bits());
        let native = (u64::from(FSR) << UPSCALER_SHIFT) | u64::from(1.0_f32.to_bits());
        let mut resets = Vec::new();
        for (choice, enabled, changed) in [
            (quality, true, true),
            (quality, true, false),
            (native, true, true),
            (native, true, false),
            (quality, true, true),
            (native, false, true),
            (native, true, false),
        ] {
            assert_eq!(
                take_choice(&previous, choice, false, enabled, || resets.push(choice)),
                changed
            );
            assert_eq!(previous.load(Relaxed), choice);
        }
        assert_eq!(resets, [native, quality]);
    }

    #[test]
    fn null_arguments_are_rejected_without_calling_a_runtime() {
        use std::ptr::{null, null_mut};
        let mut slot = null_mut();
        // SAFETY: every argument is null or the address of a live empty slot.
        unsafe {
            assert_eq!(create_context(&mut slot, null(), null()), FFX_PARAMETER);
            assert_eq!(destroy_context(&mut slot, null()), FFX_PARAMETER);
            assert_eq!(destroy_context(null_mut(), null()), FFX_PARAMETER);
            assert_eq!(query(&mut slot, null_mut()), FFX_PARAMETER);
            assert_eq!(dispatch(&mut slot, null()), FFX_PARAMETER);
        }
        assert!(slot.is_null());
    }

    #[test]
    fn context_free_phase_query_writes_only_its_output() {
        #[repr(C)]
        struct PhaseCount {
            kind: u64,
            next: *const c_void,
            render: u32,
            display: u32,
            out: *mut i32,
        }
        let mut output = [-1; 3];
        let mut desc = PhaseCount {
            kind: QUERY_PHASE_COUNT,
            next: std::ptr::null(),
            render: 0,
            display: 2560,
            out: &mut output[1],
        };
        let ask = |d: &mut PhaseCount| {
            // SAFETY: the C layout and the live output slot match this
            // query, which accepts a null context.
            unsafe { query(std::ptr::null_mut(), std::ptr::from_mut(d).cast()) }
        };
        assert_eq!(ask(&mut desc), FFX_PARAMETER);
        assert_eq!(output, [-1; 3]);
        desc.render = 1280;
        assert_eq!(ask(&mut desc), FFX_OK);
        assert_eq!(output, [-1, 32, -1]);
    }

    #[test]
    fn fsr_presets_resolve_on_the_title_grid() {
        for (factor, extent) in [
            (1.0, (2560, 1440)),
            (1.3, (1968, 1104)),
            (1.5, (1712, 960)),
            (1.7, (1504, 848)),
            (2.0, (1280, 720)),
            (3.0, (848, 480)),
        ] {
            assert_eq!(preset_size(2560, 1440, 1.0 / factor), extent);
        }
        assert_eq!(preset_size(2560, 1440, 0.0), (1712, 960));
        assert_eq!(preset_size(3840, 2160, 0.0), (1920, 1088));
        assert_eq!(preset_size(3840, 2160, 1.0 / 1.5), (2560, 1440));
        assert_eq!(preset_size(1920, 1080, 0.0), (1920, 1072));
        assert_eq!(preset_size(1280, 720, 0.0), (1280, 720));
    }
}

// FidelityFX API constants (`ffx_api.h`, `ffx_upscale.h`).
const FFX_OK: u32 = 0;
const FFX_ERROR: u32 = 1;
const FFX_UNKNOWN_DESCTYPE: u32 = 2;
const FFX_PARAMETER: u32 = 6;
const CREATE_UPSCALE: u64 = 0x0001_0000;
const DISPATCH_UPSCALE: u64 = 0x0001_0001;
const QUERY_PHASE_COUNT: u64 = 0x0001_0004;
const QUERY_JITTER_OFFSET: u64 = 0x0001_0005;
const QUERY_GPU_MEMORY: u64 = 0x0001_0008;
/// `FFX_UPSCALE_ENABLE_*` create flags.
const FFX_HDR: u32 = 1 << 0;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

/// The title's mode pick went through the detour: `picked` is what the
/// title's function gave, `answered` what the title is told.
pub fn mode_picked(picked: u32, answered: u32) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if picked != answered && !SAID.swap(true, Relaxed) {
        tracing::debug!(
            picked,
            answered,
            "upscaler: the title's mode pick answered with FidelityFX in place of its own, run by FSR"
        );
    }
    FORCED.fetch_add(u64::from(picked != answered), Relaxed);
}

/// A context the title made.
struct Context {
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    /// The runtime's side ([`crate::fsr`]); none where FSR is not there.
    fsr: Option<crate::fsr::Context>,
}

/// Since the start: the detour's answers that were not the title's.
static FORCED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: queries by type (phase count, jitter, memory,
/// other).
static QUERIES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The last dispatch's render and output size.
static SIZES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// The last upscaler dispatch's render width and height, then output width and height (0: none yet).
pub fn sizes() -> [u32; 4] {
    SIZES.each_ref().map(|s| s.load(Relaxed))
}
/// The jitter passed since the last report: x and y, least and most.
static JITTER: Mutex<Option<[f32; 4]>> = Mutex::new(None);
/// Diagnostics: the pre-exposure passed since the last report, least and
/// most, and how many were not finite.
#[cfg(feature = "diagnostics")]
static PRE_EXPOSURE: Mutex<Option<([f32; 2], u64)>> = Mutex::new(None);

/// Diagnostics: what a dispatch asks, as far as it stays the same from
/// frame to frame: the five resources (colour, depth, motion vectors,
/// exposure, output), the render and output sizes, a reset, and whether
/// the pre-exposure and the frame's time are finite and above 0.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Asked {
    resources: [usize; 5],
    sizes: [u32; 4],
    reset: bool,
    sound: [bool; 2],
}

/// Diagnostics: a line at each dispatch that asks something other than the
/// one before it ([`Asked`]), the first 200: the log then has the frame at
/// which the title changed a resource, asked a reset or passed a value no
/// evaluation can use (a picture that goes black and stays so after a
/// change of scene is one of these, or is not the upscaler's).
#[cfg(feature = "diagnostics")]
fn asked(now: Asked, pre_exposure: f32, frame_ms: f32) {
    static LAST: Mutex<Option<Asked>> = Mutex::new(None);
    static SAID: AtomicU64 = AtomicU64::new(0);
    {
        let mut p = PRE_EXPOSURE.lock().unwrap_or_else(|e| e.into_inner());
        let p = p.get_or_insert(([f32::MAX, f32::MIN], 0));
        if pre_exposure.is_finite() {
            p.0 = [p.0[0].min(pre_exposure), p.0[1].max(pre_exposure)];
        } else {
            p.1 += 1;
        }
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(now) {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    if first || SAID.fetch_add(1, Relaxed) >= 200 {
        return;
    }
    let [colour, depth, vectors, exposure, output] = now.resources;
    tracing::debug!(
        frame = crate::frame::current(),
        colour = format_args!("{colour:#x}"),
        depth = format_args!("{depth:#x}"),
        motion_vectors = format_args!("{vectors:#x}"),
        exposure = format_args!("{exposure:#x}"),
        output = format_args!("{output:#x}"),
        render = format_args!("{}x{}", now.sizes[0], now.sizes[1]),
        upscale = format_args!("{}x{}", now.sizes[2], now.sizes[3]),
        reset = now.reset,
        pre_exposure,
        frame_ms,
        "upscaler: a dispatch asks other than the one before it"
    );
}

fn header_type(desc: *const u8) -> u64 {
    // SAFETY: the title passes a description, its type first.
    unsafe { desc.cast::<u64>().read_unaligned() }
}

fn read<T: Copy>(desc: *const u8, offset: usize) -> T {
    // SAFETY: a field of the description the title passed, by the layout
    // of `ffx_upscale.h`.
    unsafe { desc.add(offset).cast::<T>().read_unaligned() }
}

/// `ffxCreateContext(context, description, allocator)`: a context for
/// FSR, also with the title's own taken (the title took the FidelityFX path
/// itself).
/// A context is written whatever the runtime answered: the title does not
/// test the result (`gctx_ffx_fsr_create_context_q`).
///
/// # Safety
/// A non-null `context` must point to an aligned, writable output slot.
/// A non-null `desc` and its chain must be readable for their declared
/// FidelityFX types. Destroy each context written to the slot exactly once
/// with [`destroy_context`], including one returned alongside a runtime error.
pub unsafe extern "system" fn create_context(
    context: *mut *mut c_void,
    desc: *const u8,
    _alloc: *const c_void,
) -> u32 {
    let _zone = vint_tracy::zone!("upscaler: create context");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != CREATE_UPSCALE {
        once_unknown("create", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    // The title's first question, if it asked none before.
    taken();
    let (fsr, code) = if ready(FSR) {
        let (fsr, code) = crate::fsr::create(desc);
        (Some(fsr), code)
    } else {
        (None, FFX_OK)
    };
    let ctx = Context {
        flags: read(desc, 0x10),
        max_render: [read(desc, 0x14), read(desc, 0x18)],
        max_upscale: [read(desc, 0x1C), read(desc, 0x20)],
        fsr,
    };
    tracing::info!(
        fsr = ctx.fsr.is_some(),
        flags = format_args!("{:#x}", ctx.flags),
        hdr = ctx.flags & FFX_HDR != 0,
        depth_inverted = ctx.flags & FFX_DEPTH_INVERTED != 0,
        auto_exposure = ctx.flags & FFX_AUTO_EXPOSURE != 0,
        max_render = format_args!("{}x{}", ctx.max_render[0], ctx.max_render[1]),
        max_upscale = format_args!("{}x{}", ctx.max_upscale[0], ctx.max_upscale[1]),
        "upscaler: the title made its FidelityFX context"
    );
    // SAFETY: the title's slot for the context.
    unsafe { context.write(Box::into_raw(Box::new(ctx)).cast()) };
    code
}

/// `ffxDestroyContext(context, allocator)`.
///
/// # Safety
/// A non-null `context` must point to an exclusively accessible, aligned
/// slot containing null or a live handle from [`create_context`]. No calls
/// may still be using the handle, including through another copy of it.
pub unsafe extern "system" fn destroy_context(
    context: *mut *mut c_void,
    _alloc: *const c_void,
) -> u32 {
    if context.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: made by `create_context`; the title destroys it once.
    drop(unsafe { Box::from_raw(ctx.cast::<Context>()) });
    // SAFETY: the title's slot.
    unsafe { context.write(std::ptr::null_mut()) };
    tracing::debug!("upscaler: the title destroyed its FidelityFX context");
    FFX_OK
}

/// FSR's Halton number (`ffx_fsr3upscaler.cpp` `halton`).
fn halton(index: i32, base: i32) -> f32 {
    let (mut f, mut result) = (1.0f32, 0.0f32);
    let mut current = index;
    while current > 0 {
        f /= base as f32;
        result += f * (current % base) as f32;
        current = (current as f32 / base as f32).floor() as i32;
    }
    result
}

/// `ffxQuery(context, description)`: the runtime's
/// answer on its context, else answered here.
///
/// # Safety
/// A non-null `context` must point to an aligned, readable slot containing
/// null or a handle from [`create_context`] that stays live during the call.
/// A non-null `desc` must match the declared FidelityFX query layout,
/// including valid chain links and writable, aligned output pointers.
pub unsafe extern "system" fn query(context: *mut *mut c_void, desc: *mut u8) -> u32 {
    if desc.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = if context.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { context.read() }
    };
    if !ctx.is_null() {
        // SAFETY: made by `create_context`, alive until the title destroys
        // it.
        let ctx = unsafe { &*ctx.cast::<Context>() };
        if let Some(fsr) = &ctx.fsr
            && let Some(code) = crate::fsr::query(fsr, desc)
        {
            let i = match header_type(desc) {
                QUERY_PHASE_COUNT => 0,
                QUERY_JITTER_OFFSET => 1,
                _ => 2,
            };
            QUERIES[i].fetch_add(1, Relaxed);
            return code;
        }
    }
    let desc = desc.cast_const();
    match header_type(desc) {
        QUERY_PHASE_COUNT => {
            QUERIES[0].fetch_add(1, Relaxed);
            let render: u32 = read(desc, 0x10);
            let display: u32 = read(desc, 0x14);
            let out: *mut i32 = read(desc, 0x18);
            if render == 0 || out.is_null() {
                return FFX_PARAMETER;
            }
            // As FSR: 8 times the ratio of pixel areas.
            let count = (8.0f32 * (display as f32 / render as f32).powf(2.0)) as i32;
            // SAFETY: the title's out pointer.
            unsafe { out.write(count) };
            FFX_OK
        }
        QUERY_JITTER_OFFSET => {
            QUERIES[1].fetch_add(1, Relaxed);
            let index: i32 = read(desc, 0x10);
            let count: i32 = read(desc, 0x14);
            let (x, y): (*mut f32, *mut f32) = (read(desc, 0x18), read(desc, 0x20));
            if count <= 0 || x.is_null() || y.is_null() {
                return FFX_PARAMETER;
            }
            let i = index.rem_euclid(count) + 1;
            // SAFETY: the title's out pointers.
            unsafe {
                x.write(halton(i, 2) - 0.5);
                y.write(halton(i, 3) - 0.5);
            }
            FFX_OK
        }
        QUERY_GPU_MEMORY => {
            QUERIES[2].fetch_add(1, Relaxed);
            let out: *mut u64 = read(desc, 0x10);
            if out.is_null() {
                return FFX_PARAMETER;
            }
            // SAFETY: `FfxApiEffectMemoryUsage`: total, aliasable.
            unsafe {
                out.write_unaligned(0);
                out.add(1).write_unaligned(0);
            }
            FFX_OK
        }
        other => {
            QUERIES[3].fetch_add(1, Relaxed);
            once_unknown("query", other);
            FFX_UNKNOWN_DESCTYPE
        }
    }
}

fn once_unknown(call: &str, kind: u64) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!(
            call,
            kind = format_args!("{kind:#x}"),
            "upscaler: a FidelityFX description of a kind not answered (said once)"
        );
    }
}

/// A title resource's host copy (for [`crate::fsr`]), made readable as a
/// draw's shader view is (`draw.rs` `readable`): the title hands its
/// upscaler inputs in a layout shaders read them in.
pub(crate) fn input_resource<'a>(
    list: &crate::host::HostList,
    resource: This,
) -> Option<&'a ID3D12Resource> {
    const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
    if resource.is_null() {
        return None;
    }
    let aliased = crate::resource::alias_of(resource)
        .is_some_and(|source| crate::texture::alias(list, resource, source));
    #[cfg(feature = "diagnostics")]
    if !aliased
        && let Some(t) = crate::resource::host_resource(resource)
        && crate::texture::title_written(t)
    {
        crate::texture::used(resource);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = aliased;
    crate::list::uses(list, resource, NON_PIXEL_SHADER_RESOURCE);
    crate::resource::host_resource(resource)
}

/// The output's host copy (for [`crate::fsr`]): the title hands its
/// upscaler an output in the unordered access layout.
pub(crate) fn output_resource<'a>(
    list: &crate::host::HostList,
    resource: This,
) -> Option<&'a ID3D12Resource> {
    const UNORDERED_ACCESS: u32 = 0x8;
    if resource.is_null() {
        return None;
    }
    crate::list::uses(list, resource, UNORDERED_ACCESS);
    crate::resource::host_resource(resource)
}

/// `ffxDispatch(context, description)` records FSR in the title's
/// command list.
///
/// # Safety
/// A non-null `context` must point to an aligned, readable slot containing
/// null or a handle from [`create_context`] that stays live during the call.
/// A non-null `desc` and its chain must be readable for their declared
/// FidelityFX types and name an open list and live resources that the
/// caller may use for this dispatch.
pub unsafe extern "system" fn dispatch(context: *mut *mut c_void, desc: *const u8) -> u32 {
    let _zone = vint_tracy::zone!("upscaler: evaluate");
    if context.is_null() || desc.is_null() {
        return FFX_PARAMETER;
    }
    if header_type(desc) != DISPATCH_UPSCALE {
        once_unknown("dispatch", header_type(desc));
        return FFX_UNKNOWN_DESCTYPE;
    }
    // SAFETY: the title's slot, holding what `create_context` wrote.
    let ctx = unsafe { context.read() };
    if ctx.is_null() {
        return FFX_PARAMETER;
    }
    // SAFETY: made by `create_context`, alive until the title destroys it.
    let ctx = unsafe { &*ctx.cast::<Context>() };
    let title_list = read::<usize>(desc, 0x10) as This;
    // `FfxApiResource`: the resource first, 0x30 bytes each.
    let resource = |offset: usize| read::<usize>(desc, offset) as This;
    let exposure = resource(0xA8);
    let jitter: [f32; 2] = [read(desc, 0x168), read(desc, 0x16C)];
    let scale: [f32; 2] = [read(desc, 0x170), read(desc, 0x174)];
    let render: [u32; 2] = [read(desc, 0x178), read(desc, 0x17C)];
    let upscale: [u32; 2] = [read(desc, 0x180), read(desc, 0x184)];
    let frame_ms: f32 = read(desc, 0x190);
    let pre_exposure: f32 = read(desc, 0x194);
    let reset = read::<u8>(desc, 0x198) != 0;
    for (i, v) in render.iter().chain(&upscale).enumerate() {
        SIZES[i].store(*v, Relaxed);
    }
    {
        let mut j = JITTER.lock().unwrap_or_else(|e| e.into_inner());
        let j = j.get_or_insert([f32::MAX, f32::MIN, f32::MAX, f32::MIN]);
        *j = [
            j[0].min(jitter[0]),
            j[1].max(jitter[0]),
            j[2].min(jitter[1]),
            j[3].max(jitter[1]),
        ];
    }
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                render = format_args!("{}x{}", render[0], render[1]),
                upscale = format_args!("{}x{}", upscale[0], upscale[1]),
                jitter = format_args!("{} {}", jitter[0], jitter[1]),
                motion_scale = format_args!("{} {}", scale[0], scale[1]),
                frame_ms,
                pre_exposure,
                reset,
                exposure_given = !exposure.is_null(),
                fsr = ctx.fsr.is_some(),
                "upscaler: the title's first upscaler dispatch"
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    asked(
        Asked {
            resources: [resource(0x18), resource(0x48), resource(0x78), exposure, resource(0x138)]
                .map(|r| r as usize),
            sizes: [render[0], render[1], upscale[0], upscale[1]],
            reset,
            sound: [
                pre_exposure.is_finite() && pre_exposure > 0.0,
                frame_ms.is_finite() && frame_ms > 0.0,
            ],
        },
        pre_exposure,
        frame_ms,
    );
    match &ctx.fsr {
        Some(fsr) => crate::fsr::dispatch(fsr, ctx.flags, desc, title_list),
        None => FFX_ERROR,
    }
}

/// The report's line (diagnostics builds): what was counted since the last.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if !crate::fsr::ready() {
        return;
    }
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    let jitter = JITTER.lock().unwrap_or_else(|e| e.into_inner()).take();
    let jitter = jitter.map_or("none".to_owned(), |j| {
        format!("x {:.3}..{:.3}, y {:.3}..{:.3}", j[0], j[1], j[2], j[3])
    });
    let s: Vec<u32> = SIZES.iter().map(|v| v.load(Relaxed)).collect();
    let pre = PRE_EXPOSURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let pre = pre.map_or("none".to_owned(), |(p, bad)| {
        format!("{}..{}, {bad} not finite", p[0], p[1])
    });
    let fsr = crate::fsr::report(frames);
    tracing::debug!(
        "  upscaler (VINT_UPSCALER) per frame: {fsr}; queries {:.2} phase counts, {:.2} jitters, {:.2} memory, {:.2} \
         other; jitter passed {jitter}; pre-exposure passed {pre}; last render {}x{}, output {}x{}; since the start \
         {} mode picks answered with FidelityFX",
        per(&QUERIES[0]),
        per(&QUERIES[1]),
        per(&QUERIES[2]),
        per(&QUERIES[3]),
        s[0],
        s[1],
        s[2],
        s[3],
        FORCED.load(Relaxed),
    );
}
