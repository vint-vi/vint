//! `enginehook prewarm`'s side of the pre-create walk ([`super::precreate`]):
//! waiting for it, the extra lists, and the stages a limited one reads.
//!
//! The process that plays never walks ([`super::super::install_disk_cache`]). It
//! starts `enginehook prewarm` when the pipelines are not prepared
//! ([`super::preparation`]) and finds them in the driver's own cache.

use std::collections::HashSet;
use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

use super::compile_progress;
use super::precreate::{self, Report};
use crate::error::{Error, Result, Step};

/// The walk thread ended without a report (it panicked).
pub const PREWARM_WALK_PANIC: &str = "pipeline-prewarm-walk-panic";

/// The device was lost during the walk: the preparation is not finished.
pub const PREWARM_DEVICE_LOST: &str = "pipeline-prewarm-device-lost";

/// How often a wait reports its progress.
const TICK: Duration = Duration::from_millis(50);

/// The pre-create walk [`super::super::walk_listed`] started, if there is a list.
#[must_use = "wait for the walk"]
pub struct PipelineWalk(Option<JoinHandle<Report>>);

impl PipelineWalk {
    pub(in crate::pipeline) fn new(walk: Option<JoinHandle<Report>>) -> Self {
        Self(walk)
    }

    /// Waits for the walk's end and calls `each(settled, listed)` meanwhile.
    /// `None`: none ran, because the list could not be opened (logged).
    /// Refusals at [`Step::Pipeline`]: [`PREWARM_WALK_PANIC`],
    /// [`PREWARM_DEVICE_LOST`].
    pub fn wait(self, each: &dyn Fn(u64, u64)) -> Result<Option<Report>> {
        let Some(walk) = self.0 else { return Ok(None) };
        while !walk.is_finished() {
            let now = compile_progress::snapshot();
            each(now.queued_done, now.queued);
            std::thread::sleep(TICK);
        }
        let refused = |shape| Error::Unsupported { step: Step::Pipeline, shape };
        let report = walk.join().map_err(|_| refused(PREWARM_WALK_PANIC))?;
        if report.lost { Err(refused(PREWARM_DEVICE_LOST)) } else { Ok(Some(report)) }
    }
}

/// `enginehook prewarm`: merges the list the release brings (`shipped`,
/// [`super::precreate::shipped`]) and the extra pre-create lists beside the main
/// one under `root` ([`super::precreate::merge`]), before the shader stage,
/// which then looks for the stages and derives the variants of what the
/// merge added. Call after [`super::super::set_host_device`]. A merge that fails is
/// logged: the main list is unchanged.
pub fn merge_extra_lists(root: &Path, shipped: Option<&precreate::shipped::ShippedList>) -> Result<()> {
    match super::disk::merge_extra_lists(root, shipped) {
        Ok(m) if m.extras > 0 || m.added > 0 => {
            tracing::info!(
                extras = m.extras,
                refused = m.refused,
                added = m.added,
                total = m.total,
                "pipeline: extra pre-create lists merged"
            );
            if m.added > 0 {
                let store = super::disk::shader_store(root)?;
                precreate::derive::unmark(store);
                super::precompile::missing::request(store, m.added);
            }
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%error, "pipeline: extra pre-create lists not merged"),
    }
    Ok(())
}

/// The default-form stage keys the walk of the first `limit` listed entries
/// reads (`None`: every entry), for a precompile limited to them. Call after
/// [`super::super::set_host_device`] (the keys' host facts).
pub fn prewarm_stage_keys(root: &Path, limit: Option<usize>) -> HashSet<[u8; 32]> {
    precreate::listed_stage_keys(root, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_ends_with_the_walk_and_answers_its_report() {
        assert_eq!(PipelineWalk::new(None).wait(&|_, _| ()).unwrap(), None);
        let walk = std::thread::spawn(|| Report { listed: 3, ..Default::default() });
        assert_eq!(PipelineWalk::new(Some(walk)).wait(&|_, _| ()).unwrap().map(|r| r.listed), Some(3));
        let walk = std::thread::spawn(|| -> Report { panic!("a walk that panics") });
        let ended = PipelineWalk::new(Some(walk)).wait(&|_, _| ());
        assert!(matches!(ended, Err(Error::Unsupported { shape: PREWARM_WALK_PANIC, .. })));
        let walk = std::thread::spawn(|| Report { lost: true, ..Default::default() });
        let ended = PipelineWalk::new(Some(walk)).wait(&|_, _| ());
        assert!(matches!(ended, Err(Error::Unsupported { shape: PREWARM_DEVICE_LOST, .. })));
    }
}
