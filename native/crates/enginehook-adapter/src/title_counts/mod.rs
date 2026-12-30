//! Measuring build only: numbers the title keeps about its own fixed budgets,
//! and what it says when it asks for a large resource.
//!
//! - **Phases** ([`asked`]): the first and last phase of the frame the title
//!   declares for a picture or buffer, for `mem-targets.tsv`. A stub at the
//!   start of its creates stores the argument by thread; the create below reads
//!   it back while that function is still on the stack.
//! - **Budgets** ([`budgets`]): skinned people, moving objects, hair and the
//!   area of the ray tracing scene, read where the title is about to empty its
//!   counters: the final values of a frame (`title-budgets.tsv`).
//! - **People's texture sets** ([`sets`]): which sets did not fit the title's
//!   budget at the resolution it wanted (`reload-trace.bin`).
//! - **Geometry the CPU reads** ([`geometry_reads`]): how often the title opens
//!   a streamed vertex buffer, by caller, and how many bytes that is.
//!
//! The hooks pass the title's arguments and results on and write nothing it reads.

use enginehook_d3d12::machine::memory::target_log::{Asked, CALLERS};
use enginehook_seam::stack::title_chain_here;

#[cfg(feature = "telemetry")]
pub mod budgets;
#[cfg(feature = "telemetry")]
pub mod geometry_reads;
#[cfg(feature = "telemetry")]
mod install;
#[cfg(feature = "telemetry")]
mod phases;
#[cfg(feature = "telemetry")]
mod sets;
#[cfg(all(test, feature = "telemetry"))]
mod tests;

#[cfg(feature = "telemetry")]
pub use install::{audit, install, install_table};
#[cfg(feature = "telemetry")]
pub use sets::budget as sets_budget;

/// Seam of the counts.
pub const SEAM: &str = "measure/title-counts";

/// What the title said about the create on this thread's stack. Runs once for
/// each large resource, and only in the measuring build.
#[cold]
pub fn asked() -> Asked {
    #[cfg(feature = "telemetry")]
    let phases = phases::declared();
    #[cfg(not(feature = "telemetry"))]
    let phases = None;
    Asked { callers: title_chain_here(CALLERS), phases }
}
