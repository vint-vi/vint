//! The boot precompile: every console shader the title ships, translated into
//! the stage store before the PSO creates ask for it.
//!
//! A PSO create that misses the stage store emits its console stages on the
//! creating thread (milliseconds to seconds per program). At load the title
//! waits for thousands of those creates behind a black screen. The title's shader
//! containers are all on disk, so the first window translates them before the
//! title starts: [`precompile_stages`] runs the same emit the create runs
//! ([`super::super::stage::stages`]) on the conversion's threads and queues each result for the
//! store's writer. A create that comes later finds the stage on disk (one
//! positional read) and never emits.
//!
//! # What it does not change
//!
//! - The create's answer. The store is keyed by
//!   `stage_key::stage_key` (container bytes plus the
//!   emit inputs outside them). The workers run outside any pixel scope, so
//!   they fill the default form; a create in another form (masked variant,
//!   forced `Z_ORDER`) has another key and emits as before. A container the
//!   title never creates is only a wasted translation, never a wrong stage.
//! - Refusals. A program the translator refuses (`raw-address-memory`,
//!   `unsupported`, ...) is counted under its name in the report and the
//!   marker, and a refusal entry (`stage_refusal`: the name, under the
//!   program's stage key) is stored instead of a stage. A later boot counts
//!   it present-refused without translating; the create that uses the key
//!   refuses by the same name (`STRICT STOP`) at the moment of use, never
//!   with a stage. A shader nobody creates never stops the boot.
//! - The frame path. The run ends before the title starts. Workers run at
//!   the lowest priority (the desktop and the window preempt them) and wait
//!   on the writer's queue (`SetStore::put_wait`). `stages::inflight` holds one
//!   translation per key, whoever asks (`pipeline/stage-inflight-wait`).
//! - The order. Containers are translated biggest first (by the caller's
//!   size hint), so the longest jobs start early instead of forming a tail.
//!
//! # Listed mesh creates
//!
//! A mesh pipeline's final stages are often not default-form translations:
//! the linked pixel and mesh forms (`mesh_memo::linked`) and the masked or
//! forced-`Z_ORDER` pixel forms are keyed by the pair and the form. After a
//! translator change the walk found none of them and skipped the entry, and
//! the title linked and compiled it on its creating thread in play (a frame
//! the engine waits on). So after the containers, the precompile builds the
//! final stages of every mesh create the pre-create list names with its
//! console sources ([`super::precreate::MeshSource`]), from the containers
//! it just listed, through the create's own stage build
//! ([`super::super::stage::translate::prepare_mesh_stages`]). A source whose container is
//! not among them is counted (`pipeline/precompile-mesh-missing`); a pair
//! the build refuses is counted under the create's refusal name, never
//! stored as a stage.
//!
//! # Derived pipelines
//!
//! Last, the masked variant of every listed 1x base is derived
//! ([`derive`]): its stages are built here, where the containers are, and
//! its records are handed to the pre-create walk, which creates and lists
//! those the list lacks. Once per derivation code and translator build
//! (`precreate::derive::MARKER`); on a run the marker skips the forms pass
//! ([`precompile_forms`]) runs it.
//!
//! # Screen effects left out
//!
//! After all that, the programs of the effects the settings leave out are
//! translated without them ([`effects`]).
//!
//! # Watching and cancelling
//!
//! The caller sees each pass's progress and can stop the run ([`Watch`]):
//! what was translated is stored, no marker is written, and the next run
//! continues from there ([`PRECOMPILE_CANCELLED`]).
//!
//! # When it runs
//!
//! Once per translator build and source: the set is `finished` for the caller's
//! stamp (the title image hash and the sources it read) and the rows of single
//! programs ([`super::super::stage::own_rows`]): with another of those the pass runs again and
//! finds all but their programs. A new translator build has a set of its own. A
//! run cut short is not finished, nor is a set that lost a stage; the next boot
//! runs again and skips every stage already stored.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use enginehook_contract::progress::{Busy, Signal, note};
use enginehook_telemetry::{count, counters};

use super::disk;
use super::super::stage::own_rows::{self, ROW_CONTAINER};
use super::precreate::{MeshSource, StageKey};
use super::super::{PixelForm, ShaderStage, stage::stage_key};
use super::super::stage::inflight::{self, Claim};
use super::super::stage::stage_store::{Answer, StageStore};
use super::super::stage::stages;
use super::super::stage::translator::{self, NEEDS_LINK, Stopped};
use enginehook_decompiler::engine::Form as TranslatorForm;
use crate::error::{Error, Result, Step};

counters! {
    pub PRECOMPILE_TRANSLATED = "pipeline/precompile-translated";
    pub PRECOMPILE_PRESENT = "pipeline/precompile-present";
    pub PRECOMPILE_REFUSED = "pipeline/precompile-refused";
    pub PRECOMPILE_PRESENT_REFUSED = "pipeline/precompile-present-refused";
    pub PRECOMPILE_MESH_BUILT = "pipeline/precompile-mesh-built";
    pub PRECOMPILE_MESH_MISSING = "pipeline/precompile-mesh-missing";
    // A listed base's derived pipeline built ([`derive`]).
    pub PRECOMPILE_DERIVED = "pipeline/precompile-derived";
    pub PRECOMPILE_DERIVE_MISSING = "pipeline/precompile-derive-missing";
}

mod derive;
pub(in crate::pipeline) mod effects;
mod forms;
pub(in crate::pipeline) mod missing;
mod watch;
pub use effects::{EffectProgram, effect_programs, find_effect_programs, leave_out_effects, precompile_effects};
pub use forms::FormsReport;
pub use watch::{Pass, Watch};
use watch::Progress;

/// Worker stack: the emitter recurses over the program structure; the
/// offline census translated every title program on stacks this size.
const WORKER_STACK: usize = 256 << 20;

/// The refusal names of the precompile's own steps.
pub const PRECOMPILE_UNPACK: &str = "shader-precompile-unpack";
pub const PRECOMPILE_PANIC: &str = "shader-precompile-panic";
/// The caller stopped the run ([`Watch::cancel`]).
pub const PRECOMPILE_CANCELLED: &str = "shader-precompile-cancelled";

/// What one precompile did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrecompileReport {
    /// Containers the caller listed.
    pub containers: usize,
    /// Distinct translation keys among them.
    pub distinct: usize,
    /// Stages emitted and queued for the store.
    pub translated: usize,
    /// Stages the store already held (an earlier run or a create).
    pub present: usize,
    /// Containers whose refusal the store already held (counted in `refused` too).
    pub present_refused: usize,
    /// Containers refused, by refusal name.
    pub refused: BTreeMap<&'static str, usize>,
    /// Listed mesh creates whose final stages were built ([`super::precreate::MeshSource`]).
    pub meshes: usize,
    /// Listed mesh creates whose console container was not listed.
    pub meshes_missing: usize,
    /// Listed stages built under a non-default pixel form ([`forms`]).
    pub forms: usize,
    /// Listed stages no container makes under any form.
    pub forms_missing: usize,
    /// Derived pipelines handed to the pre-create walk ([`derive`]).
    pub derived: usize,
    /// Listed bases whose derivation missed a container or a stage.
    pub derive_missing: usize,
    /// Worker threads used.
    pub workers: usize,
    /// Wall time, until everything is in a pack and in the index.
    pub elapsed: Duration,
}

/// Worker count: the conversion's threads for our own work
/// ([`enginehook_host::conversion_threads`]). The title does not run yet, and
/// the workers yield to anything else (lowest priority).
pub fn precompile_workers() -> usize {
    use enginehook_host::conversion_threads::{Phase, now};
    now(Phase::Own)
}

/// Whether the store under `root` already holds a complete precompile for
/// `stamp` with this translator build.
pub fn precompiled(root: &Path, stamp: &str) -> Result<bool> {
    Ok(complete(disk::shader_store(root)?, stamp))
}

/// Translates every container `unpack` yields for `items` into the shader
/// store under `root`, on `workers` threads, and writes the marker for
/// `stamp` once all of it is stored.
///
/// `size` is a cheap hint of an item's container size (no unpacking): the
/// biggest items are translated first. `unpack` turns one listed item into
/// its container bytes (the bytes the
/// title hands the PSO create); `None` is counted as
/// [`PRECOMPILE_UNPACK`]. Refusals are counted, never returned: the only
/// errors are the store's (`pipeline-cache-*`) and [`PRECOMPILE_CANCELLED`].
pub fn precompile_stages<T, F, S>(
    root: &Path,
    stamp: &str,
    items: &[T],
    size: S,
    unpack: F,
    workers: usize,
    watch: Watch<'_>,
) -> Result<PrecompileReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    let store = disk::shader_store(root)?;
    let records = super::precreate::listed_records(root);
    let meshes = super::precreate::mesh_sources(&records);
    let listed = super::precreate::form_keys(&records);
    let records = super::super::variant::interface::with_variants(records);
    precompile_with_forms(store, stamp, items, size, unpack, workers, &meshes, &listed, &records, watch)
}

/// How many listed graphics and compute stage keys the shader store under
/// `root` does not hold, plus the listed bases a derivation would look at
/// ([`derive`]): the work [`precompile_forms`] would do. Call after the host
/// settings are set. The list is read only when the last walk met an entry
/// without its stage ([`missing`]) or the derivation is not marked done.
pub fn listed_forms_pending(root: &Path) -> Result<usize> {
    let store = disk::shader_store(root)?;
    if !missing::due(store) && super::precreate::derive::current(store) {
        return Ok(0);
    }
    let records = super::precreate::listed_records(root);
    let forms = forms::pending(store, &super::precreate::form_keys(&records)).len();
    Ok(forms + derive::pending(store, &super::super::variant::interface::with_variants(records)))
}

/// The forms pass and the derivation alone (see [`forms`], [`derive`]), for
/// a run the marker skips: the list grew since the container pass, or the
/// derivation code changed.
pub fn precompile_forms<T, F>(root: &Path, items: &[T], unpack: F, workers: usize, watch: Watch<'_>) -> Result<FormsReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
{
    let store = disk::shader_store(root)?;
    let records = super::precreate::listed_records(root);
    let listed = super::precreate::form_keys(&records);
    let report = forms::run_into(store, &listed, &super::super::variant::interface::with_variants(records), items, &unpack, workers, watch)?;
    missing::checked(store);
    Ok(report)
}

/// [`precompile_stages`] into an open store.
#[cfg(test)]
pub(in crate::pipeline) fn precompile_into<T, F, S>(
    store: &StageStore,
    stamp: &str,
    items: &[T],
    size: S,
    unpack: F,
    workers: usize,
) -> Result<PrecompileReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    precompile_with_meshes(store, stamp, items, size, unpack, workers, &[])
}

/// No cancel.
#[cfg(test)]
static NEVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`precompile_with_forms`] with no listed form, unwatched.
#[cfg(test)]
pub(in crate::pipeline) fn precompile_with_meshes<T, F, S>(
    store: &StageStore,
    stamp: &str,
    items: &[T],
    size: S,
    unpack: F,
    workers: usize,
    meshes: &[MeshSource],
) -> Result<PrecompileReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    precompile_with_forms(store, stamp, items, size, unpack, workers, meshes, &HashSet::new(), &[], Watch { cancel: &NEVER, progress: &|_, _, _| {} })
}

/// [`precompile_into`], then the final stages of the listed mesh creates
/// `meshes` (see the module text).
#[allow(clippy::too_many_arguments)]
pub(in crate::pipeline) fn precompile_with_forms<T, F, S>(
    store: &StageStore,
    stamp: &str,
    items: &[T],
    size: S,
    unpack: F,
    workers: usize,
    meshes: &[MeshSource],
    listed: &HashSet<StageKey>,
    records: &[super::precreate::list::Record],
    watch: Watch<'_>,
) -> Result<PrecompileReport>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    let started = Instant::now();
    let sizes: Vec<usize> = items.iter().map(size).collect();
    let progress = Progress::new(watch);
    progress.begin(Pass::Containers, items.len());
    let order = biggest_first(&sizes, |&n| n);
    let workers = workers.max(1);
    let shared = Shared {
        store,
        order: &order,
        next: AtomicUsize::new(0),
        seen: Mutex::new(HashSet::with_capacity(items.len())),
        tally: Mutex::new(PrecompileReport { containers: items.len(), workers, ..PrecompileReport::default() }),
        progress: &progress,
        wanted: wanted_sources(meshes),
        found: Mutex::new(HashMap::new()),
    };
    shared.on_workers(workers, || shared.work(items, &unpack));
    shared.stored()?;
    // A fault of this build, not of the program: under the name its stage has
    // now an older build may have put another one.
    if shared.tally.lock().unwrap_or_else(PoisonError::into_inner).refused.contains_key(ROW_CONTAINER) {
        return Err(refused(ROW_CONTAINER));
    }
    if !meshes.is_empty() {
        shared.build_meshes(meshes, items, &unpack, workers);
    }
    shared.stored()?;
    let built = forms::pending(store, listed);
    let forms = if built.is_empty() { FormsReport::default() } else { shared.build_forms(built, items, &unpack, workers) };
    shared.stored()?;
    // The derived pipelines read the stored pre-raster stages: after the flush.
    let derived = shared.derive(records, items, &unpack, workers);
    shared.stored()?;
    let mut report = shared.tally.into_inner().unwrap_or_else(PoisonError::into_inner);
    report.forms = forms.built;
    report.forms_missing = forms.missing;
    report.derived = derived.derived;
    report.derive_missing = derived.missing;
    report.elapsed = started.elapsed();
    store.finish(&marker(stamp)).map_err(|_| refused("pipeline-cache-io"))?;
    Ok(report)
}

struct Shared<'s> {
    store: &'s StageStore,
    /// Item indices, biggest container first.
    order: &'s [usize],
    next: AtomicUsize,
    seen: Mutex<HashSet<[u8; 32]>>,
    tally: Mutex<PrecompileReport>,
    progress: &'s Progress<'s>,
    /// The default-form keys the listed mesh creates name.
    wanted: HashSet<StageKey>,
    /// Each wanted key's item (its first container), as the pass finds it.
    found: Mutex<HashMap<StageKey, usize>>,
}

/// Every container key the listed mesh creates `meshes` name.
fn wanted_sources(meshes: &[MeshSource]) -> HashSet<StageKey> {
    meshes.iter().flat_map(|m| std::iter::once(m.mesh).chain(m.pixel)).collect()
}

/// Item indices by descending size hint (stable: equal sizes keep list order).
fn biggest_first<T>(items: &[T], size: impl Fn(&T) -> usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| Reverse(size(&items[i])));
    order
}

enum Outcome {
    PresentRefused(&'static str),
    Duplicate,
    Present,
    Translated,
    Refused(&'static str),
}

impl Shared<'_> {
    /// Ends a pass: everything queued is in a pack and in the index. Refuses
    /// a cancelled run after that, so the next one continues from it.
    fn stored(&self) -> Result<()> {
        self.store.flush().map_err(|_| refused("pipeline-cache-io"))?;
        if self.progress.cancelled() { Err(refused(PRECOMPILE_CANCELLED)) } else { Ok(()) }
    }

    /// Runs `work`, which claims items until none is left, on `workers`
    /// threads with the precompile's stack, as [`as_worker`].
    ///
    /// A translation that panicked may leave its thread's translator state
    /// dirty, so that thread translates nothing more: `work` returns after an
    /// item that left the thread spent ([`super::super::stage::emit_panic::spent`]; the
    /// item's refusal is counted already) and goes on here on a new thread,
    /// with the next item. A panic outside the translator unwinds out of
    /// `work`: counted ([`PRECOMPILE_PANIC`]), and a new thread too. Items are
    /// claimed once, so none is tried again.
    fn on_workers(&self, workers: usize, work: impl Fn() + Sync) {
        let work = || {
            as_worker();
            work();
            super::super::stage::emit_panic::spent()
        };
        std::thread::scope(|scope| {
            for _ in 0..workers.max(1) {
                let work = &work;
                scope.spawn(move || {
                    loop {
                        let worker = std::thread::Builder::new()
                            .name("enginehook-precompile".into())
                            .stack_size(WORKER_STACK)
                            .spawn_scoped(scope, work);
                        match worker.map(|w| w.join()) {
                            Ok(Ok(false)) => return,
                            Ok(Ok(true)) => {}
                            Ok(Err(_)) => self.refuse(PRECOMPILE_PANIC),
                            Err(_) => return,
                        }
                    }
                });
            }
        });
    }

    /// Whether a worker takes another item: not after a cancel, and not on a
    /// thread whose translation panicked ([`Self::on_workers`]). Asked before
    /// every item of every pass and sweep, so it is also the watchdog's
    /// signal that the shader stage moves.
    fn goes_on(&self) -> bool {
        note(Signal::Shader);
        !self.progress.cancelled() && !super::super::stage::emit_panic::spent()
    }

    /// Claims items until none is left or this thread is spent
    /// ([`Self::on_workers`]).
    fn work<T, F>(&self, items: &[T], unpack: &F)
    where
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>>,
    {
        while self.goes_on() {
            let at = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(&index) = self.order.get(at) else { return };
            let Some(item) = items.get(index) else { return };
            let outcome = match unpack(item) {
                Some(container) => self.one(&container, stage_key::stage_key(&container, PixelForm::PLAIN), TranslatorForm::Plain, index),
                None => Outcome::Refused(PRECOMPILE_UNPACK),
            };
            self.progress.settle(Pass::Containers);
            let mut tally = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
            match outcome {
                Outcome::Duplicate => {}
                Outcome::Present => {
                    tally.distinct += 1;
                    tally.present += 1;
                }
                Outcome::PresentRefused(name) => {
                    tally.distinct += 1;
                    tally.present_refused += 1;
                    *tally.refused.entry(name).or_default() += 1;
                }
                Outcome::Translated => {
                    tally.distinct += 1;
                    tally.translated += 1;
                }
                Outcome::Refused(name) => {
                    tally.distinct += 1;
                    *tally.refused.entry(name).or_default() += 1;
                }
            }
        }
    }

    fn refuse(&self, name: &'static str) {
        count!(PRECOMPILE_REFUSED);
        let mut tally = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
        *tally.refused.entry(name).or_default() += 1;
    }

    /// One container in `form`, whose stage key is `key`: the create's own emit
    /// and refusal, then the store.
    fn one(&self, container: &[u8], key: StageKey, form: TranslatorForm<'_>, index: usize) -> Outcome {
        if self.wanted.contains(&key) {
            self.found.lock().unwrap_or_else(PoisonError::into_inner).entry(key).or_insert(index);
        }
        if !self.seen.lock().unwrap_or_else(PoisonError::into_inner).insert(key) {
            return Outcome::Duplicate;
        }
        if let Err(error) = own_rows::proven(container) {
            tracing::error!(name = error.name, why = %error.why, "precompile: a shader has a row of its own and no right line for it");
            return Outcome::Refused(error.name);
        }
        if self.store.holds(&key) {
            if self.store.refuses(&key) {
                if let Some(Answer::Refusal(error)) = self.store.load(&key) {
                    count!(PRECOMPILE_PRESENT_REFUSED);
                    return present(error.name);
                }
                // An unreadable entry is a miss: translated again below.
            } else {
                count!(PRECOMPILE_PRESENT);
                return Outcome::Present;
            }
        }
        // One translation per key: a create translating this key now answers
        // here, and a create arriving meanwhile waits for this one.
        let lead = match inflight::claim(&key) {
            Claim::Done(Ok(_)) => {
                count!(PRECOMPILE_PRESENT);
                return Outcome::Present;
            }
            Claim::Done(Err(error)) => return self.refusal(&key, &error),
            Claim::Lead(lead) => lead,
        };
        if let Some(hit) = stages::stored_stage(Some(self.store), &key) {
            // A create finished this key between the probe and the claim.
            lead.finish(&Ok(hit));
            count!(PRECOMPILE_PRESENT);
            return Outcome::Present;
        }
        let busy = Busy::enter();
        let answer = super::super::stage::emit_panic::scope("precompile", &key, container.len(), || translator::translate(container, form));
        drop(busy);
        let stage = match answer {
            Ok(stage) => stage,
            Err(error) => {
                let outcome = self.refusal(&key, &error);
                lead.finish(&Err(error));
                return outcome;
            }
        };
        let queued = self.store.keep_wait(&key, &stage);
        // The stage is real whether or not the store took it: a create
        // waiting on this key gets it.
        lead.finish(&Ok(stage));
        match queued {
            Ok(()) => {
                count!(PRECOMPILE_TRANSLATED);
                Outcome::Translated
            }
            // The disk takes nothing: the stage is emitted again at its create;
            // the flush at the end names the failure.
            Err(_) => Outcome::Refused("pipeline-cache-io"),
        }
    }

    /// Counts a refusal and (for the translator's own answers) stores it under
    /// the key, so the next boot does not translate the program again. The
    /// answer may be another caller's (a create holding the key's claim), so
    /// whether it is stored is decided by the error itself ([`persistent`]).
    fn refusal(&self, key: &[u8; 32], error: &Stopped) -> Outcome {
        if persistent(error) {
            self.store.refuse(key, error);
        }
        if error.name == NEEDS_LINK {
            return Outcome::Translated;
        }
        count!(PRECOMPILE_REFUSED);
        tracing::info!(shader_key = %hex(key), name = error.name, why = %error.why, "precompile: a shader is not translated");
        Outcome::Refused(error.name)
    }
}

impl Shared<'_> {
    /// Builds the final stages of each listed mesh create on `workers`
    /// threads.
    fn build_meshes<T, F>(&self, meshes: &[MeshSource], items: &[T], unpack: &F, workers: usize)
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        let found = std::mem::take(&mut *self.found.lock().unwrap_or_else(PoisonError::into_inner));
        let next = AtomicUsize::new(0);
        self.progress.begin(Pass::Meshes, meshes.len());
        self.on_workers(workers, || {
            while self.goes_on() {
                let Some(mesh) = meshes.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                let outcome = build_mesh(mesh, &found, items, unpack);
                self.progress.settle(Pass::Meshes);
                let mut tally = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
                match outcome {
                    MeshOutcome::Built => {
                        count!(PRECOMPILE_MESH_BUILT);
                        tally.meshes += 1;
                    }
                    MeshOutcome::Missing => {
                        count!(PRECOMPILE_MESH_MISSING);
                        tally.meshes_missing += 1;
                    }
                    MeshOutcome::Refused(name) => {
                        count!(PRECOMPILE_REFUSED);
                        *tally.refused.entry(name).or_default() += 1;
                    }
                }
            }
        });
    }
}

/// What one listed mesh create's build did.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum MeshOutcome {
    Built,
    /// A source container was not among the listed ones.
    Missing,
    /// The create's own refusal for the pair.
    Refused(&'static str),
}

/// Builds `mesh`'s final stages from its containers (`found` names the item
/// of each listed key).
pub(in crate::pipeline) fn build_mesh<T, F>(mesh: &MeshSource, found: &HashMap<StageKey, usize>, items: &[T], unpack: &F) -> MeshOutcome
where
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>>,
{
    let container = |key: &StageKey| found.get(key).and_then(|&at| items.get(at)).and_then(unpack);
    let Some(ms) = container(&mesh.mesh) else { return MeshOutcome::Missing };
    let ps = match &mesh.pixel {
        Some(key) => match container(key) {
            Some(ps) => Some(ps),
            None => return MeshOutcome::Missing,
        },
        None => None,
    };
    match super::super::stage::translate::prepare_mesh_stages(&ms, ps.as_deref(), mesh.pixel_form()) {
        Ok(_) => MeshOutcome::Built,
        Err(Error::Unsupported { shape, .. }) => MeshOutcome::Refused(shape),
        Err(_) => MeshOutcome::Refused("mesh-precompile-failed"),
    }
}

/// Whether a refusal is the program's own and may be stored under its key.
/// A full slot table of the programs' samplers is this process's, not the
/// program's: stored, it would refuse the
/// program on every later boot of this translator build. A panic is a defect
/// of the translator, reported again by each run until it is fixed.
pub(in crate::pipeline) fn persistent(error: &Stopped) -> bool {
    !super::super::stage::emit_panic::is_panic(error) && error.name != crate::descriptor::immediate::slots::IMMEDIATE_SAMPLERS_FULL
}

/// What a stored refusal counts as: a mesh that only stands linked is done, its
/// linked form is another key's ([`Shared::build_meshes`]).
fn present(name: &'static str) -> Outcome {
    if name == NEEDS_LINK { Outcome::Present } else { Outcome::PresentRefused(name) }
}

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

fn refused(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape }
}

/// Makes the calling thread a precompile worker: lowest priority, and no place of
/// the scheduler's (which keeps processors free for the title; the title is not
/// running).
fn as_worker() {
    super::scheduler::sized_apart();
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
    // SAFETY: the pseudo handle names this thread; a failure leaves the
    // normal priority, which only affects scheduling.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

/// Whether a whole run for `stamp`, under the rows of this build, is stored.
pub(in crate::pipeline) fn complete(store: &StageStore, stamp: &str) -> bool {
    store.finished(&marker(stamp))
}

/// What a whole run covers: the caller's stamp and the rows.
// VINT, 2026-12-30. Share the exact marker with read-only inspection.
pub(super) fn marker(stamp: &str) -> String {
    format!("{stamp}\nrows = {}", own_rows::id())
}

#[cfg(test)]
#[path = "tests/precompile.rs"]
mod tests;
