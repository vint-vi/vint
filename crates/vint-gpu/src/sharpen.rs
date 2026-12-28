//! Sharpening of the upscaled picture, one strength ([`ask`], from the
//! layer's settings): FSR sharpens with its own RCAS, given the strength in
//! its dispatch (`crate::fsr`). With the title's own upscaler nothing is
//! sharpened.
//!
//! The title sharpens neither: its FidelityFX dispatch asks for none (the
//! FSR object's sharpness, 0 from its constructor), and its own sharpening
//! pass runs only below upscaler mode 2, so never with TAA2 (6) or
//! FidelityFX (7). Off by default, as on the console.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The strength asked for, 0 (off) to 1, as an `f32`'s bits.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// Asks for a strength, 0 (off) to 1; taken at the next dispatch.
pub fn ask(strength: f64) {
    let s = if strength.is_finite() {
        strength.clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    ASKED.store(s.to_bits(), Relaxed);
}

/// The strength asked for, 0 (off) to 1.
pub fn strength() -> f32 {
    f32::from_bits(ASKED.load(Relaxed))
}

/// For the settings menu: how the sharpening asked for stands.
pub fn status() -> String {
    let key = if strength() <= 0.0 {
        "status.sharpen_off"
    } else if crate::upscale::on() {
        "status.sharpen_fsr"
    } else {
        "status.sharpen_title_unsupported"
    };
    vint_core::i18n::text(key).to_owned()
}
