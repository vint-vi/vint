//! Seam `policy/occlusion-raster`: the two rasterisers of the title's
//! software occlusion, ours on every processor.
//!
//! The title draws its occluders into twelve tiles of 32 x 24 pixels, four
//! samples a pixel, eight samples an instruction. [`wide`] does the same
//! arithmetic lane by lane in 512-bit registers, sixteen samples an
//! operation; [`half`] in 256-bit ones, eight; both give the title's bits.
//! [`scalar`] is the same again one sample at a time, the reference of the
//! tests and of nothing else. None holds a fact of the title beyond the
//! layout of a record and of a tile.
//!
//! The tile task's two calls reach the form chosen once at install
//! (`direct`): [`wide`] on a processor with AVX-512, else [`half`]. The
//! measuring build can instead run ours and the title's on the same tile
//! and compare every sample (`beside`, trial switch `occlusion-beside` held
//! for the run): the check for any later change here.

#[cfg(all(windows, target_arch = "x86_64", feature = "telemetry"))]
mod beside;
#[cfg(target_arch = "x86_64")]
mod direct;
#[cfg(target_arch = "x86_64")]
pub mod half;
#[cfg(target_arch = "x86_64")]
mod install;
pub mod scalar;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "x86_64")]
pub mod wide;

#[cfg(all(windows, target_arch = "x86_64", feature = "telemetry"))]
pub use beside::COUNTERS;
#[cfg(target_arch = "x86_64")]
pub use install::{Form, Mode, audit, install, install_table};

/// Seam of the two calls.
pub const SEAM: &str = "policy/occlusion-raster";

/// Samples in a row of a tile: 32 pixels of 4.
pub const ROW: usize = 128;
/// Samples in a tile: 24 rows.
pub const TILE: usize = 24 * ROW;

/// A triangle as the title's set-up leaves it: three edge functions and the
/// depth plane, term by term (`a` the value at the origin, `b` the step a
/// row, `c` the step a pixel, taken negative), and its bounds `d` = least x,
/// greatest x, least y, greatest y.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub c: [f32; 4],
    pub d: [f32; 4],
}

/// Whether this processor can run [`wide`]: it has AVX-512F, the
/// short forms (VL) that zero the high registers at the end, and the system
/// saves the 512-bit registers and the mask registers of a thread (the
/// detection reads the system's own word for that, not the processor's
/// feature bit alone).
pub fn wide_here() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("avx512f") && std::arch::is_x86_feature_detected!("avx512vl");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// Whether this processor can run [`half`]: AVX2 and FMA, and the system
/// saves the 256-bit registers of a thread.
pub fn half_here() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    false
}
