//! Seam `upscale/fsr4`: the title's own FidelityFX technique (type 7) on the
//! PC FidelityFX SDK.
//!
//! Installed at every boot; what the rows answer is the taken choice
//! ([`crate::upscaler`]), read when the title asks:
//!
//! - the technique pick answers 7 under FSR 4, so the title creates its
//!   FidelityFX technique in place of its TAA and builds the complete upscale
//!   request itself; else the title's own pick runs;
//! - the technique's render size (vtable `+0x50`) uses the user's render scale
//!   ([`enginehook_settings::model::fsr4_scale`]);
//! - the four FidelityFX import thunks reach [`hooks`], which decode the
//!   title's description once, translate the device and the command list
//!   (console objects -> native) and forward to the signed PC SDK DLLs
//!   ([`enginehook_d3d12::upscale::ffx::Sdk`]).
//!
//! The engine output stays the client (the output-size seam writes 100 %)
//! and the present is 1:1.

pub mod decode;
mod hooks;
mod install;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::Refusal;

pub use hooks::{
    check, create_context, destroy_context, dispatch, pick, query, retire_waiting, retire_when_done, retire_when_quiet,
    stop_unless_the_model_runs,
};
pub use install::{audit, install, install_table};

/// Seam of the FSR 4 upscaler.
pub const SEAM: &str = "upscale/fsr4";

enginehook_telemetry::counters! {
    pub CREATE_REQUESTS = "upscale/fsr4-create-requests";
    pub CREATES = "upscale/fsr4-create";
    pub DISPATCH_REQUESTS = "upscale/fsr4-dispatch-requests";
    pub DISPATCHES = "upscale/fsr4-dispatch";
    pub QUERIES = "upscale/fsr4-query";
    pub DESTROYS = "upscale/fsr4-destroy";
    pub RETIRED = "upscale/fsr4-retired";
}

/// What the user chose under FSR 4.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The render scale in percent (one of the settings' render scales).
    pub percent: u8,
    /// The render scale the title multiplies the display size by.
    pub scale: f32,
    /// The folder the two FidelityFX DLLs are loaded from.
    pub dll_dir: PathBuf,
    /// The FSR 4 model (AMD's choice unless the user forced one).
    pub model: enginehook_d3d12::upscale::model::Model,
    /// VINT, 2026-12-30. Which missing temporal hints to estimate.
    pub masks: enginehook_settings::model::FsrMasks,
    /// RCAS in the FidelityFX dispatch, 0 to disable or None for the title's choice.
    pub sharpness: Option<u8>,
}

/// The settings' DLL folder cannot be resolved against the binary's folder.
pub const DLL_DIR: Refusal = Refusal::new("fsr4-dll-dir-invalid");

/// The taken choice, `None` under another upscaler.
static CHOICE: Mutex<Option<Choice>> = Mutex::new(None);
/// Whether [`CHOICE`] is `Some`: the pick's answer.
static CHOSEN: AtomicBool = AtomicBool::new(false);
/// The taken render scale (bits): the patched render-size code loads it.
static SCALE: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// The taken choice, if it is FSR 4.
pub fn choice() -> Option<Choice> {
    CHOICE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Makes `choice` what the title's next size query and technique create use
/// ([`crate::upscaler::take`], its one caller).
pub(crate) fn take_choice(choice: Option<Choice>) {
    if let Some(choice) = &choice {
        SCALE.store(choice.scale.to_bits(), Ordering::Release);
    }
    let chosen = choice.is_some();
    *CHOICE.lock().unwrap_or_else(PoisonError::into_inner) = choice;
    CHOSEN.store(chosen, Ordering::Release);
}

/// The DLL folder of the settings value `setting`: empty = the folder of
/// `exe`; a relative path is relative to it.
pub fn dll_dir(setting: &str, exe: Option<&std::path::Path>) -> Result<PathBuf, Refusal> {
    let base = exe.and_then(std::path::Path::parent);
    let setting = setting.trim();
    if setting.is_empty() {
        return base.map(std::path::Path::to_path_buf).ok_or(DLL_DIR);
    }
    let path = PathBuf::from(setting);
    if path.is_absolute() {
        Ok(path)
    } else {
        base.map(|base| base.join(path)).ok_or(DLL_DIR)
    }
}

/// The choice from the settings (`None` unless the upscaler is FSR 4).
pub fn of_settings(settings: &enginehook_settings::model::Settings) -> Result<Option<Choice>, Refusal> {
    if settings.upscaler != enginehook_settings::model::Upscaler::Temporal {
        return Ok(None);
    }
    let percent = settings.render_percent();
    let exe = std::env::current_exe().ok();
    Ok(Some(Choice {
        percent,
        scale: enginehook_settings::model::fsr4_scale(percent),
        dll_dir: dll_dir(&settings.fsr4_dll_dir, exe.as_deref())?,
        model: model_of(settings.fsr4_model),
        masks: settings.fsr_masks,
        sharpness: settings.fsr_sharpness,
    }))
}

/// The backend model of the settings' choice.
pub fn model_of(model: enginehook_settings::model::Fsr4Model) -> enginehook_d3d12::upscale::model::Model {
    use enginehook_d3d12::upscale::model::Model;
    use enginehook_settings::model::Fsr4Model;
    match model {
        Fsr4Model::Auto => Model::Auto,
        Fsr4Model::Int8 => Model::Int8,
        Fsr4Model::Int8Lite => Model::Int8Lite,
    }
}
