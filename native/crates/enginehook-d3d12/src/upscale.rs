//! Temporal upscaling on the PC: the AMD FidelityFX SDK host the title's own
//! FidelityFX technique calls into.

pub mod ffx;
// VINT, 2026-12-30. Private temporal inputs for the FSR 4 dispatch.
pub mod frame_inputs;
pub mod masks;
mod temporal;
pub mod model;
pub mod origin;
