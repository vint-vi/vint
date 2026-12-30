//! Makes the shipped list from the lists of our own runs. Read only; no device.
//!
//! Which records go into it, of what a cache folder holds:
//!
//! - what the last finished preparation of *this* build made, by its links in the
//!   prepared log ([`enginehook_cache::pipeline_logs::Prepared::made`]). A record of an
//!   old translation, of a trial build or one the driver refused has none, so the
//!   lists are taken after a preparation with the build that is to be released;
//! - of those, the title's own pipelines, and the variants a draw asked for. Every
//!   other variant is derived on the player's PC from its base
//!   ([`super::super::derive`]).
//!
//! A record keeps the depth bias it was recorded with: a card that takes it from
//! the list makes one pipeline of all of them, another one needs each.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use enginehook_cache::CACHE_IO;
use enginehook_cache::pipeline_logs::{Driver, Prepared, Recipes, Used};
use enginehook_contract::refusal::Refusal;
use enginehook_core::pipelines::Form;
use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS;

use super::super::list::{self, Id, Record};
use super::super::{flavour, order, stored};
use super::{Contents, Entry, NOT_PREPARED, OTHER_DEVICE, Title, format};
use crate::pipeline::make::depth_bias;
use crate::pipeline::prepare::{disk, old_sets};
use crate::pipeline::stage::{stage_key, stage_store, translate};

/// What a list holds, by kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Summary {
    /// The pipelines by [`order::Kind`]'s name.
    kinds: BTreeMap<&'static str, usize>,
    /// Shader keys, states, root signatures.
    sizes: BTreeMap<&'static str, usize>,
    /// Pipelines that a build of another flavour cannot read, by flavour.
    closed: BTreeMap<&'static str, usize>,
    /// Pipelines for cards that take the depth bias from the list alone.
    bias_in_list: usize,
}

impl Summary {
    fn of(contents: &Contents) -> Self {
        let mut summary = Self { sizes: format::sizes(contents), ..Self::default() };
        let forms = [("standard", false, false), ("amd", true, false), ("nvidia", false, true)];
        let forms = forms.map(|(name, ags, nvidia)| (name, flavour::Roots::in_form(&contents.roots, flavour::Form { ags, nvidia })));
        for Entry { record, .. } in &contents.entries {
            *summary.kinds.entry(order::kind(record).name()).or_default() += 1;
            for (name, roots) in &forms {
                *summary.closed.entry(name).or_default() += usize::from(!roots.apply(&mut record.clone()));
            }
            let flags = match record {
                Record::Graphics(g) => g.flags.0,
                Record::Mesh(m) => m.state.flags.0,
                Record::Compute(_) | Record::Root(_) => 0,
            };
            summary.bias_in_list += usize::from(flags & D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS.0 != 0);
        }
        summary
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "pipelines: {}", self.kinds.values().sum::<usize>())?;
        for (name, n) in self.kinds.iter().chain(&self.sizes) {
            writeln!(f, "  {name}: {n}")?;
        }
        for (name, n) in &self.closed {
            writeln!(f, "  not for the {name} build: {n}")?;
        }
        writeln!(f, "  only for cards with the depth bias in the list: {}", self.bias_in_list)
    }
}

/// A list ready to ship.
pub struct Made {
    /// The bytes of the file.
    pub file: Vec<u8>,
    summary: Summary,
    /// Records that did not go in, by reason.
    pub(super) left: BTreeMap<&'static str, usize>,
}

impl fmt::Display for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}bytes: {}\nleft out:\n", self.summary, self.file.len())?;
        self.left.iter().try_for_each(|(why, n)| writeln!(f, "  {why}: {n}"))
    }
}

/// What the list in `file` says, for a reader. Refusals: `shipped-list-format`,
/// `shipped-list-damaged`.
pub fn show(file: &[u8]) -> Result<String, Refusal> {
    Ok(Summary::of(&format::read(file)?).to_string())
}

/// The list of the title `title` from the cache folders `caches`, which are only
/// read. The same bytes for the same lists on one PC, in whatever order.
///
/// Refusals, with nothing made: `shipped-list-*` ([`super`]),
/// `shader-sets-device-unknown` (this flavour of the program has not run on a
/// folder), `cache-io`.
pub fn make(title: Title, caches: &[&Path]) -> Result<Made, Refusal> {
    let mut left = BTreeMap::new();
    let mut entries: HashMap<Id, Entry> = HashMap::new();
    let mut roots = HashMap::new();
    for cache in caches {
        let device = old_sets::device_of(cache)?;
        match translate::host_device() {
            Some(known) if known != device => return Err(OTHER_DEVICE),
            Some(_) => {}
            None => translate::set_host_device(device.0, device.1, device.2, device.3, device.4),
        }
        for entry in taken(cache, disk::walk_tag(), &mut left, &mut roots)? {
            entries.entry(entry.record.id()).and_modify(|held| held.drawn |= entry.drawn).or_insert(entry);
        }
    }
    let mut contents = Contents { title, roots: roots.into_values().collect(), entries: entries.into_values().collect() };
    once(&mut contents, &mut left);
    let file = format::write(&contents)?;
    // What the file says, not what it was to say.
    let summary = Summary::of(&format::read(&file)?);
    Ok(Made { file, summary, left })
}

/// Drops what two flavours recorded on a root signature each ([`flavour::once`]).
/// The one that stays may be another one from run to run of this tool unless the
/// entries have an order: by their bytes.
fn once(contents: &mut Contents, left: &mut BTreeMap<&'static str, usize>) {
    contents.entries.sort_by_cached_key(|entry| list::encode(&entry.record));
    contents.roots.sort_by_key(Record::name);
    let own = flavour::Roots::of(&contents.roots);
    let mut drawn: HashMap<Id, bool> = HashMap::new();
    for entry in &contents.entries {
        *drawn.entry(own.id(&entry.record)).or_default() |= entry.drawn;
    }
    let records: Vec<Record> = contents.roots.iter().chain(contents.entries.iter().map(|entry| &entry.record)).cloned().collect();
    let stay = flavour::once(&records).split_off(contents.roots.len());
    let before = contents.entries.len();
    let entries = std::mem::take(&mut contents.entries);
    contents.entries = entries
        .into_iter()
        .zip(stay)
        .filter_map(|(entry, stays)| stays.then(|| Entry { drawn: drawn[&own.id(&entry.record)], ..entry }))
        .collect();
    *left.entry("the same in another flavour").or_default() += before - contents.entries.len();
}

/// The prepared logs of the pipeline store's `folder`.
fn prepared(folder: &Path) -> Result<Vec<Prepared>, Refusal> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|_| CACHE_IO)? {
        let name = entry.map_err(|_| CACHE_IO)?.file_name();
        if let Some(driver) = name.to_str().and_then(Driver::of_file) {
            all.push(Prepared::read(folder, &driver).map_err(|_| CACHE_IO)?);
        }
    }
    Ok(all)
}

/// What goes into the list from the folder `cache`, with the root signatures of its
/// list. `walk`: the build whose preparation counts.
fn taken(cache: &Path, walk: u64, left: &mut BTreeMap<&'static str, usize>, roots: &mut HashMap<u128, Record>) -> Result<Vec<Entry>, Refusal> {
    let folder = stage_store::folder(cache);
    let recipes = Recipes::read(&folder).map_err(|_| CACHE_IO)?;
    let used = Used::read(&folder).map_err(|_| CACHE_IO)?.wanted();
    let mut logs = prepared(&folder)?;
    logs.retain(|log| log.walked(walk));
    if logs.is_empty() {
        return Err(NOT_PREPARED);
    }
    let raw = stored::of(&recipes);
    drop(recipes);
    let own = flavour::Roots::of(&raw.records);
    let mut out = Vec::new();
    let mut leave = |why| *left.entry(why).or_default() += 1;
    let mut seen = HashSet::new();
    for (record, key) in raw.records.into_iter().zip(raw.keys) {
        if let Record::Root(root) = &record {
            roots.insert(root.key, record);
            continue;
        }
        if !seen.insert(record.id()) {
            leave("recorded twice");
        } else if !ids(&record, &own).iter().any(|id| logs.iter().any(|log| log.made(*id, walk))) {
            leave("not made by this build's preparation");
        } else {
            let form = record.form();
            let drawn = form != Form::Base && used.get(&key).is_some_and(|forms| forms & 1 << form as u8 != 0);
            if form == Form::Base || drawn {
                out.push(Entry { record: nameless(record), drawn });
            } else {
                leave("variants the player's PC derives");
            }
        }
    }
    Ok(out)
}

/// The ids `record` has in the list of this PC, whether its card takes the depth bias
/// from the list or not.
fn ids(record: &Record, own: &flavour::Roots) -> Vec<u128> {
    let here = list::rekey(record, |key| Some(stage_key::host_key(key))).expect("host_key answers every key");
    let id = |card| {
        let mut record = here.clone();
        depth_bias::settle_record(&mut record, card);
        (own.apply(&mut record) && !list::superseded(&record)).then(|| record.id().key())
    };
    [true, false].into_iter().filter_map(id).collect()
}

fn nameless(mut record: Record) -> Record {
    match &mut record {
        Record::Graphics(g) => g.name = 0,
        Record::Compute(c) => c.name = 0,
        Record::Mesh(m) => m.name = 0,
        Record::Root(_) => {}
    }
    record
}
