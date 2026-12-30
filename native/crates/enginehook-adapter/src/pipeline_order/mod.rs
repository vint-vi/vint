//! Seam `create/pipeline-ps-order`: the pixel shader object's force flag
//! (`SetPixelShaderDepthForceZOrderX`) read at the engine's graphics PSO
//! decision.
//!
//! The engine reads the shader set `[pipeline+8]`, builds the `0x2B0` stream from
//! it and calls the device's `0x2B0` create on the same thread. The pixel shader
//! object is `[[pipeline+8]+0x10]`; its byte `+0x55` is stage-record byte `0x0D`,
//! and bit 6 is the force flag (no runtime writer). The stream cannot lead back
//! to the object (a `0xDCE7` stage is inflated into a fresh buffer), so the flag
//! is read here, once per PSO decision, and handed to the create through
//! [`enginehook_d3d12::pipeline::with_pixel_shader`]. The engine's own function
//! then runs unchanged (trampoline). A decision whose library lookup hits creates
//! nothing, and the scope is unused.
//!
//! Cost: one PSO decision is one entry, two loads and a byte test; nothing on
//! the draw path.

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
pub const SEAM: &str = "create/pipeline-ps-order";

enginehook_telemetry::counters! {
    pub DECISIONS = "create/pipeline-ps-order/decisions";
    pub FORCED = "create/pipeline-ps-order/forced";
    pub NO_PIXEL = "create/pipeline-ps-order/no-pixel-shader";
}

/// The site table does not parse.
pub const BAD_TABLE: Refusal = Refusal::new("pipeline-ps-order-site-table");
/// The image is not the one the row was measured on.
pub const BAD_IMAGE: Refusal = Refusal::new("pipeline-ps-order-image-mismatch");
/// The row is malformed or the table lacks the contract's row.
pub const BAD_ROW: Refusal = Refusal::new("pipeline-ps-order-site-row");
/// The loaded bytes differ from the row.
pub const BAD_BYTES: Refusal = Refusal::new("pipeline-ps-order-site-bytes");
/// The detour writer failed.
pub const PATCH_FAILED: Refusal = Refusal::new("pipeline-ps-order-patch-failed");
/// The detour ran before its trampoline was stored.
pub const NOT_INSTALLED: Refusal = Refusal::new("pipeline-ps-order-not-installed");
/// The PSO decision's record has no shader set.
pub const NO_SHADER_SET: Refusal = Refusal::new("pipeline-ps-order-no-shader-set");
