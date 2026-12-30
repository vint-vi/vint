//! Which variants need not be made at their base's create, and the making of
//! one from its record.
//!
//! Every graphics create has up to three host variants ([`super::masked`],
//! [`super::limited`]) the title knows nothing of: which one a draw takes is
//! draw state. Making them all beside their bases made them three fifths of
//! the pipelines a process held, for the few hundred a run draws with.
//!
//! - **Link.** A base knows its variants by the ids of their records in the
//!   pre-create list ([`super::super::make::book::Links`]): the masked one's record follows
//!   from the base's own; a mesh pipeline's are found by all of the record but
//!   the stages ([`linked`]), which only the variant's build knows.
//! - **Prepared.** A listed record is prepared when a walk of this code on this
//!   driver finished ([`super::super::prepare::marks`]), its stages are stored, the driver did
//!   not refuse it, and the prepared log says that the driver made the driver
//!   key this very record has in this build
//!   ([`enginehook_cache::pipeline_logs::Prepared::made`]): the driver has its
//!   code, and making it is a short call. A variant's base then only notes the
//!   record ([`Plan::Make`]). The mark alone says it of no record: one listed in
//!   play after the walk, or left out of it, is not prepared until something has
//!   had the driver make it ([`super::super::prepare::used_first`], or the next walk).
//! - **Made when asked** ([`make`]): at the first bind of the base (a masked
//!   variant), when a draw needs it, or beside its base when an earlier run drew
//!   with it. The record is read from the list by its place in the file and its
//!   description rebuilt from the stage store as the walk does.
//! - **Unasked.** A limited variant no draw asked for in any run is left out
//!   of the walk ([`unasked`]) and made by the driver when one does; until then
//!   the draw keeps its `ExecuteIndirect`, the same draw. Never a masked one: a
//!   masked draw has nothing else to draw with.
//! - **Used.** The records of the variants draws asked for, with their form, are
//!   in `used.log` ([`super::super::prepare::sessions::variant_drawn`]), beside the title's
//!   pipelines. One no session asked for in 90 days of play is left again. They
//!   are named there by their recipe's key in the list, not by the id used here,
//!   which changes with what the translator is told of the card.
//!
//! What the creates and draws read is fixed at the open and takes no lock;
//! what they learn goes to the logs' thread at once: a run that is killed keeps it.

use std::collections::{HashMap, HashSet};
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use enginehook_cache::pipeline_logs::Used;
use enginehook_core::pipelines::Form;
use enginehook_telemetry::{count, counters, timed};
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12PipelineState};
use windows::core::Interface;

use super::super::make::book::{self, Built, Name};
use super::super::prepare::precreate::list::{self, Id, List, Place, Record};
use super::super::prepare::precreate::refused::Refused;
use super::super::prepare::precreate::{MeshSource, StageKey};
use super::super::stage::stage_store::StageStore;
use super::super::{RootSignature, RootSignaturePlan};
use crate::error::{Error, Step};

counters! {
    // Prepared variants a create left for their first bind or draw.
    pub VARIANT_LEFT = "pipeline/variant-left";
    // Variants an earlier run drew with: made beside their base.
    pub VARIANT_KNOWN = "pipeline/variant-used-before";
    // Variants not prepared: a masked one built beside its base, a limited one
    // when a draw asks.
    pub VARIANT_UNKNOWN = "pipeline/variant-not-prepared";
    // Limited variants left unmade until a draw asks.
    pub VARIANT_UNMADE = "pipeline/variant-left-unmade";
    // Variants made from their record, on any thread (timed: record, stages,
    // driver).
    pub VARIANT_MAKE = "pipeline/variant-make";
    pub VARIANT_MAKE_FAILED = "pipeline/variant-make-failed";
}

/// The variant's record could not be read back from the pre-create list.
const RECORD: &str = "variant-record-unreadable";
/// The record's root signature is not listed or was refused.
const ROOT: &str = "variant-root-not-created";
/// A record outside an open store.
const NO_STORE: &str = "variant-store-missing";

/// The id of a listed pipeline ([`Id::Pso`]).
pub(in crate::pipeline) type Listed = u128;
/// Ids are hash outputs: a fast hasher.
type Fast = foldhash::fast::RandomState;

/// One pipeline of the list as it was opened.
struct Entry {
    id: Listed,
    place: Place,
    /// The driver made it (see the module text).
    prepared: bool,
    /// A walk finished, its stages are stored and the driver did not refuse it,
    /// and nothing says that the driver made it.
    due: bool,
    /// A limited variant whose stages are stored: it can be made when a draw
    /// asks.
    on_demand: bool,
}

/// What a mesh variant's record and its base's create both know before its
/// stages: the record without its name and final stage keys.
fn shape(record: &list::Mesh) -> u128 {
    let bare = list::Mesh { name: 0, ms: [0; 32], ps: None, ..record.clone() };
    xxhash_rust::xxh3::xxh3_128(&list::encode(&Record::Mesh(Box::new(bare))))
}

/// The list's index and what was used, without a device.
struct Book {
    /// Sorted by id.
    entries: Vec<Entry>,
    roots: HashMap<u128, Place, Fast>,
    /// The variants draws asked for, over all runs before this one.
    used: HashSet<Listed, Fast>,
    /// The listed mesh variants by [`shape`].
    meshes: HashMap<u128, Listed, Fast>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The recipes of the variants the draws of earlier sessions asked for.
pub(in crate::pipeline) fn recipes_used(used: &Used) -> HashSet<u128, Fast> {
    let base = 1 << Form::Base as u8;
    used.wanted().into_iter().filter(|(_, forms)| forms & !base != 0).map(|(key, _)| key).collect()
}

/// Those of `recipes` that `list` has, by their ids here.
pub(in crate::pipeline) fn used_before(recipes: &HashSet<u128, Fast>, list: &List) -> HashSet<Listed, Fast> {
    let listed = list.keys.iter().zip(&list.ids).filter_map(|(key, id)| if let Id::Pso(id) = id { Some((*key, *id)) } else { None });
    listed.chain(list.again.iter().copied()).filter(|(key, _)| recipes.contains(key)).map(|(_, id)| id).collect()
}

/// The stage-store keys `record` is rebuilt from.
fn stage_keys(record: &Record) -> [Option<StageKey>; 3] {
    match record {
        Record::Graphics(g) => [g.vs, g.ps, g.gs],
        Record::Compute(c) => [Some(c.cs), None, None],
        Record::Mesh(m) => [Some(m.ms), m.ps, None],
        Record::Root(_) => [None; 3],
    }
}

impl Book {
    /// The index over `list`, and what earlier sessions `used`. `finished`: what the walk that covered this
    /// list was refused, or `None` when no walk of this code on this driver
    /// finished. `stored`: whether the stage store holds a key. `made`: whether
    /// the driver made the pipeline of a record, by the prepared log.
    fn open(finished: Option<&Refused>, list: &List, used: HashSet<Listed, Fast>, stored: impl Fn(&StageKey) -> bool, made: impl Fn(Listed) -> bool) -> Self {
        let mut entries = Vec::with_capacity(list.ids.len());
        let mut roots = HashMap::default();
        let mut meshes = HashMap::default();
        for ((record, id), place) in list.records.iter().zip(&list.ids).zip(&list.places) {
            match *id {
                Id::Root(key) => {
                    roots.insert(key, *place);
                }
                Id::Pso(own) => {
                    let whole = stage_keys(record).iter().flatten().all(&stored);
                    let mut on_demand = false;
                    if let Record::Mesh(mesh) = record
                        && mesh.source.is_some_and(|source| source.limit || source.form[1])
                        && whole
                    {
                        on_demand = mesh.source.is_some_and(|source| source.limit);
                        meshes.insert(shape(mesh), own);
                    }
                    let walked = whole && finished.is_some_and(|refused| !refused.knows(*id));
                    let prepared = walked && made(own);
                    entries.push(Entry { id: own, place: *place, prepared, due: walked && !prepared, on_demand });
                }
            }
        }
        entries.sort_unstable_by_key(|entry| entry.id);
        Self { entries, roots, used, meshes }
    }

    fn entry(&self, id: Listed) -> Option<&Entry> {
        self.entries.binary_search_by_key(&id, |entry| entry.id).ok().map(|at| &self.entries[at])
    }

    /// Whether `id` is a limited variant no draw asked for, that is made when
    /// one does.
    fn unasked(&self, id: Listed) -> bool {
        self.entry(id).is_some_and(|entry| entry.on_demand) && !self.used.contains(&id)
    }

    /// The records the driver is still to make for the list to be prepared: those
    /// in [`Entry::due`], but a limited variant no draw asked for.
    fn due(&self) -> impl Iterator<Item = Listed> {
        self.entries.iter().filter(|entry| entry.due && !(entry.on_demand && !self.used.contains(&entry.id))).map(|entry| entry.id)
    }

    fn plan(&self, id: Listed) -> Plan {
        match self.entry(id) {
            // A limited variant the walk left out is not prepared: the
            // driver compiles it.
            Some(entry) if entry.prepared || entry.on_demand => {
                let now = self.used.contains(&id);
                Plan::Make { id, now, prepared: entry.prepared }
            }
            _ => Plan::Build,
        }
    }

}

/// The process's store: the index, and what a making needs.
struct Store {
    device: ID3D12Device,
    list: std::fs::File,
    roots: Mutex<HashMap<u128, RootSignature>>,
    /// What the list's records become in this build ([`list::List::roots`]).
    forms: super::super::prepare::precreate::Roots,
    book: Book,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Opens the process's store over the pre-create list, whose records lie in the
/// file `log` at `list`'s places. `shaders`: the stage store the descriptions are
/// rebuilt from; `finished`, `used` and `made` as [`Book::open`]'s.
/// Without the store (an error, logged by the caller) every variant is built
/// beside its base.
pub(in crate::pipeline) fn install(
    device: &ID3D12Device,
    shaders: Option<&StageStore>,
    finished: Option<&Refused>,
    log: &Path,
    list: &List,
    used: HashSet<Listed, Fast>,
    made: impl Fn(Listed) -> bool,
) -> std::io::Result<()> {
    let stored = |key: &StageKey| shaders.is_some_and(|shaders| shaders.holds(key));
    let book = Book::open(finished, list, used, stored, made);
    tracing::info!(
        listed = book.entries.len(),
        prepared = book.entries.iter().filter(|entry| entry.prepared).count(),
        not_made = book.due().count(),
        used = book.used.len(),
        unasked = book.entries.iter().filter(|entry| book.unasked(entry.id)).count(),
        "pipeline: listed variants known"
    );
    let store = Store { device: device.clone(), list: std::fs::File::open(log)?, roots: Mutex::default(), forms: list.roots.clone(), book };
    let _ = STORE.set(store);
    Ok(())
}

impl Store {
    fn record(&self, place: Place) -> Result<Record, &'static str> {
        let mut bytes = enginehook_telemetry::zeroed!(VARIANT_READ, place.len, vec![0u8; place.len as usize]);
        let mut done = 0;
        while done < bytes.len() {
            match self.list.seek_read(&mut bytes[done..], place.at + done as u64) {
                Ok(n) if n > 0 => done += n,
                _ => return Err(RECORD),
            }
        }
        // The file keeps each stage key's source identity, the recording
        // flavour's root signature and the depth bias it was recorded with.
        let mut record = list::decode(&bytes).ok_or(RECORD)?;
        if !self.forms.apply(&mut record) {
            return Err(RECORD);
        }
        Ok(list::here(&record))
    }

    /// The root signature listed under `key`, kept for the device's life like
    /// the pipelines made on it.
    fn root(&self, key: u128) -> Result<RootSignature, &'static str> {
        if let Some(root) = lock(&self.roots).get(&key) {
            return Ok(RootSignature::borrowed(root.raw()));
        }
        let Record::Root(root) = self.record(*self.book.roots.get(&key).ok_or(ROOT)?)? else { return Err(ROOT) };
        let plan = RootSignaturePlan { blob: &root.blob, console_pointer: None, node_mask: root.node_mask };
        let made = RootSignature::create(&self.device, &plan).map_err(|_| ROOT)?;
        Ok(RootSignature::borrowed(lock(&self.roots).entry(key).or_insert(made).raw()))
    }

    fn make(&self, id: Listed) -> Result<ID3D12PipelineState, &'static str> {
        let record = self.record(self.book.entry(id).ok_or(RECORD)?.place)?;
        let key = record.root().ok_or(RECORD)?;
        let roots = HashMap::from([(key, self.root(key)?)]);
        super::super::prepare::precreate::make_listed(&self.device, &roots, &record)
    }
}

/// Diagnostic build `eager-variants`: every variant is built beside its base,
/// as before variants were left for later.
const EAGER: bool = cfg!(feature = "eager-variants");

/// What the base's create does with a variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Plan {
    /// Not prepared: built from the base's plan, a masked one beside its base, a
    /// limited one when a draw asks.
    Build,
    /// Made from its record. `now`: an earlier run drew with it, so it is asked
    /// for beside its base; else when a draw or the base's first bind asks.
    /// `prepared`: the driver has its code.
    Make { id: Listed, now: bool, prepared: bool },
}

/// The plan for the variant listed as `id` on `device`.
pub(in crate::pipeline) fn plan(device: &ID3D12Device, id: Option<Listed>) -> Plan {
    let known = id.zip(STORE.get().filter(|store| !EAGER && store.device.as_raw() == device.as_raw()));
    known.map_or(Plan::Build, |(id, store)| store.book.plan(id))
}

/// Counts what a create did with a variant.
pub(in crate::pipeline) fn counted(plan: Plan) {
    match plan {
        Plan::Build => count!(VARIANT_UNKNOWN),
        Plan::Make { now: true, .. } => count!(VARIANT_KNOWN),
        Plan::Make { prepared: true, .. } => count!(VARIANT_LEFT),
        Plan::Make { .. } => count!(VARIANT_UNMADE),
    }
}

/// The listed record of the variant with `source` of the mesh base `base`.
pub(in crate::pipeline) fn linked(base: &list::Mesh, source: MeshSource) -> Option<Listed> {
    let store = STORE.get()?;
    store.book.meshes.get(&shape(&list::Mesh { source: Some(source), ..base.clone() })).copied()
}

/// The pipeline of the variant listed as `id`, under `name` in the book when
/// its base has one. A failure takes the preparation's mark away; the caller
/// stops.
pub(in crate::pipeline) fn make(id: Listed, name: Option<&Name>) -> Result<ID3D12PipelineState, &'static str> {
    let store = STORE.get().ok_or(NO_STORE)?;
    let _kept = enginehook_telemetry::hitch::work("pipeline/variant", id as u64);
    let build = || store.make(id).map(Built::from).map_err(|shape| Error::Unsupported { step: Step::Pipeline, shape });
    let made = timed!(VARIANT_MAKE, book::pipeline(&store.device, name, build));
    match made {
        Ok(pso) => {
            // Immediate samplers booked before the heap existed are written
            // before the pipeline is used.
            crate::descriptor::immediate::sync();
            Ok(pso)
        }
        Err(error) => {
            count!(VARIANT_MAKE_FAILED);
            let why = error.refusal().name();
            super::super::prepare::disk::not_prepared();
            tracing::error!(refusal = why, record = format_args!("{id:032x}"), "pipeline: a variant was not made from its record");
            Err(why)
        }
    }
}

/// The listed records the driver is still to make ([`Book::due`]), for
/// [`super::super::prepare::used_first`].
pub(in crate::pipeline) fn due() -> Vec<Listed> {
    STORE.get().map(|store| store.book.due().collect()).unwrap_or_default()
}

/// Rebuilds the listed record `id` and settles it with `asking`
/// ([`super::super::prepare::remainder`]): its driver key, or `None` for one no draw asks for.
/// `hold`: its pipeline is kept in the book.
pub(in crate::pipeline) fn ask(id: Listed, asking: &super::super::prepare::remainder::Asking, hold: bool) -> Result<Option<super::super::make::driver_key::DriverKey>, &'static str> {
    let store = STORE.get().ok_or(NO_STORE)?;
    let record = store.record(store.book.entry(id).ok_or(RECORD)?.place)?;
    if super::interface::masked_of_its_own(&record) {
        return Ok(None);
    }
    let key = record.root().ok_or(RECORD)?;
    let roots = HashMap::from([(key, store.root(key)?)]);
    let key = super::super::prepare::precreate::ask_listed(&store.device, &roots, &record, asking, hold)?;
    if hold {
        // Immediate samplers booked before the heap existed are written before
        // the pipeline is used.
        crate::descriptor::immediate::sync();
    }
    Ok(key)
}

/// Whether the driver made the listed pipeline `id` in this build, by the
/// prepared log this process opened the store with.
pub(in crate::pipeline) fn prepared(id: Listed) -> bool {
    STORE.get().and_then(|store| store.book.entry(id)).is_some_and(|entry| entry.prepared && !entry.on_demand)
}

/// A draw asked for the variant listed as `id`, of the form `form` (once per
/// object).
pub(in crate::pipeline) fn used(id: Listed, form: Form) {
    super::super::prepare::precreate::used(id, form);
}

/// Whether the walk leaves the listed pipeline `id` out: a limited variant no
/// draw asked for in any run, made when one does.
pub(in crate::pipeline) fn unasked(id: Id) -> bool {
    matches!(id, Id::Pso(id) if !EAGER && STORE.get().is_some_and(|store| store.book.unasked(id)))
}

/// Whether a draw used the variant `id` in any run.
pub(in crate::pipeline) fn drawn(id: Id) -> bool {
    matches!(id, Id::Pso(id) if STORE.get().is_some_and(|store| store.book.used.contains(&id)))
}

#[cfg(test)]
#[path = "tests/variants.rs"]
mod tests;
