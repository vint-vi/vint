//! Seam `create/pipeline-deferred`: a pipeline no session drew with is created
//! by the first draw that asks for it.
//!
//! The title keeps an entry for every pipeline it asks for, creates it in a job
//! and leaves a draw out while the entry has none. Here
//!
//! - its post of the job marks the entry ([`posted`]);
//! - its create of an entry runs in [`decide`], where the device may answer
//!   "not yet" for a marked one ([`enginehook_d3d12::pipeline::prepare::deferred`]);
//! - its draw setup, at the test that leaves the draw out, runs the title's own
//!   create of a put-off entry first (`hooks::missing`), and the draw is made.
//!
//! A put-off entry is never a reason to leave a draw out. The title waits at the
//! end of its load until every create it posted has ended, and counts on it: it
//! draws the tables its lights are read from once, in the first frame of play,
//! and never looks whether they were drawn. Only an entry whose create the title
//! itself still has under way is left out, as the title does.
//!
//! While the title takes its off-screen portrait it waits, in a loop, until the
//! entry is created. That loop runs the create itself (`hooks::portrait_wait`).
//!
//! [`rows`] holds what is known of each entry. Pipelines are not here: their one
//! owner is the backend's.
//!
//! Cost: every change of pipeline in the draw setup passes a jump, a test and a
//! jump of ours; the rest runs only for an entry without a pipeline.

mod hooks;
mod install;
#[cfg(test)]
mod model_tests;
mod rows;
mod stub;
#[cfg(test)]
mod tests;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::counters;

pub use hooks::{decide, posted};
pub use install::{audit, install, install_table};

/// Seam of the draw setup's two sites.
pub const SEAM: &str = "create/pipeline-deferred";

counters! {
    // Creates the device answered "not yet".
    pub DEFERRED = "pipeline/deferred";
    // Draws left out: the title's own create of their entry had not ended.
    pub MISSING = "pipeline/missing";
    // Draws that made a put-off pipeline, or waited for the draw that did; timed.
    pub WANTED = "pipeline/wanted";
    // Creates the portrait ran, or waited for, on its own thread.
    pub PORTRAIT = "pipeline/portrait-create";
}

const BAD_TABLE: Refusal = Refusal::new("pipeline-deferred-site-table");
const BAD_IMAGE: Refusal = Refusal::new("pipeline-deferred-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("pipeline-deferred-site-row");
const BAD_BYTES: Refusal = Refusal::new("pipeline-deferred-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("pipeline-deferred-patch-failed");
/// A hook ran before the sites' facts were stored.
const NOT_INSTALLED: Refusal = Refusal::new("pipeline-deferred-not-installed");
/// "Not yet" was answered to a create somebody waits for.
const SYNC: Refusal = Refusal::new("pipeline-deferred-sync");
/// The title posted the create of one entry twice.
const TWICE: Refusal = Refusal::new("pipeline-deferred-posted-twice");
/// Draws have asked for an entry for [`rows::NEVER`] milliseconds and the title
/// neither posted nor began its create.
const UNPOSTED: Refusal = Refusal::new("pipeline-missing-unposted");
/// A create ended, and its entry has no pipeline.
const DONE_NULL: Refusal = Refusal::new("pipeline-done-null");
