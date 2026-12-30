//! What is measured of the pipelines: first uses, what a program reads, captures,
//! and the benches.

#[cfg(feature = "shader-capture")]
pub mod captured;
#[cfg(feature = "telemetry")]
pub mod first_use;
pub(crate) mod first_used;
#[cfg(any(feature = "telemetry", feature = "diagnostics"))]
// A diagnostics build asks only what a program traces and reads.
#[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
pub(super) mod reads;
#[cfg(feature = "telemetry")]
pub(crate) mod tuned_twin;
#[cfg(test)]
#[path = "tests/pair_census.rs"]
mod pair_census_tests;
#[cfg(test)]
#[path = "tests/pso_create_bench.rs"]
mod pso_create_bench_tests;
