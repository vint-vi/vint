//! PSO pre-create: every pipeline a run created, compiled ahead of the title
//! when the driver may lack it (another shader set, another driver).
//!
//! This is the PC title's PSO cache (Unreal's "PSO cache"): the first run
//! records what it created; the preparation before a later run (`enginehook
//! prewarm`, a process of its own that ends: [`super::preparation`]) has the
//! driver make the recorded pipelines, which leaves their code in the driver's
//! own cache, so the title's own create is a short call instead of a compile on
//! the creating thread. The process that plays records and never walks.
//!
//! # Record
//!
//! Every driver create of [`super::super::make::create`] (graphics, compute and the
//! stream creates: depth bounds and mesh; the masked variant included)
//! sends one [`list::Record`] to a background
//! writer: the driver key, the root signature's blob key, the stage-store
//! key of each shader slot, and the whole description minus bytecode. Root
//! signatures send their blob once, at [`super::super::RootSignature::create`]. The
//! thread hands them to `recipes.log` of the pipeline store ([`stored`], [`list`])
//! and drops a record whose recipe (every field but the key) or root key it already
//! holds. The create pays one channel send, once per pipeline and process
//! (a repeated create is answered by [`super::super::make::book`] before it records).
//!
//! The list outlives a translator change and a change of host: the file
//! keeps each stage key's source identity (`stage_key::source_key`: the console
//! container and the pixel scopes, without the host settings), and the
//! reader makes the current host's stage keys from it (`stage_key::host_key`,
//! [`list::host`]), so AGS on or off, or another adapter, names the
//! stages this host stores. After a translator update the pipelines are made
//! from it once the precompile ([`super::precompile`]) has stored the stages
//! again; the walk keys each entry by the description it rebuilds, so a
//! key recorded under the old translator is never compared.
//!
//! A create whose stages are not all in the stage store (a host-DXIL stage
//! the plan carried, the derived create) is not recorded:
//! `pipeline/precreate-unrecorded`. A mesh create records the keys of its
//! final stages: the linked forms ([`super::super::stage::mesh_memo`]) when it links.
//!
//! # Pre-create
//!
//! [`start`] runs in the preparation only. One
//! lowest-priority thread reads the list, creates each recorded root signature,
//! then the conversion's threads walk the entries: load each stage from the
//! stage store (never emit), rebuild the description and have the driver make
//! it, each description once (`pipeline/precreate-present` counts the others).
//! Nothing it makes is kept: the pipelines and
//! what the driver made for them go with the process. The precompile ended
//! before the walk starts, so every stage it can make is stored.
//!
//! - An entry whose stage or root is missing, or whose rebuild the
//!   driver refuses, is skipped: `pipeline/precreate-skipped`. The title's create
//!   of that pipeline then compiles as it always does; the list only decides
//!   when a compile happens, never what the title receives. The number of
//!   missing stages is noted for the next boot's precompile
//!   ([`super::precompile::missing`]).
//! - A masked (partial-mask) entry is created in the same walk as its base:
//!   its pixel key is the masked form, recorded when the base create built
//!   the variant. A masked entry without a pixel key is a depth-only pass's
//!   variant: the walk rebuilds the host depth pixel from the listed vertex
//!   (or geometry) stage (`precreate-depth-pixel-row` when it names no row).
//! - The masked variant of every listed 1x base is derived by the boot
//!   precompile ([`derive`]) once per derivation code and translator build;
//!   after its own entries the walk creates the
//!   derived records the list lacks like any entry and lists them, so a
//!   variant a code change added is compiled here, not on the title's
//!   creates. A mesh entry with no pixel key and a masked source without a
//!   pixel container is a depth-only pass's variant: the walk rebuilds the
//!   host depth pixel (row 0).
//! - The costliest entries come first ([`order`]). The walk leaves out the
//!   limited variants no draw ever asked for: each is made when a draw asks
//!   ([`super::super::variant::variants`]).

pub(in crate::pipeline) mod attempts;
pub(in crate::pipeline) mod derive;
mod flavour;
pub(in crate::pipeline) mod known;
mod limit_roots;
pub(in crate::pipeline) mod list;
pub(in crate::pipeline) mod merge;
pub(in crate::pipeline) mod order;
mod outlived;
mod record;
pub(in crate::pipeline) mod refused;
mod report;
pub(in crate::pipeline) mod shipped;
pub(in crate::pipeline) mod stored;
mod stream;
pub(in crate::pipeline) mod unmade;

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_cache::pipeline_logs::{Answer, Opened, RECIPES_FILE, Writer};
use enginehook_host::conversion_threads;
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CACHED_PIPELINE_STATE, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC, D3D12_SHADER_BYTECODE, D3D12_STREAM_OUTPUT_DESC,
    ID3D12Device, ID3D12PipelineState,
};
use windows::core::PCSTR;

use super::compiling::{Compile, Form, Shape, Stages};
use super::marks::Mark;
use super::super::make::driver_key::{self, DriverKey};
use super::super::stage::stage_store::StageStore;
use super::super::stage::stages;
use super::super::{RootSignature, RootSignaturePlan, ShaderStage};
use crate::error::{Error, Step, hr};
pub(in crate::pipeline) use flavour::Roots;
pub use report::*;
pub(in crate::pipeline) use list::{MeshSource, StageKey};
use known::{Ask, Known};
use attempts::{Attempts, suspects_apart};
use list::{Compute, Element, Graphics, Record};
use refused::Left;
use unmade::{Ended, Kind};
#[cfg(test)]
pub(in crate::pipeline) use record::{Taken, UNRECORDED_STAGE, compute_record, graphics_fields, graphics_record, mesh_fields, mesh_record, send_to, take};
pub(in crate::pipeline) use record::{Listing, MeshPixel, Recorder, record_root};
#[cfg(test)]
pub(in crate::pipeline) use record::Seen;
use record::RECORDER;

counters! {
    pub PRECREATE_LISTED = "pipeline/precreate-listed";
    pub PRECREATE_CREATED = "pipeline/precreate-created";
    pub PRECREATE_SKIPPED = "pipeline/precreate-skipped";
    // Entries whose description another one of the walk had.
    pub PRECREATE_PRESENT = "pipeline/precreate-present";
    // Entries the driver has from an earlier walk ([`known`]): not asked for.
    pub PRECREATE_KNOWN = "pipeline/precreate-known";
    // Limited variants no draw asked for: not made ([`super::super::variant::variants`]).
    pub PRECREATE_UNASKED = "pipeline/precreate-unasked";
}

/// The stage-store keys of a graphics create's shader slots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct GraphicsKeys {
    pub(in crate::pipeline) vs: Option<StageKey>,
    pub(in crate::pipeline) ps: Option<StageKey>,
    pub(in crate::pipeline) gs: Option<StageKey>,
    /// The geometry slot holds the host rect-list stage (built, not stored).
    pub(in crate::pipeline) rect_list: bool,
    /// The masked variant: `ps` is the masked pixel form.
    pub(in crate::pipeline) masked: bool,
    /// Its pixel keeps the early test (`PixelForm::mask_early`).
    pub(in crate::pipeline) mask_early: bool,
    /// The masked variant of a depth-only pass: the pixel slot holds the
    /// host depth pixel (built, not stored), listed as a masked record with
    /// no pixel key.
    pub(in crate::pipeline) depth_pixel: bool,
    /// Created as a stream with the depth-bounds test ([`super::super::make::bounds`]).
    pub(in crate::pipeline) bounds: bool,
}


/// The list's own identity: its stage keys and fields, not the translator
/// build (see the module text).
pub(in crate::pipeline) const LIST_IDENTITY: &str = "translation-keyed/1";
/// The folder of an earlier version's list under the cache root.
pub(in crate::pipeline) const LIST_KIND: &str = "pso-list";

/// `enginehook prewarm`: adds the records of the list a release brings
/// ([`shipped`]) and of the `*.pso-list` files under the cache `root` to the list
/// ([`merge`]), before the walk reads it.
pub(in crate::pipeline) fn merge_extra_lists(root: &Path, shipped: Option<&shipped::ShippedList>) -> std::io::Result<merge::Merged> {
    stored::merge_extras(root, shipped)
}

/// Takes the list from the pipeline logs just `opened` under the cache `root`, for
/// this process's creates to add to, and opens the variant store that reads it.
/// Called once by [`super::disk`]. `finished`: what the last walk was refused, when
/// one finished for this process; `prepares`: this process walks. Answers what is
/// listed.
pub(in crate::pipeline) fn open_list(
    device: &ID3D12Device,
    finished: Option<&refused::Refused>,
    prepares: bool,
    root: &Path,
    writer: &'static Writer,
    opened: &mut Opened,
) -> Option<Vec<Record>> {
    let folder = super::super::stage::stage_store::folder(root);
    let list = stored::open(root, &folder, writer, opened);
    // Before the recorder, whose thread tells it what is listed.
    let late = super::used_before::take_over(root, writer, opened, &list);
    let mut recipes = super::super::variant::variants::recipes_used(&opened.used);
    if !prepares && !late.is_empty() {
        // No walk made these: the next start's does.
        recipes.retain(|recipe| !late.contains(recipe));
        super::disk::not_prepared();
    }
    let used = super::super::variant::variants::used_before(&recipes, &list);
    if !prepares {
        super::used_first::plan(&opened.used, &opened.recipes, &list);
    }
    let walk = super::disk::walk_tag();
    let made = |record| opened.prepared.made(record, walk);
    if let Err(error) = super::super::variant::variants::install(device, stages_store(), finished, &folder.join(RECIPES_FILE), &list, used, made) {
        tracing::warn!(%error, "pipeline: variant store unavailable; every variant is built beside its base");
    }
    match Recorder::start(record::seen(&list), |id, bytes| stored::keep(writer, id, bytes), super::sessions::variant_drawn) {
        Ok(recorder) => RECORDER.set(recorder).ok()?,
        Err(error) => tracing::warn!(%error, "pipeline: the list's thread was not started; this run's pipelines are not listed"),
    }
    Some(list.records)
}

/// Lists what the boot precompile derived, unmade, in a process that does not
/// walk: the next preparation makes them.
pub(in crate::pipeline) fn list_derived(listed: Vec<Record>) {
    let spawned = std::thread::Builder::new().name("enginehook-pso-derived".into()).spawn(move || {
        walk_priority();
        if let Some(derived) = derive::take() {
            for record in fresh_derived(&listed, derived.records) {
                record::record_derived(record);
            }
            mark_derived(derived.complete);
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "pipeline: derived-record thread not started");
    }
}

/// Starts the walk that pre-creates the `listed` records on `device`, on a
/// thread of its own ([`super::prewarm::PipelineWalk`] waits
/// for it). `limit` walks only the first entries in walk order (`enginehook
/// prewarm --limit`); a limited walk is not marked finished. A finished one
/// leaves `mark` ([`super::marks`]). `known`: what the driver has already; one that
/// ends adds what it had made to it, through the logs of `writer`. A driver cache
/// that is not worth keeping ([`outlived`]) is left for a new generation, and nothing
/// is walked.
pub(in crate::pipeline) fn start(
    device: &ID3D12Device,
    mark: &'static Mark,
    listed: Vec<Record>,
    limit: Option<usize>,
    known: Known,
    writer: &'static Writer,
) -> std::io::Result<std::thread::JoinHandle<Report>> {
    let refused = refused::Refused::open(mark.path(), mark.tag());
    let device = device.clone();
    super::compile_stack::sized(std::thread::Builder::new().name("enginehook-pso-precreate".into())).spawn(move || {
        walk_priority();
        let begun = std::time::Instant::now();
        tracing::info!("pipeline: pre-create starts");
        let kind = kind_of(mark, limit, known.unlinked());
        if kind == Kind::Whole {
            // Until this walk ends too: one that is stopped in the middle (it
            // may be here for stages made since the last one) goes on at the
            // next launch.
            if let Err(error) = mark.begin() {
                tracing::warn!(%error, "pipeline: mark of the last preparation not removed");
            }
        }
        // Look before filtering. Masked entries and a limited pass are not
        // evidence that a first installation had no recipes.
        let no_recipes = roots_only(&listed);
        let records = kind.of(limited(super::super::variant::interface::without_masked(listed), limit));
        // The generation is in the application's name, which AGS alone gives.
        if kind == Kind::Whole
            && crate::gpu_build::AGS
            && let Some(dir) = mark.path().parent()
            && outlived::outlived(&device, stages_store(), &records, |r| Left::of(r, &refused).is_some(), known.prepared())
        {
            match super::epoch::begin(dir, Some(super::epoch::Fresh::Outlived)) {
                Ok(_) => return Report { new_driver_cache: true, ..Report::default() },
                Err(error) => tracing::warn!(%error, "pipeline: no new driver cache generation, the old one goes on"),
            }
        }
        let mut complete = None;
        let derived = || {
            let derived = derive::take()?;
            complete = Some(derived.complete);
            Some(derived.records)
        };
        let attempts = Attempts::begin(mark.path())
            .inspect_err(|error| tracing::warn!(%error, "pipeline: the pipelines in the making are not written down; a crash of the driver names none"))
            .ok();
        let report = walk_with(&device, stages_store(), &records, &|r| Left::of(r, &refused), attempts.as_ref(), &known, derived);
        if let Some(attempts) = attempts {
            attempts.done();
        }
        tracing::info!(
            ms = begun.elapsed().as_millis() as u64,
            listed = report.listed,
            created = report.created,
            present = report.present,
            known = report.known,
            unasked = report.unasked,
            refused_before = report.refused_before,
            unmade = report.unmade.len(),
            skipped = report.skipped,
            skipped_by = ?report.skipped_by,
            derived = report.derived,
            "pipeline: pre-create done"
        );
        if report.lost {
            // Nothing says how much was made.
            tracing::error!(refusal = super::prewarm::PREWARM_DEVICE_LOST, "pipeline: the device was lost during the pre-create; the next launch does it again");
            return report;
        }
        if known.cold() {
            tracing::warn!(reason = "pipeline-driver-cold", "pipeline: the driver no longer had what earlier walks made; everything was asked for again");
        }
        known.keep(writer);
        refused.add(&report.refused);
        if let Some(complete) = complete {
            mark_derived(complete && limit.is_none());
        }
        if kind == Kind::Whole {
            note_missing(&report);
        }
        match finish_walk(mark, &kind, no_recipes, &report) {
            Ok(Some(left)) if left > 0 => {
                tracing::warn!(pipelines = left, "pipeline: the driver had no room for these, asked twice; the next launch asks for them again");
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "pipeline: the finished preparation not written down; the next launch prepares again"),
        }
        report
    })
}

fn roots_only(records: &[Record]) -> bool {
    records.iter().all(|record| matches!(record, Record::Root(_)))
}

fn finish_walk(mark: &Mark, kind: &Kind, no_recipes: bool, report: &Report) -> std::io::Result<Option<usize>> {
    let ended = Ended { lost: report.lost, unmade: &report.unmade };
    unmade::end(mark.path(), kind, &ended, || {
        if no_recipes && report.listed == 0 && report.derived == 0 && report.unmade.is_empty() {
            mark.finish_empty()?;
            tracing::info!("pipeline: no pipeline recipes yet. Play records them for future preparation.");
            Ok(())
        } else {
            mark.finish()
        }
    })
}

#[cfg(test)]
#[path = "precreate/finish_tests.rs"]
mod finish_tests;

/// What the walk goes over: just the pipelines the last one could not make, when
/// the rest is prepared.
fn kind_of(mark: &Mark, limit: Option<usize>, unlinked: bool) -> Kind {
    if limit.is_some() {
        return Kind::Limited;
    }
    if unlinked {
        // Nothing says which records are made: every one is rebuilt for its key.
        return Kind::Whole;
    }
    // Stages made since the last walk are of any entry.
    let stages_made = stages_store().is_none_or(super::precompile::missing::noted);
    match unmade::due(mark.path()) {
        Some(rest) if mark.finished() && !stages_made => Kind::Rest(rest),
        _ => Kind::Whole,
    }
}

/// Whether the device is lost: every later create fails, and says nothing about
/// its pipeline.
fn lost(device: &ID3D12Device) -> bool {
    // SAFETY: a live device; the call only answers its state.
    unsafe { device.GetDeviceRemovedReason() }.is_err()
}

/// The derived records whose recipe `listed` lacks, each once.
pub(in crate::pipeline) fn fresh_derived(listed: &[Record], derived: Vec<Record>) -> Vec<Record> {
    let mut seen: HashSet<list::Id> = listed.iter().map(Record::id).collect();
    derived.into_iter().filter(|record| seen.insert(record.id())).collect()
}

/// Leaves the number of entries whose stage the store lacks for the next
/// boot's precompile ([`super::precompile::missing`]).
fn note_missing(report: &Report) {
    let count = report.skipped_by.get(SKIP_STAGE_MISSING).copied().unwrap_or_default();
    if let Some(shaders) = stages_store() {
        super::precompile::missing::note(shaders, count);
        // Before the mark of the finished walk, which is only right with it.
        if let Err(refusal) = shaders.flush() {
            tracing::warn!(refusal = refusal.name(), "pipeline: the number of missing stages not written down");
        }
    }
}

/// Writes the derived records sent so far, then marks a `complete`
/// derivation done in the shader store ([`derive::MARKER`]).
fn mark_derived(complete: bool) {
    flush();
    if !complete {
        return;
    }
    if let Some(shaders) = stages_store() {
        derive::mark(shaders);
    }
}

/// The records a walk limited to `limit` entries takes: every root record
/// and the first `limit` entries in walk order, in file order (the
/// walk orders them again). `None`: all of them.
pub(in crate::pipeline) fn limited(records: Vec<Record>, limit: Option<usize>) -> Vec<Record> {
    let Some(limit) = limit else { return records };
    let chosen: HashSet<*const Record> =
        order::newest_first(&records).into_iter().take(limit).map(std::ptr::from_ref).collect();
    let keep_it: Vec<bool> =
        records.iter().map(|r| matches!(r, Record::Root(_)) || chosen.contains(&std::ptr::from_ref(r))).collect();
    records.into_iter().zip(keep_it).filter_map(|(r, k)| k.then_some(r)).collect()
}

/// The default-form stage keys the walk of the first `limit` entries of the
/// list under `root` reads: each entry's stage keys and its mesh sources
/// (what the boot precompile stores them from). Changes nothing.
pub(in crate::pipeline) fn listed_stage_keys(root: &Path, limit: Option<usize>) -> HashSet<StageKey> {
    let records = limited(listed_records(root), limit);
    let mut keys = HashSet::new();
    for record in &records {
        match record {
            Record::Graphics(g) => keys.extend([g.vs, g.ps, g.gs].into_iter().flatten()),
            Record::Compute(c) => {
                keys.insert(c.cs);
            }
            Record::Mesh(m) => {
                keys.insert(m.ms);
                keys.extend(m.ps);
                if let Some(source) = m.source {
                    keys.insert(source.mesh);
                    keys.extend(source.pixel);
                }
            }
            Record::Root(_) => {}
        }
    }
    keys
}

fn stages_store() -> Option<&'static StageStore> {
    super::disk::shaders()
}

/// A draw asked for the variant whose record has the id `id`, for the first time.
#[cold]
pub(in crate::pipeline) fn used(id: u128, form: enginehook_core::pipelines::Form) {
    if let Some(recorder) = RECORDER.get() {
        recorder.used(id, form);
    }
}

/// Hands every record sent so far to the pipeline logs (shutdown).
pub(in crate::pipeline) fn flush() {
    if let Some(recorder) = RECORDER.get() {
        recorder.flush();
    }
}

/// Every record of the list under the cache `root` (stage keys of this host)
/// but the interface's masked ones ([`super::super::variant::interface`]), read without changing
/// anything; a list that cannot be read is empty, by name.
pub(in crate::pipeline) fn listed_records(root: &Path) -> Vec<Record> {
    match stored::read(root) {
        Ok(list) => super::super::variant::interface::without_masked(list.records),
        Err(error) => {
            tracing::warn!(refusal = "precreate-list-unreadable", %error, "pipeline: pre-create list not read");
            Vec::new()
        }
    }
}

/// Every stage key the graphics and compute creates of `records` name (the
/// keys a pixel form other than the default one made are among them), for
/// [`super::precompile`]'s forms pass.
pub(in crate::pipeline) fn form_keys(records: &[Record]) -> HashSet<StageKey> {
    let mut keys = HashSet::new();
    for record in records {
        match record {
            Record::Graphics(g) => keys.extend([g.vs, g.ps, g.gs].into_iter().flatten()),
            Record::Compute(c) => {
                keys.insert(c.cs);
            }
            Record::Mesh(_) | Record::Root(_) => {}
        }
    }
    keys
}

/// The distinct console sources of the mesh records of the list under the
/// cache `root`.
#[cfg(test)]
pub(in crate::pipeline) fn listed_mesh_sources(root: &Path) -> Vec<MeshSource> {
    mesh_sources(&listed_records(root))
}

/// The distinct sources of the mesh records in `records`, in list order.
pub(in crate::pipeline) fn mesh_sources(records: &[Record]) -> Vec<MeshSource> {
    let mut seen = HashSet::new();
    records
        .iter()
        .filter_map(|r| match r {
            Record::Mesh(m) => m.source,
            _ => None,
        })
        .filter(|s| seen.insert(*s))
        .collect()
}

// ---- walk -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Outcome {
    Created,
    /// Another entry of this walk had the same description, or the book holds it.
    Present,
    /// The driver has it from an earlier walk.
    Known,
    /// Not created, by the reason's name (the `SKIP_*` names).
    Skipped(&'static str),
}

/// Pre-creates `records` on `device`, stages from `shaders`.
#[cfg(test)]
pub(in crate::pipeline) fn walk(
    device: &ID3D12Device,
    shaders: Option<&StageStore>,
    records: &[Record],
) -> Report {
    walk_with(device, shaders, records, &|_| None, None, &Known::default(), || None)
}

/// Pre-creates `records` on `device`, stages from `shaders`,
/// then the records `derived` answers (the boot precompile's derivation,
/// [`derive`]): those whose recipe `records` lacks are walked on the same roots
/// and listed. An entry `left`
/// answers a reason for is not opened. Each entry is written to `attempts`
/// while it is made; those the walk before died in are made first, one at a
/// time. What is `known` is rebuilt, for its key, and not asked for.
///
/// It takes the conversion's threads for the driver's compiles
/// ([`enginehook_host::conversion_threads`]: the processors or the user's
/// number, and as many compiles at a time as the memory allows), each at
/// [`WALK_PRIORITY`].
pub(in crate::pipeline) fn walk_with(
    device: &ID3D12Device,
    shaders: Option<&StageStore>,
    records: &[Record],
    left: &dyn Fn(&Record) -> Option<Left>,
    attempts: Option<&Attempts>,
    known: &Known,
    derived: impl FnOnce() -> Option<Vec<Record>>,
) -> Report {
    let roots = roots_of(device, records);
    let mut entries: Vec<&Record> = order::newest_first(records);
    let listed = entries.len();
    count!(PRECREATE_LISTED, listed);
    let (mut unasked, mut refused_before) = (0, 0);
    entries.retain(|record| {
        let why = left(record);
        unasked += usize::from(why == Some(Left::Unasked));
        refused_before += usize::from(why == Some(Left::Refused));
        why.is_none()
    });
    count!(PRECREATE_UNASKED, unasked);
    super::compile_progress::queue(entries.len());
    let tally = Tally::default();
    let workers = conversion_threads::now(conversion_threads::Phase::Pipelines);
    let made = Mutex::default();
    let walker = Walker { device, shaders, roots: &roots, task: Task::Walk(&made, known, attempts) };
    let times = order::Times::default();
    let planned = |entries| {
        let stage = |key: &StageKey| shaders?.content(key);
        order::costly_first(entries, stage, |record| super::super::variant::variants::drawn(record.id()))
    };
    let run = |entries| {
        let (alone, rest) = suspects_apart(entries, attempts);
        if !alone.is_empty() {
            tracing::info!(pipelines = alone.len(), "pipeline: the last walk ended while it made these; asked one at a time");
            pass(&walker, &order::as_listed(alone), 1, attempts, &tally, &times);
            times.tail();
        }
        pass(&walker, &planned(rest), workers, attempts, &tally, &times);
        times.tail()
    };
    let (mut tail, mut idle) = run(entries);
    let fresh = derived().map(|derived| fresh_derived(records, derived)).unwrap_or_default();
    // A derived entry is listed only at the walk's end: one the driver crashed
    // in is known as refused before it is listed.
    let new: Vec<&Record> = fresh.iter().filter(|record| left(record).is_none()).collect();
    if !new.is_empty() {
        count!(PRECREATE_LISTED, new.len());
        super::compile_progress::queue(new.len());
        let more = run(new);
        (tail, idle) = (tail + more.0, idle + more.1);
    }
    // What failed for a reason of the moment, once more and one at a time: the
    // other workers' compiles have given their memory back.
    let mut failed: HashSet<u128> = std::mem::take(&mut *tally.failed.lock().unwrap_or_else(PoisonError::into_inner)).into_iter().collect();
    if !failed.is_empty() && !lost(device) {
        let asked = failed.len();
        let again: Vec<&Record> =
            records.iter().chain(&fresh).filter(|r| matches!(r.id(), list::Id::Pso(id) if failed.remove(&id))).collect();
        tally.forgive(SKIP_DRIVER_FAILED, asked);
        super::compile_progress::queue(again.len());
        pass(&walker, &order::as_listed(again), 1, attempts, &tally, &times);
        times.tail();
    }
    times.log();
    tracing::info!(workers, tail_ms = tail.as_millis() as u64, idle_thread_ms = idle.as_millis() as u64, "pipeline: pre-create tail");
    let derived = fresh.len();
    for record in fresh {
        record::record_derived(record);
    }
    Report {
        listed,
        unasked,
        refused_before,
        refused: tally.refused.into_inner().unwrap_or_else(PoisonError::into_inner),
        unmade: tally.failed.into_inner().unwrap_or_else(PoisonError::into_inner),
        new_driver_cache: false,
        lost: lost(device),
        created: tally.counts[0].load(Ordering::Relaxed),
        present: tally.counts[1].load(Ordering::Relaxed),
        skipped: tally.counts[2].load(Ordering::Relaxed),
        known: tally.counts[3].load(Ordering::Relaxed),
        skipped_by: tally.skipped_by.into_inner().unwrap_or_else(PoisonError::into_inner),
        derived,
    }
}

/// The root signatures of `records`, by key.
fn roots_of(device: &ID3D12Device, records: &[Record]) -> HashMap<u128, RootSignature> {
    let mut roots = HashMap::new();
    for record in records {
        if let Record::Root(root) = record {
            let plan = RootSignaturePlan { blob: &root.blob, console_pointer: None, node_mask: root.node_mask };
            if let Ok(made) = RootSignature::create(device, &plan) {
                roots.insert(root.key, made);
            }
        }
    }
    roots
}

/// The walk's counts: created, present, skipped, known; skips by reason.
#[derive(Default)]
struct Tally {
    counts: [AtomicUsize; 4],
    skipped_by: Mutex<std::collections::BTreeMap<&'static str, usize>>,
    refused: Mutex<Vec<u128>>,
    /// Those that failed for another reason ([`SKIP_DRIVER_FAILED`]).
    failed: Mutex<Vec<u128>>,
}

impl Tally {
    /// `n` entries skipped for `why` are asked again: not counted as skipped.
    fn forgive(&self, why: &'static str, n: usize) {
        self.counts[2].fetch_sub(n, Ordering::Relaxed);
        self.skipped_by.lock().unwrap_or_else(PoisonError::into_inner).remove(why);
    }
}

/// One pass over `entries` on `workers` threads, as many of them at a time as
/// the free memory allows ([`conversion_threads::Room`]).
fn pass(walker: &Walker<'_>, entries: &[order::Planned<'_>], workers: usize, attempts: Option<&Attempts>, tally: &Tally, times: &order::Times) {
    let next = AtomicUsize::new(0);
    let room = conversion_threads::Room::new(workers);
    let (at_first, _) = room.figures();
    let one_more = || {
        room.run(|| {
            let Some(&entry) = entries.get(next.fetch_add(1, Ordering::Relaxed)) else { return false };
            let begun = std::time::Instant::now();
            let id = entry.record.id();
            if let Some(attempts) = attempts {
                attempts.begun(id);
            }
            let made = open(walker, entry.record);
            let outcome = made.outcome;
            if let Some(attempts) = attempts {
                attempts.ended();
            }
            // Which driver key the record is, also when the driver has it from
            // an earlier walk or another entry asks for it.
            if let (Task::Walk(_, known, _), list::Id::Pso(record), Some(key)) = (walker.task, id, made.key)
                && !matches!(outcome, Outcome::Skipped(_))
            {
                known.linked(record, &key);
            }
            times.add(entry, begun.elapsed());
            super::compile_progress::queued_settled(matches!(outcome, Outcome::Created).then(|| begun.elapsed()));
            let at = match outcome {
                Outcome::Created => {
                    count!(PRECREATE_CREATED);
                    0
                }
                Outcome::Present => {
                    count!(PRECREATE_PRESENT);
                    1
                }
                Outcome::Known => {
                    count!(PRECREATE_KNOWN);
                    3
                }
                Outcome::Skipped(why) => {
                    count!(PRECREATE_SKIPPED);
                    *tally.skipped_by.lock().unwrap_or_else(PoisonError::into_inner).entry(why).or_default() += 1;
                    let noted = match why {
                        SKIP_DRIVER | SKIP_DRIVER_DIED => Some(&tally.refused),
                        SKIP_DRIVER_FAILED => Some(&tally.failed),
                        _ => None,
                    };
                    if let (Some(noted), list::Id::Pso(recipe)) = (noted, id) {
                        noted.lock().unwrap_or_else(PoisonError::into_inner).push(recipe);
                    }
                    2
                }
            };
            tally.counts[at].fetch_add(1, Ordering::Relaxed);
            true
        })
    };
    let work = || {
        walk_priority();
        while one_more() {}
        times.ended();
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            // As `scope.spawn`, which panics too when there is no thread.
            super::compile_stack::sized(std::thread::Builder::new()).spawn_scoped(scope, work).expect("a walk thread");
        }
        work();
    });
    let (at_last, most) = room.figures();
    tracing::info!(entries = entries.len(), workers, at_first, most, at_last, "pipeline: compiles at a time, by the free memory");
}

/// What every entry of one walk shares.
pub(in crate::pipeline) struct Walker<'w> {
    pub(in crate::pipeline) device: &'w ID3D12Device,
    pub(in crate::pipeline) shaders: Option<&'w StageStore>,
    pub(in crate::pipeline) roots: &'w HashMap<u128, RootSignature>,
    pub(in crate::pipeline) task: Task<'w>,
}

/// What a [`Walker`] is for.
#[derive(Clone, Copy)]
pub(in crate::pipeline) enum Task<'w> {
    /// Every entry once, nothing kept. The descriptions of this walk so far, and
    /// those the driver has already.
    Walk(&'w Mutex<HashSet<u128>>, &'w Known, Option<&'w Attempts>),
    /// Every entry for its key alone.
    Keys(&'w outlived::Census<'w>),
    /// One variant a draw or its base asks for ([`make_listed`]).
    Make,
    /// One record ahead of the title ([`ask_listed`]); true: its pipeline is kept
    /// in the book.
    Ask(&'w super::remainder::Asking, bool),
}

/// What [`Walker::make`] did with one entry, and its pipeline for
/// [`Task::Make`].
pub(in crate::pipeline) struct Made {
    outcome: Outcome,
    pso: Option<ID3D12PipelineState>,
    /// The driver key of the rebuilt description, when it got that far.
    key: Option<DriverKey>,
}

impl From<Outcome> for Made {
    fn from(outcome: Outcome) -> Self {
        Self { outcome, pso: None, key: None }
    }
}

impl Walker<'_> {
    /// The pipeline of the description `key`, which the driver makes with
    /// `create`. For [`Task::Make`] the book's when it holds one, and kept there.
    pub(in crate::pipeline) fn make(&self, key: &DriverKey, shape: Shape<'_>, create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>) -> Made {
        Made { key: Some(*key), ..self.settle(key, shape, create) }
    }

    fn settle(&self, key: &DriverKey, shape: Shape<'_>, create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>) -> Made {
        let lock = |made: &Mutex<HashSet<u128>>, f: &dyn Fn(&mut HashSet<u128>) -> bool| f(&mut made.lock().unwrap_or_else(PoisonError::into_inner));
        match self.task {
            Task::Walk(made, known, attempts) => {
                if !lock(made, &|made| made.insert(key.0)) {
                    return Outcome::Present.into();
                }
                let ask = known.ask(key);
                if ask == Ask::Leave {
                    return Outcome::Known.into();
                }
                if ask == Ask::Avoid {
                    return Outcome::Skipped(SKIP_DRIVER_DIED).into();
                }
                if let Some(attempts) = attempts {
                    attempts.asked(key);
                }
                let begun = std::time::Instant::now();
                match Compile::walk(key, shape).create(create) {
                    Ok(_) => {
                        if ask == Ask::Try {
                            known.tried(begun.elapsed());
                        } else {
                            known.answered(key, Answer::Made);
                        }
                        Outcome::Created.into()
                    }
                    Err(error) => {
                        if error.code() == windows::Win32::Foundation::E_INVALIDARG {
                            known.answered(key, Answer::Refused("E_INVALIDARG".into()));
                        }
                        // Another entry of the same description, or this one
                        // again, asks the driver itself.
                        lock(made, &|made| made.remove(&key.0));
                        skip(&error).into()
                    }
                }
            }
            Task::Keys(census) => {
                census.see(key);
                Outcome::Present.into()
            }
            Task::Ask(asking, hold) => {
                let book = super::super::make::book::of(self.device);
                // Kept under its description: whoever asks for it next finds it.
                let keep = |pso: ID3D12PipelineState| {
                    if let Some(book) = book {
                        let _ = book.object(*key, || Ok(pso));
                    }
                };
                let keep: Option<&dyn Fn(ID3D12PipelineState)> = if hold { Some(&keep) } else { None };
                asking.ask(key, shape, |key| book.is_some_and(|book| book.has(*key)), keep, create).into()
            }
            Task::Make => {
                let create = || hr(Step::Pipeline, Compile::variant(key, shape).create(create));
                let made = match super::super::make::book::of(self.device) {
                    Some(book) => book.object(*key, create),
                    None => create(),
                };
                match made {
                    Ok(pso) => Made { outcome: Outcome::Present, pso: Some(pso), key: None },
                    Err(Error::Hr { code, .. }) => skip(&windows::core::Error::from(code)).into(),
                    Err(_) => Outcome::Skipped(SKIP_DRIVER_FAILED).into(),
                }
            }
        }
    }
}

/// The outcome of a create the driver answered `error` to.
pub(in crate::pipeline) fn skip(error: &windows::core::Error) -> Outcome {
    let refused = error.code() == windows::Win32::Foundation::E_INVALIDARG;
    Outcome::Skipped(if refused { SKIP_DRIVER } else { SKIP_DRIVER_FAILED })
}

fn one(walker: &Walker<'_>, entry: &Record) -> Outcome {
    open(walker, entry).outcome
}

/// Rebuilds `entry`'s description and makes its pipeline ([`Walker::make`]).
fn open(walker: &Walker<'_>, entry: &Record) -> Made {
    match entry {
        Record::Graphics(g) => graphics(walker, g),
        Record::Compute(c) => compute(walker, c),
        Record::Mesh(m) => stream::mesh(walker, m),
        Record::Root(_) => Outcome::Skipped(SKIP_ROOT_ENTRY).into(),
    }
}

/// The pipeline of the listed `record` on one of `roots`, held by the process
/// or made by the driver; else the reason (the `SKIP_*` names).
pub(in crate::pipeline) fn make_listed(device: &ID3D12Device, roots: &HashMap<u128, RootSignature>, record: &Record) -> Result<ID3D12PipelineState, &'static str> {
    make_listed_from(device, stages_store(), roots, record)
}

/// Rebuilds the listed `record` on one of `roots` and settles its description
/// with `asking` ([`super::remainder`]): the driver key it is, or `None` for a
/// record that has none; else the reason it was left (the `SKIP_*` names).
/// `hold`: the pipeline is kept in the book.
pub(in crate::pipeline) fn ask_listed(
    device: &ID3D12Device,
    roots: &HashMap<u128, RootSignature>,
    record: &Record,
    asking: &super::remainder::Asking,
    hold: bool,
) -> Result<Option<DriverKey>, &'static str> {
    let made = open(&Walker { device, shaders: stages_store(), roots, task: Task::Ask(asking, hold) }, record);
    match made.outcome {
        Outcome::Skipped(why) => Err(why),
        _ => Ok(made.key),
    }
}

/// [`make_listed`] with the stages of `shaders`.
pub(in crate::pipeline) fn make_listed_from(
    device: &ID3D12Device,
    shaders: Option<&StageStore>,
    roots: &HashMap<u128, RootSignature>,
    record: &Record,
) -> Result<ID3D12PipelineState, &'static str> {
    let made = open(&Walker { device, shaders, roots, task: Task::Make }, record);
    match (made.pso, made.outcome) {
        (Some(pso), _) => Ok(pso),
        (None, Outcome::Skipped(why)) => Err(why),
        (None, _) => Err(SKIP_DRIVER_FAILED),
    }
}

/// The stored stage under `key`, if it is the hardware stage `want`.
fn stage(shaders: Option<&StageStore>, key: &StageKey, want: ShaderStage) -> Option<std::sync::Arc<[u8]>> {
    // The create's own answer for the key: a listed native replacement in
    // place of the stored translation (a refused one is not pre-created; the
    // create stops with its name).
    let stage = super::super::stage::replace::resolve(key, stages::stored_stage(shaders, key)?).ok()?;
    (stage.stage == want && !stage.dxil.is_empty()).then_some(stage.dxil)
}

fn bytecode(bytes: Option<&[u8]>) -> D3D12_SHADER_BYTECODE {
    match bytes {
        Some(b) => D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() },
        None => D3D12_SHADER_BYTECODE::default(),
    }
}

fn compute(walker: &Walker<'_>, c: &Compute) -> Made {
    let Some(root) = walker.roots.get(&c.root) else { return Outcome::Skipped(SKIP_NO_ROOT).into() };
    let Some(cs) = stage(walker.shaders, &c.cs, ShaderStage::Compute) else { return Outcome::Skipped(SKIP_STAGE_MISSING).into() };
    let desc = compute_desc(root, &cs, c);
    // Of the rebuilt description: the recorded key may be an older
    // translator's (see the module text).
    let key = driver_key::compute(&desc);
    let shape = Shape { kind: "compute", bytes: [cs.len(), 0, 0], stages: Stages::Keys([Some(&c.cs), None, None]), form: Some(Form::default()) };
    walker.make(
        &key,
        shape,
        // SAFETY: the description and everything it points at outlive the call.
        || unsafe { walker.device.CreateComputePipelineState(&desc) },
    )
}

/// The compute description `c` names, on `root` with stage `cs`.
pub(in crate::pipeline) fn compute_desc(root: &RootSignature, cs: &[u8], c: &Compute) -> D3D12_COMPUTE_PIPELINE_STATE_DESC {
    D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: the root signature outlives the description; only the raw
        // pointer is copied and `ManuallyDrop` keeps it from being released.
        pRootSignature: unsafe { std::mem::transmute_copy(root.raw()) },
        CS: bytecode(Some(cs)),
        NodeMask: c.node_mask,
        CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
        Flags: c.flags,
    }
}

fn graphics(walker: &Walker<'_>, g: &Graphics) -> Made {
    let Some(root) = walker.roots.get(&g.root) else { return Outcome::Skipped(SKIP_NO_ROOT).into() };
    let load = |key: &Option<StageKey>, want| match key {
        Some(key) => stage(walker.shaders, key, want).map(Some),
        None => Some(None),
    };
    let (Some(vs), Some(ps), Some(gs)) = (load(&g.vs, ShaderStage::Vertex), load(&g.ps, ShaderStage::Pixel), load(&g.gs, ShaderStage::Geometry)) else {
        return Outcome::Skipped(SKIP_STAGE_MISSING).into();
    };
    // A masked record without a pixel key: the host depth pixel at the
    // position row of the last pre-raster stage (`masked::depth_pixel_after`).
    let ps = match (g.masked, ps) {
        (true, None) => {
            let last = if g.rect_list { vs.as_deref() } else { gs.as_deref().or(vs.as_deref()) };
            match last.map(super::super::variant::masked::depth_pixel_after) {
                Some(Ok(pixel)) => Some(pixel),
                _ => return Outcome::Skipped(SKIP_DEPTH_PIXEL).into(),
            }
        }
        (_, ps) => ps,
    };
    let rect = if g.rect_list {
        let Some(vs) = vs.as_deref() else { return Outcome::Skipped(SKIP_RECT_LIST).into() };
        match super::super::make::rect::geometry_stage(vs, ps.as_deref()) {
            Ok(gs) => Some(gs),
            Err(_) => return Outcome::Skipped(SKIP_RECT_LIST).into(),
        }
    } else {
        None
    };
    let Some(names) = semantic_names(&g.input_layout) else { return Outcome::Skipped(SKIP_SEMANTIC).into() };
    let elements = input_elements(&g.input_layout, &names);
    let gs = rect.as_deref().or(gs.as_deref());
    let desc = graphics_desc(root, [vs.as_deref(), ps.as_deref(), gs], &elements, g);
    if g.bounds {
        return stream::bounded(walker, &desc, g);
    }
    // Of the rebuilt description (as `compute`).
    let key = driver_key::graphics(&desc);
    let shape = graphics_shape(&desc, g);
    walker.make(
        &key,
        shape,
        // SAFETY: the description and everything it points at outlive the call.
        || unsafe { walker.device.CreateGraphicsPipelineState(&desc) },
    )
}

fn graphics_shape<'a>(desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, g: &'a Graphics) -> Shape<'a> {
    let bytes = [desc.VS.BytecodeLength, desc.PS.BytecodeLength, desc.GS.BytecodeLength];
    let stages = Stages::Keys([g.vs.as_ref(), g.ps.as_ref(), g.gs.as_ref()]);
    Shape { kind: "graphics", bytes, stages, form: Some(Form { masked: g.masked, limited: false }) }
}

/// One NUL-terminated copy of each semantic name; `None` for a name with an
/// inner NUL (not one a host description carried).
pub(in crate::pipeline) fn semantic_names(layout: &[Element]) -> Option<Vec<CString>> {
    layout.iter().map(|e| CString::new(e.name.clone()).ok()).collect()
}

/// The host input elements of `layout`, naming `names`.
pub(in crate::pipeline) fn input_elements(layout: &[Element], names: &[CString]) -> Vec<D3D12_INPUT_ELEMENT_DESC> {
    layout
        .iter()
        .zip(names)
        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: e.semantic_index,
            Format: e.format,
            InputSlot: e.input_slot,
            AlignedByteOffset: e.aligned_byte_offset,
            InputSlotClass: e.input_slot_class,
            InstanceDataStepRate: e.instance_data_step_rate,
        })
        .collect()
}

/// The graphics description `g` names, with stages `[vs, ps, gs]` on `root`.
pub(in crate::pipeline) fn graphics_desc(
    root: &RootSignature,
    [vs, ps, gs]: [Option<&[u8]>; 3],
    elements: &[D3D12_INPUT_ELEMENT_DESC],
    g: &Graphics,
) -> D3D12_GRAPHICS_PIPELINE_STATE_DESC {
    D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        // SAFETY: as `compute_desc`.
        pRootSignature: unsafe { std::mem::transmute_copy(root.raw()) },
        VS: bytecode(vs),
        PS: bytecode(ps),
        DS: D3D12_SHADER_BYTECODE::default(),
        HS: D3D12_SHADER_BYTECODE::default(),
        GS: bytecode(gs),
        StreamOutput: D3D12_STREAM_OUTPUT_DESC::default(),
        BlendState: g.blend,
        SampleMask: g.sample_mask,
        RasterizerState: g.rasterizer,
        DepthStencilState: g.depth,
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: if elements.is_empty() { std::ptr::null() } else { elements.as_ptr() },
            NumElements: elements.len() as u32,
        },
        IBStripCutValue: g.strip_cut,
        PrimitiveTopologyType: g.topology,
        NumRenderTargets: g.num_render_targets,
        RTVFormats: g.rtv_formats,
        DSVFormat: g.dsv_format,
        SampleDesc: g.sample_desc,
        NodeMask: g.node_mask,
        CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
        Flags: g.flags,
    }
}

/// The walk's thread priority: under the threads of whatever else the player
/// runs while the preparation works.
pub(in crate::pipeline) const WALK_PRIORITY: windows::Win32::System::Threading::THREAD_PRIORITY =
    windows::Win32::System::Threading::THREAD_PRIORITY_LOWEST;

pub(in crate::pipeline) fn walk_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    // SAFETY: the pseudo handle names this thread; a failure leaves the
    // normal priority, which only affects scheduling.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), WALK_PRIORITY) };
}
