//! Seam `upscale/choice`: the output size and the upscaler the title runs, at
//! boot and while it plays.
//!
//! [`take`] is the one place a choice becomes what the title's own code reads:
//! the output size, the temporal technique's scene scale ([`crate::output_size`]), the technique
//! pick, the FSR 4 render scale and model ([`crate::fsr4`]). The boot takes the
//! settings' choice before the title starts. In game the render loop's call of
//! its frame hands over a new one: a choice that can run is kept ready and the
//! title's own frame reset is asked, on the render thread before the frame
//! tests the request; the reset's size callback takes it, then the title makes
//! every size-dependent object and the technique again with its own functions.
//!
//! The reset's callback loop runs here too ([`reset`]): what a callback
//! released leaves before the next one makes its own.
//!
//! Cost: a frame is three relaxed loads while nothing waits.
//!
//! That the title's reset carries an upscaler change was shown by VODKA; no
//! code of it is used.

mod hooks;
mod install;
pub mod reset;
#[cfg(test)]
mod tests;

use enginehook_contract::refusal::Refusal;
use enginehook_settings::model::Settings;

pub use install::{audit, install, install_table};

/// Seam of the upscaler choice.
pub const SEAM: &str = "upscale/choice";

enginehook_telemetry::counters! {
    pub ASKED = "upscale/choice-asked";
    pub REFUSED = "upscale/choice-refused";
    pub TAKEN = "upscale/choice-taken";
}

/// One choice, decoded from the settings: taken whole or not at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The engine's output size.
    pub output: (u32, u32),
    /// What the title's own temporal technique draws the scene at.
    pub scene: crate::output_size::Scene,
    /// FSR 4 and its settings; `None`: the title's own technique.
    pub fsr4: Option<crate::fsr4::Choice>,
}

impl Choice {
    pub fn of_settings(settings: &Settings) -> Result<Choice, Refusal> {
        if !settings.drawable() {
            return Err(UNDRAWABLE);
        }
        Ok(Choice {
            output: settings.output_size(),
            scene: crate::output_size::scene_of(settings.upscaler),
            fsr4: crate::fsr4::of_settings(settings)?,
        })
    }
}

/// Makes `choice` what the title's next size query and technique create read.
/// Called with the title not started (boot) or inside its reset, after its
/// wait for the GPU and before any size is read. Answers whether the output
/// is another one.
fn take(choice: Choice) -> Result<bool, Refusal> {
    let before = enginehook_contract::display::set_output(choice.output)?;
    crate::output_size::take_scene(choice.scene)?;
    crate::fsr4::take_choice(choice.fsr4);
    // The create of an FSR 4 context names its model again.
    enginehook_settings::model::set_fsr4_active(None);
    Ok(before != choice.output)
}

/// Whether `choice` can run here: FSR 4 by the preparation of its own create
/// ([`crate::fsr4::check`]), the title's own technique always.
fn runs_here(settings: &Settings, choice: &Choice) -> Result<(), Refusal> {
    let Some(fsr4) = &choice.fsr4 else { return Ok(()) };
    let owner = crate::device::owner().ok_or(NO_DEVICE)?;
    let output = choice.output;
    let render = enginehook_settings::model::fsr4_render(output, settings.render_percent());
    crate::fsr4::check(fsr4, crate::fsr4::choice().as_ref(), owner.open().device(), render, output)
}

/// The device seam has published no device yet.
const NO_DEVICE: Refusal = Refusal::new("upscaler-no-device");

/// The output is larger than the title draws without an upscaler that
/// renders fewer pixels ([`Settings::drawable`]).
const UNDRAWABLE: Refusal = Refusal::new("upscaler-output-undrawable");

/// A refusal in words, short enough for the menu's line with its name.
pub(crate) fn in_words(refusal: Refusal) -> &'static str {
    use enginehook_d3d12::upscale::{ffx, model};
    if refusal == ffx::UPSCALER_MISSING || refusal == ffx::LOADER_MISSING {
        "FSR 4 file missing"
    } else if refusal == ffx::NO_PROVIDER || refusal == ffx::PROVIDER_NOT_4 {
        "the card has no FSR 4"
    } else if refusal == ffx::OWN_UPSCALER {
        "your upscaler refused"
    } else if refusal == model::MODEL_OWN_UPSCALER {
        "set FSR 4 model to Auto"
    } else if refusal == model::MODEL_UNSUPPORTED {
        "model not for this card"
    } else if refusal == UNDRAWABLE {
        "5K needs an upscaler"
    } else {
        "FSR 4 not usable"
    }
}
