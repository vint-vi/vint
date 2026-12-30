//! Seam `policy/profile-override`: the language and the subtitles of the
//! EngineHook settings (F10 > Game, `enginehook-settings.ini`) prevail over
//! the title's settings profile, a save's own included, and the graphics
//! members the title reads only at its init take the settings' choice.
//!
//! `SetSystemSettingsAndApply` is the one function that makes a settings wrapper
//! the manager's current one and tells the listeners. It is detoured at its entry:
//! the hook writes `general.language` (joaat of the title's language code) and
//! `hud.subtitles` (0 off, the title's own "on" value) into the wrapper, and every
//! member of `enginehook_settings::knobs` that applies at the next launch
//! (`start_stores`, fixed at the install) into its collection, then the title's
//! apply runs unchanged. The boot apply comes before the title's graphics init,
//! which reads those members once. Every apply goes through it: the boot apply
//! after the profile load, the title's queued and deferred requests, the
//! resolution refresh. The profile the title saves is its current wrapper, so it
//! holds these values from then on.
//!
//! Cost: a few applies per session; nothing on the frame path.

pub mod decode;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod install;
#[cfg(test)]
mod tests;

#[cfg(windows)]
pub use install::{audit, install, install_table};

use enginehook_contract::refusal::Refusal;

/// Seam name.
pub const SEAM: &str = "policy/profile-override";

enginehook_telemetry::counters! {
    pub APPLIES = "policy/profile-override/applies";
}

/// The site table does not parse.
pub const BAD_TABLE: Refusal = Refusal::new("profile-override-site-table");
/// The image is not the one the rows were measured on.
pub const BAD_IMAGE: Refusal = Refusal::new("profile-override-image-mismatch");
/// A row is malformed, its fields disagree with its bytes, or the table
/// lacks one of the contract's rows.
pub const BAD_ROW: Refusal = Refusal::new("profile-override-site-row");
/// The loaded bytes differ from a row.
pub const BAD_BYTES: Refusal = Refusal::new("profile-override-site-bytes");
/// The detour writer failed.
pub const PATCH_FAILED: Refusal = Refusal::new("profile-override-patch-failed");
/// The detour ran before its trampoline was stored.
pub const NOT_INSTALLED: Refusal = Refusal::new("profile-override-not-installed");
/// The title handed its apply no wrapper.
pub const NO_WRAPPER: Refusal = Refusal::new("profile-override-wrapper-null");
/// A member's store falls outside the wrapper, or the collection's place in it
/// is not known (the seam `policy/title-settings` is not installed).
pub const START_OUTSIDE: Refusal = Refusal::new("profile-override-start-store");
/// The resolved language has no title code (cannot happen after resolve).
pub const NO_LANGUAGE: Refusal = Refusal::new("profile-override-no-language");
