//! Merging small sealed packs when a cache opens.
//!
//! Every process that writes starts its own pack, so a cache that is mostly
//! filled collects one small pack per run. At open, with the kind's lock held
//! and before any pack is opened (by this crate or by DirectStorage, which is
//! only ever handed a pack by an open cache), the small ones are copied into
//! one pack and the set is renumbered.
//!
//! The new set is built beside the old one and swapped in as a folder, so a
//! crash at any point leaves the old set with the old index or the new set
//! with the new index:
//!
//! 1. `packs.new/`: the merged pack (live entries only, checksums verified,
//!    synced), a hard link per kept pack under its new id, and the new
//!    `index.bin` (temp file, synced, renamed). Nothing live is touched.
//! 2. `packs` is renamed to `packs.old`.
//! 3. `packs.new` is renamed to `packs`.
//! 4. `packs/index.bin` is renamed over `<kind>/index.bin`.
//! 5. `packs.old` is deleted.
//!
//! [`recover`] runs first at every open and finishes or undoes whatever a
//! crash left: no `packs` but a `packs.old` is step 2 alone (the old set
//! returns); an `index.bin` inside `packs` is step 3 done (the new index is
//! moved up); `packs.new` and `packs.old` beside a `packs` are leftovers.
//!
//! [`drop_dead`] runs the same way for a store whose owner says which entries
//! nobody names any more.
//!
//! A merge that cannot be built (no hard links on the volume, a folder held
//! by another program) is abandoned and counted; the cache opens on the old
//! set. Only a swap that can be neither finished nor undone is `cache-io`.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use enginehook_contract::progress::DiskWork;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use crate::checksum::checksum;
use crate::index::{Entry, Index};
use crate::key::Key;
use crate::pack::{MAX_PACKS, pack_path};
use crate::refusals::CACHE_IO;

counters! {
    pub CACHE_MERGE = "cache/merge";
    pub CACHE_MERGE_PACKS = "cache/merge-packs";
    pub CACHE_MERGE_BYTES = "cache/merge-bytes";
    pub CACHE_MERGE_DROPPED = "cache/merge-dropped";
    pub CACHE_MERGE_ABANDONED = "cache/merge-abandoned";
    pub CACHE_MERGE_RECOVERED = "cache/merge-recovered";
}

const PACKS: &str = "packs";
const NEW: &str = "packs.new";
const OLD: &str = "packs.old";
const INDEX: &str = "index.bin";

/// When a merge pays off, and how much one open may copy.
#[derive(Clone, Copy, Debug)]
pub struct MergeConfig {
    /// Merge only when at least this many packs are small.
    pub min_packs: usize,
    /// A pack up to this size is small.
    pub small_pack: u64,
    /// One open merges small packs (lowest ids first) up to this many bytes.
    pub most_bytes: u64,
}

impl MergeConfig {
    /// Never merges.
    pub const OFF: Self = Self { min_packs: usize::MAX, small_pack: 0, most_bytes: 0 };
}

impl Default for MergeConfig {
    /// Eight packs of at most 64 MiB each; at most 512 MiB copied per open
    /// (well under a second of sequential I/O on the disks this targets).
    fn default() -> Self {
        Self { min_packs: 8, small_pack: 64 << 20, most_bytes: 512 << 20 }
    }
}

/// The points a merge can be cut at; tests stop after each to stand in for a
/// crash there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// `packs.new` holds the merged pack and the links, no index yet.
    Copied,
    /// `packs.new` is complete.
    Indexed,
    /// `packs` is `packs.old`; there is no `packs`.
    Parked,
    /// The new set is `packs`, its index still inside it.
    Swapped,
    /// The new index is in place; `packs.old` remains.
    IndexMoved,
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Finishes or undoes an interrupted merge and removes its leftovers. Runs
/// at every open, under the kind's lock, before the index is read.
pub(crate) fn recover(dir: &Path) -> Result<(), Refusal> {
    let (packs, new, old) = (dir.join(PACKS), dir.join(NEW), dir.join(OLD));
    let mut recovered = false;
    if !packs.exists() && old.exists() {
        // Cut between the two folder renames: the old set and the old index
        // are whole, the new set was never live.
        fs::rename(&old, &packs).map_err(|_| CACHE_IO)?;
        recovered = true;
    }
    let moved = packs.join(INDEX);
    if moved.exists() {
        // Cut after the swap: `packs` is the new set and this is its index.
        fs::rename(&moved, dir.join(INDEX)).map_err(|_| CACHE_IO)?;
        recovered = true;
    }
    if new.exists() || old.exists() {
        remove_dir(&new).map_err(|_| CACHE_IO)?;
        remove_dir(&old).map_err(|_| CACHE_IO)?;
        recovered = true;
    }
    if recovered {
        count!(CACHE_MERGE_RECOVERED);
    }
    Ok(())
}

/// What a merge does to each existing pack.
struct Plan {
    /// Per old pack id: `Some(new id)` for a kept pack, `None` for a merged one.
    kept: Vec<Option<u16>>,
    /// The id of the merged pack in the new set.
    merged: u16,
}

/// Sizes of the packs as [`crate::pack::Packs::open`] will see them (ids
/// from 0 until one is missing).
fn sizes(packs: &Path) -> Vec<u64> {
    let mut sizes = Vec::new();
    while sizes.len() < MAX_PACKS {
        match fs::metadata(pack_path(packs, sizes.len() as u16)) {
            Ok(meta) => sizes.push(meta.len()),
            Err(_) => break,
        }
    }
    sizes
}

/// The small packs, when `cfg` says that a merge pays. `None`: no merge.
fn plan(packs: &Path, cfg: &MergeConfig) -> Option<Plan> {
    if cfg.min_packs == usize::MAX {
        return None;
    }
    let sizes = sizes(packs);
    let mut chosen = vec![false; sizes.len()];
    let (mut count, mut bytes) = (0usize, 0u64);
    for (id, &len) in sizes.iter().enumerate() {
        if len <= cfg.small_pack && bytes + len <= cfg.most_bytes {
            chosen[id] = true;
            count += 1;
            bytes += len;
        }
    }
    if count < cfg.min_packs.max(2) {
        return None;
    }
    Plan::merging(&chosen)
}

impl Plan {
    /// Puts the `chosen` packs into one; `None` when none is.
    fn merging(chosen: &[bool]) -> Option<Self> {
        let mut kept = Vec::with_capacity(chosen.len());
        let (mut next, mut merged) = (0u16, None);
        for &merge in chosen {
            if !merge {
                kept.push(Some(next));
                next += 1;
            } else {
                // The merged pack takes the place of the first pack it replaces.
                if merged.is_none() {
                    merged = Some(next);
                    next += 1;
                }
                kept.push(None);
            }
        }
        Some(Self { kept, merged: merged? })
    }
}

/// Reads one entry's stored bytes; `false` when the pack does not hold them
/// whole or the checksum differs (the entry is then left out of the new set).
fn read_entry(source: &mut File, entry: &Entry, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    enginehook_telemetry::zeroed!(CACHE_REBUILD, entry.stored_len, buf.resize(entry.stored_len as usize, 0));
    source.seek(SeekFrom::Start(entry.offset)).is_ok() && source.read_exact(buf).is_ok() && checksum(buf) == entry.checksum
}

/// Which entries of the packs that are written anew go into the new set.
type Live<'l> = &'l dyn Fn(Key) -> bool;

/// Builds the complete new set in `packs.new`: merged pack, links, index.
fn build(dir: &Path, index: &Index, plan: &Plan, live: Live<'_>, stop_after: Option<Step>) -> io::Result<Option<Index>> {
    let (packs, new) = (dir.join(PACKS), dir.join(NEW));
    fs::create_dir(&new)?;
    let mut entries: Vec<(Key, Entry)> = Vec::new();
    let mut moving: Vec<(Key, Entry)> = Vec::new();
    for (key, entry) in index.loaded() {
        match plan.kept.get(usize::from(entry.pack)) {
            Some(Some(id)) => entries.push((key, Entry { pack: *id, ..entry })),
            Some(None) if live(key) => moving.push((key, entry)),
            Some(None) => {}
            // Names a pack that is not there: it could never be read.
            None => count!(CACHE_MERGE_DROPPED),
        }
    }
    moving.sort_unstable_by_key(|(_, e)| (e.pack, e.offset));
    let file = File::create(pack_path(&new, plan.merged))?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    let mut at = 0u64;
    let mut source: Option<(u16, File)> = None;
    let mut buf = Vec::new();
    for (key, entry) in moving {
        if source.as_ref().is_none_or(|(id, _)| *id != entry.pack) {
            source = Some((entry.pack, File::open(pack_path(&packs, entry.pack))?));
        }
        let Some((_, file)) = source.as_mut() else { continue };
        if !read_entry(file, &entry, &mut buf) {
            count!(CACHE_MERGE_DROPPED);
            continue;
        }
        let disk = DiskWork::enter();
        out.write_all(&buf)?;
        drop(disk);
        entries.push((key, Entry { pack: plan.merged, offset: at, ..entry }));
        at += buf.len() as u64;
    }
    // No handle of the old set stays open across the folder renames.
    drop(source);
    let disk = DiskWork::enter();
    out.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
    drop(disk);
    for (old, id) in plan.kept.iter().enumerate() {
        if let Some(id) = id {
            fs::hard_link(pack_path(&packs, old as u16), pack_path(&new, *id))?;
        }
    }
    if stop_after == Some(Step::Copied) {
        return Ok(None);
    }
    let merged = Index::from_entries(entries.into_iter());
    merged.write(&new.join(INDEX)).map_err(|_| io::Error::other("index"))?;
    count!(CACHE_MERGE_BYTES, at);
    Ok(Some(merged))
}

/// Merges the small sealed packs of `dir` when `cfg` says it pays off and
/// returns the renumbered index, or `None` when nothing changed. `index` is
/// the index just loaded from `dir`; no pack of `dir` may be open.
/// `stop_after` cuts the work after that step (tests only: a crash there).
pub(crate) fn run(dir: &Path, index: &Index, cfg: &MergeConfig, stop_after: Option<Step>) -> Result<Option<Index>, Refusal> {
    match plan(&dir.join(PACKS), cfg) {
        Some(plan) => swap(dir, index, &plan, &|_| true, stop_after),
        None => Ok(None),
    }
}

/// Writes the packs of `dir` anew of which more than a third is entries that
/// are not `live`, or bytes that no entry names. A dead entry of another pack
/// stays readable. As [`run`]: no pack may be open.
pub(crate) fn drop_dead(dir: &Path, index: &Index, live: Live<'_>) -> Result<Option<Index>, Refusal> {
    let sizes = sizes(&dir.join(PACKS));
    let mut named = vec![0; sizes.len()];
    for (key, entry) in index.loaded() {
        if let Some(bytes) = named.get_mut(usize::from(entry.pack))
            && live(key)
        {
            *bytes += u64::from(entry.stored_len);
        }
    }
    let chosen: Vec<bool> = sizes.iter().zip(&named).map(|(size, named)| size.saturating_sub(*named) * 3 > *size).collect();
    match Plan::merging(&chosen) {
        Some(plan) => swap(dir, index, &plan, live, None),
        None => Ok(None),
    }
}

/// Builds the set of `plan` and puts it in the place of the old one.
fn swap(dir: &Path, index: &Index, plan: &Plan, live: Live<'_>, stop_after: Option<Step>) -> Result<Option<Index>, Refusal> {
    let (packs, new, old): (PathBuf, PathBuf, PathBuf) = (dir.join(PACKS), dir.join(NEW), dir.join(OLD));
    let merged = match build(dir, index, plan, live, stop_after) {
        Ok(Some(merged)) if stop_after != Some(Step::Indexed) => merged,
        Ok(_) => return Ok(None),
        Err(_) => {
            count!(CACHE_MERGE_ABANDONED);
            remove_dir(&new).map_err(|_| CACHE_IO)?;
            return Ok(None);
        }
    };
    if fs::rename(&packs, &old).is_err() {
        count!(CACHE_MERGE_ABANDONED);
        remove_dir(&new).map_err(|_| CACHE_IO)?;
        return Ok(None);
    }
    if stop_after == Some(Step::Parked) {
        return Ok(None);
    }
    if fs::rename(&new, &packs).is_err() {
        // The old set goes back; if even that fails the next open's
        // `recover` does it, and this open cannot go on.
        fs::rename(&old, &packs).map_err(|_| CACHE_IO)?;
        count!(CACHE_MERGE_ABANDONED);
        remove_dir(&new).map_err(|_| CACHE_IO)?;
        return Ok(None);
    }
    if stop_after == Some(Step::Swapped) {
        return Ok(None);
    }
    fs::rename(packs.join(INDEX), dir.join(INDEX)).map_err(|_| CACHE_IO)?;
    if stop_after == Some(Step::IndexMoved) {
        return Ok(None);
    }
    // The kept packs live on through their links; a failure here leaves a
    // folder the next open removes.
    let _ = remove_dir(&old);
    count!(CACHE_MERGE);
    count!(CACHE_MERGE_PACKS, plan.kept.iter().filter(|kept| kept.is_none()).count());
    Ok(Some(merged))
}

#[cfg(test)]
#[path = "merge/tests.rs"]
mod tests;
