//! Seam `policy/title-graphics-tab`: the title's own hidden Graphics tab, back
//! in its Settings screen.
//!
//! The title builds and draws the tab from its own member records; the seam
//! asks for the tab beside Display, answers the texts the title does not have,
//! greys the rows that cannot be set, and sends every change to the one stored
//! value (`enginehook_settings::hub::title_menu`). What the title's screen
//! asks for itself never changes a member of the tab.
//!
//! Cost: nothing on the frame path. The hooks run while the Settings screen is
//! open; the text hooks also for a text the title does not have, where they
//! cost one table lookup.

pub mod decode;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod install;
mod texts;
#[cfg(test)]
mod tests;

#[cfg(windows)]
pub use install::{audit, install, install_table};

use enginehook_contract::refusal::Refusal;

/// Seam name.
pub const SEAM: &str = "policy/title-graphics-tab";

/// The site table does not parse.
pub const BAD_TABLE: Refusal = Refusal::new("title-graphics-tab-site-table");
/// The image is not the one the rows were measured on.
pub const BAD_IMAGE: Refusal = Refusal::new("title-graphics-tab-image-mismatch");
/// A row is malformed or the table lacks one of the contract's rows.
pub const BAD_ROW: Refusal = Refusal::new("title-graphics-tab-site-row");
/// The loaded code is not the row's.
pub const BAD_BYTES: Refusal = Refusal::new("title-graphics-tab-site-bytes");
/// A patch could not be placed.
pub const PATCH_FAILED: Refusal = Refusal::new("title-graphics-tab-patch-failed");
/// A hook ran before the install stored what it calls.
pub const NOT_INSTALLED: Refusal = Refusal::new("title-graphics-tab-hook-without-install");
