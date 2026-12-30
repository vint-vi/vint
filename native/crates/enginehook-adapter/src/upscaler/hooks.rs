//! The render loop's frame call and the reset's size callback.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_settings::hub;
use enginehook_telemetry::count;

use super::{Choice, SEAM, in_words, runs_here, take};

/// The title's frame, reset request and size callback, set by the install.
pub static FRAME: AtomicUsize = AtomicUsize::new(0);
pub static REQUEST: AtomicUsize = AtomicUsize::new(0);
pub static ORIGINAL_SIZES: AtomicUsize = AtomicUsize::new(0);

/// A hook ran before the install stored the title's function.
pub(super) const NOT_INSTALLED: Refusal = Refusal::new("upscaler-not-installed");

/// The choice that can run, until the reset takes it.
static READY: Mutex<Option<Choice>> = Mutex::new(None);
/// Whether [`READY`] holds one: the reset is asked every frame until taken.
static ASKING: AtomicBool = AtomicBool::new(false);

fn installed(function: &AtomicUsize) -> usize {
    match function.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        at => at,
    }
}

/// Hands a new choice over, then runs the title's frame.
pub extern "system" fn render_frame(driver: *mut c_void) {
    if hub::upscaler_waiting() || ASKING.load(Ordering::Relaxed) {
        serve();
    }
    if crate::fsr4::retire_waiting() {
        crate::fsr4::retire_when_done();
    }
    // SAFETY: the call's own target, checked at install; one argument.
    let frame: extern "system" fn(*mut c_void) = unsafe { std::mem::transmute(installed(&FRAME)) };
    enginehook_telemetry::step_begins("render-frame");
    frame(driver);
    enginehook_telemetry::step_ends("render-frame");
}

fn serve() {
    if !ASKING.load(Ordering::Relaxed) {
        if !crate::title_settings::booted() {
            hub::upscaler_held(crate::title_settings::decode::Held::Booting.text());
            return;
        }
        let Some(settings) = hub::take_upscaler_choice() else { return };
        let choice = match Choice::of_settings(&settings).and_then(|choice| runs_here(&settings, &choice).map(|()| choice)) {
            Ok(choice) => choice,
            Err(refusal) => {
                count!(super::REFUSED);
                tracing::warn!(upscaler = settings.upscaler.key(), refusal = refusal.name(), "upscale: choice refused, the running one stays");
                hub::upscaler_refused(in_words(refusal), refusal.name());
                return;
            }
        };
        count!(super::ASKED);
        tracing::info!(
            upscaler = settings.upscaler.key(),
            output = ?choice.output,
            percent = settings.render_percent(),
            model = settings.fsr4_model.key(),
            "upscale: choice ready, the title's frame reset is asked"
        );
        *READY.lock().unwrap_or_else(PoisonError::into_inner) = Some(choice);
        ASKING.store(true, Ordering::Relaxed);
    }
    // SAFETY: the title's own request (row `reset_request`): one byte store,
    // no argument read.
    let request: extern "system" fn() = unsafe { std::mem::transmute(installed(&REQUEST)) };
    request();
}

/// The ready choice becomes the title's before it does.
pub extern "system" fn reset_sizes() {
    if ASKING.swap(false, Ordering::Relaxed)
        && let Some(choice) = READY.lock().unwrap_or_else(PoisonError::into_inner).take()
    {
        let running = enginehook_contract::display::output();
        tracing::info!(running = ?running, output = ?choice.output, scene = ?choice.scene, fsr4_percent = ?choice.fsr4.as_ref().map(|c| c.percent), "upscale: choice taken");
        if take(choice).unwrap_or_else(|refusal| stop(SEAM, refusal)) {
            crate::output_size::resize::resize();
        }
        count!(super::TAKEN);
        hub::upscaler_taken();
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the title's own callback, same signature.
    let sizes: extern "system" fn() = unsafe { std::mem::transmute(installed(&ORIGINAL_SIZES)) };
    sizes();
}
