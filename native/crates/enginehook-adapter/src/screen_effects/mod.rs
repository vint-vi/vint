//! Seam `policy/screen-effects`: code patches that remove a screen effect the
//! settings leave out, each behind its own `effect_*` key
//! (`enginehook_settings::effects`). An effect that is on installs nothing:
//! no patch, no check in a frame. The other effects are left out of the console
//! programs before translation (`enginehook_decompiler::effects::leave_out`).

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the screen effects.
pub const SEAM: &str = "policy/screen-effects";
