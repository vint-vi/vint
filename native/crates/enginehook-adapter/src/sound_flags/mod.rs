//! Seam `policy/sound-flags`: the title reads two flags of a sound's settings
//! with an instruction every processor has.
//!
//! The title copies the flags' byte beside itself with `insertq`, which only
//! AMD processors have. Elsewhere the loader makes such an instruction a call
//! when it first faults, by one exchange of the sixteen bytes around it. These
//! two places lie across two such blocks, so they faulted at every pass, for
//! each sound and update.
//!
//! The new instruction stands in the bytes of the old one, on every
//! processor: no hook, no call, nothing of ours while the title runs.

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the two places.
pub const SEAM: &str = "policy/sound-flags";

/// `insertq xmm0, xmm0, 8, 8`: byte 1 becomes byte 0.
const TITLE: [u8; 6] = [0xF2, 0x0F, 0x78, 0xC0, 0x08, 0x08];
/// `vpunpcklbw xmm0, xmm0, xmm0` and a two-byte no-op: every low byte twice,
/// so byte 1 becomes byte 0. The other bytes differ from the title's; the mask
/// that follows drops them.
const PLAIN: [u8; 6] = [0xC5, 0xF9, 0x60, 0xC0, 0x66, 0x90];
