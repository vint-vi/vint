//! The listed pixel forms: the stages a graphics create keyed under a pixel
//! form other than the default one.
//!
//! The container pass stores each container in its default form. A graphics
//! create whose pixel shader object forces Z order, or whose masked variant
//! was drawn, keys its pixel stage under that form
//! ([`stage_key::source_key`]: the container, the mask flag and its early test, the force
//! flag and the mask's position row), so the pre-create list names a key the container
//! pass never made. After a translator change the store is empty, the list
//! is not, and the walk skipped those entries
//! (`precreate-stage-not-stored`) until the title created them in play.
//!
//! After the container pass (and on a run the marker skips, when the last
//! walk met an entry without its stage: [`super::missing`]) every listed
//! graphics or compute stage key the store does not hold is looked for among
//! the containers under each form a create can take: force Z order, mask
//! without a row, mask at each of the 32 rows, tested late or early. A container whose key under
//! one of them is a pending key is translated in that form through the
//! container pass's own step ([`Shared::one`]), so a refusal is stored the
//! same way. A key no container makes is counted, not guessed.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// The pixel stage tested by its own order ([`PixelForm::force_z_order`]).
pub(super) const FORCED: PixelForm = PixelForm { force_z_order: true, ..PixelForm::PLAIN };

/// The masked pixel stage at the position's row, with or without its early
/// test.
pub(super) const fn masked(mask_row: Option<u32>, mask_early: bool) -> PixelForm {
    PixelForm { quad_mask: true, mask_early, mask_row, ..PixelForm::PLAIN }
}

/// The listed keys `store` does not hold.
pub(super) fn pending(store: &StageStore, listed: &HashSet<StageKey>) -> HashSet<StageKey> {
    listed.iter().filter(|key| !store.holds(key)).copied().collect()
}

/// What the pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormsReport {
    /// Stages translated (or refusals stored) under a listed form.
    pub built: usize,
    /// Listed keys no container makes under any form.
    pub missing: usize,
    /// Derived pipelines handed to the pre-create walk ([`super::derive`]).
    pub derived: usize,
    /// Listed bases whose derivation missed a container or a stage.
    pub derive_missing: usize,
}

impl Shared<'_> {
    /// Builds the stages of `pending` from `items`, form by form.
    pub(super) fn build_forms<T, F>(&self, pending: HashSet<StageKey>, items: &[T], unpack: &F, workers: usize) -> FormsReport
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        let mut built = 0;
        self.progress.begin(Pass::Forms, pending.len());
        let rows = [false, true].into_iter().flat_map(|early| (0..stage_key::ROWS).map(move |row| masked(Some(row), early)));
        // By source identity: the sweeps then make no stage key, and none is
        // booked, for a form a container is not listed in.
        let mut by_source: HashSet<[u8; 32]> = pending.iter().filter_map(stage_key::source_of).collect();
        let unsourced = pending.len() - by_source.len();
        let forms = [FORCED, masked(None, false)].into_iter().chain(rows);
        for form in forms {
            if by_source.is_empty() || self.progress.cancelled() {
                break;
            }
            let wanted = Mutex::new(std::mem::take(&mut by_source));
            built += self.sweep(form, &wanted, items, unpack, workers);
            by_source = wanted.into_inner().unwrap_or_else(PoisonError::into_inner);
        }
        FormsReport { built, missing: unsourced + by_source.len(), ..FormsReport::default() }
    }

    /// One sweep of every item under `form`: the items whose source key is wanted
    /// are translated and leave `wanted`.
    fn sweep<T, F>(&self, form: PixelForm, wanted: &Mutex<HashSet<[u8; 32]>>, items: &[T], unpack: &F, workers: usize) -> usize
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        let next = AtomicUsize::new(0);
        let built = AtomicUsize::new(0);
        self.on_workers(workers, || {
            while self.goes_on() {
                let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                let Some(container) = unpack(item) else { continue };
                let source = stage_key::source_key(&container, form);
                if wanted.lock().unwrap_or_else(PoisonError::into_inner).remove(&source) {
                    self.one(&container, stage_key::host_key(&source), translator::form(ShaderStage::Pixel, form), usize::MAX);
                    built.fetch_add(1, Ordering::Relaxed);
                    self.progress.settle(Pass::Forms);
                }
            }
        });
        built.into_inner()
    }
}

/// A [`Shared`] for a forms pass alone (no container pass ran).
pub(super) fn shared<'s>(store: &'s StageStore, progress: &'s Progress<'s>) -> Shared<'s> {
    Shared {
        store,
        order: &[],
        next: AtomicUsize::new(0),
        seen: Mutex::new(HashSet::new()),
        tally: Mutex::new(PrecompileReport::default()),
        progress,
        wanted: HashSet::new(),
        found: Mutex::new(HashMap::new()),
    }
}

/// The forms pass on its own, into `store`: the stages of `listed` the store
/// does not hold, built from `items`; then the derivation of the bases among
/// `records` ([`super::derive`]). Flushes the store.
pub(super) fn run_into<T, F>(
    store: &StageStore,
    listed: &HashSet<StageKey>,
    records: &[crate::pipeline::prepare::precreate::list::Record],
    items: &[T],
    unpack: &F,
    workers: usize,
    watch: Watch<'_>,
) -> Result<FormsReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
{
    store.flush().map_err(|_| refused("pipeline-cache-io"))?;
    let missing = pending(store, listed);
    let progress = Progress::new(watch);
    let shared = shared(store, &progress);
    let mut report = if missing.is_empty() { FormsReport::default() } else { shared.build_forms(missing, items, unpack, workers) };
    shared.stored()?;
    let derived = shared.derive(records, items, unpack, workers);
    shared.stored()?;
    report.derived = derived.derived;
    report.derive_missing = derived.missing;
    Ok(report)
}
