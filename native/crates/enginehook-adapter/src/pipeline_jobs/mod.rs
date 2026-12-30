//! Seam `policy/pipeline-jobs`: in play a pipeline create never holds a frame;
//! the pipeline comes when it is ready.
//!
//! The title creates its pipelines in jobs of its queue 1, and once a frame
//! lets queue 0's workers, the frame's, take queue 1's jobs too. A create may
//! compile for a second, and a queue-0 worker that runs one counts as free:
//! the frame's next job then waits behind the compile with seven workers
//! asleep. Here a create asked for in play goes to threads of our own
//! ([`threads`]) and never into a queue of the title, in a record that is
//! never waited for ([`records`]). While the title loads its own way holds:
//! thousands of creates, and no frame to protect.

mod install;
mod records;
#[cfg(test)]
mod tests;
mod threads;

use enginehook_telemetry::counters;

pub use install::{audit, install, install_table};

/// Seam of the create's record, post and end.
pub const SEAM: &str = "policy/pipeline-jobs";

counters! {
    // Creates run on our threads; units: those that wait with it for one.
    pub POSTED = "pipeline-jobs/own-thread";
    // Creates in play for which the title would have waited for a record.
    pub NO_WAIT = "pipeline-jobs/record-waits-spared";
}
