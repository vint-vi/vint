//! Where the pre-create list lives: `recipes.log` of the pipeline store
//! ([`enginehook_cache::pipeline_logs`]).
//!
//! Each record is the bytes of [`list::encode`], a root signature under its key
//! and a pipeline under its recipe ([`Id`]). The log's own thread writes them, cuts a
//! torn end and steps over damage. A record that holds and does not decode
//! is a newer program's: it is counted, not used, and stays.
//!
//! **What a release brings.** The list beside the program ([`super::shipped`]) is added
//! once, by the preparation, with the extra lists of [`merge_extras`].
//!
//! **Import.** Earlier versions kept the list in a file of its own
//! (`pso-list/precreate.list`). The first open takes it over, each pipeline
//! once and on this build's root signatures ([`super::limit_roots`],
//! [`super::flavour::once`]), then writes the mark [`IMPORTED`]. The old file is only
//! read. One stopped in the middle has no mark: the next open does it again and
//! writes nothing twice. Until then whoever reads the list reads the old file
//! with it ([`read`]).

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use enginehook_cache::pipeline_logs::{Opened, Recipes, Writer};
use enginehook_contract::refusal::Refusal;

use super::list::{self, Id, List, Place, Record};
use super::merge::{self, Merged};
use super::shipped::{self, ShippedList};
use super::{LIST_IDENTITY, LIST_KIND, flavour, limit_roots};
use crate::pipeline::stage::stage_store;

/// The mark of a finished import.
pub(in crate::pipeline) const IMPORTED: &str = "imported";
/// An import waits this long for the disk.
const LONG: Duration = Duration::from_secs(60);

fn named(refusal: Refusal) -> io::Error {
    io::Error::other(refusal.name())
}

/// What `recipes` holds, as it was recorded.
pub(super) fn of(recipes: &Recipes) -> List {
    let mut list = List::default();
    for (key, at, bytes) in recipes.bodies() {
        let before = list.records.len();
        list.take(at, bytes);
        if list.records.len() > before {
            list.keys.push(key);
        }
    }
    list
}

/// `list` on the stage keys of the current host and in this build's form, each
/// pipeline once ([`list::host`]).
fn host(list: List) -> List {
    let list = list::host(list);
    if !list.unread.is_empty() {
        tracing::warn!(refusal = "precreate-record-unknown", records = list.unread.len(), "pipeline: pre-create list has records of a newer build: kept, not used");
    }
    list
}

/// Hands one record to the logs' thread.
pub(in crate::pipeline) fn keep(writer: &Writer, id: Id, bytes: Vec<u8>) {
    match id {
        Id::Root(key) => writer.root(key, bytes),
        Id::Pso(recipe) => writer.recipe(recipe, bytes),
    }
}

/// The list file at `path`, an earlier version's or the `recipes.log` of another
/// machine, on this build's root signatures and each pipeline once; `None` without
/// one or with one of another format.
fn file(path: &Path) -> io::Result<Option<List>> {
    let mut old = list::read(path, LIST_IDENTITY)?;
    if let Some(recipes) = if old.header_ok { None } else { Recipes::file(path)? } {
        old = of(&recipes);
        old.header_ok = true;
    }
    if !old.header_ok {
        if path.exists() {
            tracing::warn!(refusal = "precreate-list-format", file = %path.display(), "pipeline: a pre-create list of another format or identity is left where it is, not read");
        }
        return Ok(None);
    }
    if old.damaged > 0 {
        tracing::warn!(refusal = "precreate-list-damaged", file = %path.display(), bytes = old.damaged, "pipeline: a pre-create list had damaged records; the rest is read");
    }
    let records = limit_roots::moved(std::mem::take(&mut old.records));
    let stay = flavour::once(&records);
    old.records = records.into_iter().zip(stay).filter_map(|(record, stays)| stays.then_some(record)).collect();
    old.places = vec![Place::default(); old.records.len()];
    old.keys.clear();
    Ok(Some(old))
}

fn old_folder(root: &Path) -> PathBuf {
    root.join(LIST_KIND)
}

/// What the old file under `root` holds that `held` lacks.
fn missing(root: &Path, held: &List) -> io::Result<List> {
    let Some(mut old) = file(&old_folder(root).join(list::FILE))? else { return Ok(List::default()) };
    let ids: HashSet<Id> = held.records.iter().map(Record::id).collect();
    old.records.retain(|record| !ids.contains(&record.id()));
    old.places.truncate(old.records.len());
    old.unread.retain(|bytes| !held.unread.contains(bytes));
    Ok(old)
}

/// Hands the records of `list` to the logs' thread and answers how many.
pub(super) fn add(writer: &Writer, records: &[Record], unread: &[Vec<u8>]) -> usize {
    for record in records {
        keep(writer, record.id(), list::encode(record));
    }
    for bytes in unread {
        // No build here knows its recipe: its own bytes name it.
        writer.recipe(xxhash_rust::xxh3::xxh3_128(bytes), bytes.clone());
    }
    records.len() + unread.len()
}

/// The list as this process uses it, from the logs just `opened` in `folder`
/// for the cache `root`; the first time with what earlier versions left there
/// (see the module text). An import that fails is logged and done again at the
/// next open.
pub(in crate::pipeline) fn open(root: &Path, folder: &Path, writer: &Writer, opened: &mut Opened) -> List {
    if opened.recipes.marked(IMPORTED) {
        return host(of(&opened.recipes));
    }
    match import(root, folder, writer, opened) {
        Ok(list) => list,
        Err(error) => {
            tracing::warn!(%error, "pipeline: the pre-create list of an earlier version was not taken over whole; the next start does it again");
            host(of(&opened.recipes))
        }
    }
}

fn import(root: &Path, folder: &Path, writer: &Writer, opened: &mut Opened) -> io::Result<List> {
    let begun = Instant::now();
    let flush = || writer.flush_until(Instant::now() + LONG).map_err(named);
    let old = missing(root, &of(&opened.recipes))?;
    let records = add(writer, &old.records, &old.unread);
    drop(old);
    flush()?;
    // Read back, for the places in the file.
    opened.recipes = Recipes::read(folder)?;
    let list = host(of(&opened.recipes));
    writer.mark(IMPORTED);
    flush()?;
    tracing::info!(records, ms = begun.elapsed().as_millis() as u64, "pipeline: pre-create list of an earlier version taken over; its files are only read");
    Ok(list)
}

/// The list under the cache `root` for a process that only looks, on this
/// host's stage keys. Before the import with the old file's records.
pub(super) fn read(root: &Path) -> io::Result<List> {
    let recipes = Recipes::read(&stage_store::folder(root))?;
    let mut list = of(&recipes);
    if !recipes.marked(IMPORTED) {
        let old = missing(root, &list)?;
        list.records.extend(old.records);
        list.places.extend(old.places);
    }
    Ok(list::host(list))
}

/// `enginehook prewarm`: adds what the list a release brings (`shipped`) and the
/// `*.pso-list` files in the old folder under `root` hold and the list lacks
/// ([`merge`]), before anyone opens the logs.
pub(super) fn merge_extras(root: &Path, shipped: Option<&ShippedList>) -> io::Result<Merged> {
    let extras = merge::extra_files(&old_folder(root));
    let mut out = Merged { extras: extras.len(), ..Merged::default() };
    let shipped = shipped.and_then(shipped::take::looked_at);
    if extras.is_empty() && shipped.is_none() {
        return Ok(out);
    }
    let (writer, opened) = Writer::open(&stage_store::folder(root), None).map_err(named)?;
    let mut held = of(&opened.recipes);
    if let Some(shipped) = shipped
        && let Some(added) = shipped.join(&writer, &opened, &mut held)
    {
        out.added += added;
        writer.flush_until(Instant::now() + LONG).map_err(named)?;
        // Behind what it stands for, which is on the disk.
        writer.mark(shipped.mark());
    }
    for path in &extras {
        let extra = match file(path) {
            Ok(Some(extra)) => extra,
            Ok(None) => {
                out.refused += 1;
                continue;
            }
            Err(error) => {
                tracing::warn!(refusal = "precreate-list-unreadable", file = %path.display(), %error, "pipeline: extra pre-create list not read; not merged");
                out.refused += 1;
                continue;
            }
        };
        let before = held.records.len();
        held.records = merge::union(std::mem::take(&mut held.records), extra.records).0;
        let unread: Vec<Vec<u8>> = extra.unread.into_iter().filter(|bytes| !held.unread.contains(bytes)).collect();
        out.added += add(&writer, &held.records[before..], &unread);
        held.unread.extend(unread);
    }
    out.total = held.records.len();
    writer.flush_until(Instant::now() + LONG).map_err(named)?;
    Ok(out)
}

#[cfg(test)]
#[path = "stored_tests.rs"]
mod tests;
