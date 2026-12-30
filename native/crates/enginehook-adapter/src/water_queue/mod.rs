//! Seam `policy/water-queue`: water lighting and particle pre-render are recorded
//! on the graphics queue instead of the async compute queue.
//!
//! The title decides the queue of each async pass by one bit of a mask it
//! writes once at boot; without the bit it takes its own graphics arm. Every
//! other pass keeps its bit. One seam for both, because one immediate holds
//! the mask.
//! - Water lighting is a workaround: GPU hangs were observed in this pass on
//!   the compute queue and their cause is unknown; its shaders and work are
//!   unchanged.
//! - Particle pre-render is shorter than the hand-over between the queues, so
//!   the graphics queue stood idle around it.

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the two passes' queue.
pub const SEAM: &str = "policy/water-queue";
