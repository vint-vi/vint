//! The generations of a kind: one folder per identity, side by side.
//!
//! The first identity of a kind lives in `<root>/<kind>` (every store written
//! before generations existed is one). A build that asks another identity
//! while that folder is taken gets `<root>/<kind>-<16 hex of the identity>`:
//! it never clears, reads or indexes the folder of the other one, and a
//! return to the earlier identity finds its folder as it was left. Opening
//! costs the plain folder's `cache.toml` and the order file, whatever the
//! number of generations; lookups see the opened folder only.
//!
//! `<root>/<kind>.recent` (sealed) lists the folders, last used first. It is
//! rewritten only when another generation than the last one is opened. It
//! decides what [`evict`] may remove, never what is served.
//!
//! Two things remove a generation. [`evict`] keeps the converted game data
//! (`assets`, `pieces`) within a room after a finished fill. [`remove_old`]
//! takes every generation but one, when the player asks. An open, a partial
//! fill or a killed run never removes one.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use enginehook_contract::refusal::Refusal;

use crate::manifest::{Identity, read_identity};
use crate::refusals::{CACHE_IO, CACHE_NO_CURRENT};
use crate::sealed::{Sealed, read_sealed, write_sealed};

/// The order file's tag: this layout of its text (one folder name a line).
const TAG: u64 = 1;
/// The suffix of a generation being removed: renamed first, so a cut removal
/// never leaves half a generation under a name an open would use.
const DOOMED: &str = ".evicted";

/// What an [`evict`] removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Evicted {
    pub generations: usize,
    pub bytes: u64,
}

/// What the generations of a kind hold ([`measure`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// Bytes of the generation in use.
    pub current: u64,
    /// The others, and their bytes.
    pub old: usize,
    pub old_bytes: u64,
}

/// The side folder's name for `identity`.
fn side_name(kind: &str, identity: &Identity) -> String {
    let mut text = Vec::new();
    for field in [&identity.image_hash, &identity.producer, &identity.producer_version] {
        text.extend_from_slice(&(field.len() as u64).to_le_bytes());
        text.extend_from_slice(field.as_bytes());
    }
    format!("{kind}-{:016x}", crate::checksum::checksum(&text))
}

/// Whether `name` is a folder of `kind`: the plain one or a side one.
fn is_generation(kind: &str, name: &str) -> bool {
    name == kind
        || name
            .strip_prefix(kind)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The folder that holds, or would hold, `kind` for `identity` under `root`.
/// Creates and changes nothing. The plain folder when it names `identity`, or
/// when no generation can claim it (absent, or no readable manifest proves
/// its entries) and `identity` has no side folder; else the side folder.
pub fn kind_dir(root: &Path, kind: &str, identity: &Identity) -> Result<PathBuf, Refusal> {
    let plain = root.join(kind);
    let holder = read_identity(&plain)?;
    if holder.as_ref() == Some(identity) {
        return Ok(plain);
    }
    let side = root.join(side_name(kind, identity));
    Ok(if holder.is_some() || side.exists() { side } else { plain })
}

/// The folder of `kind` whose manifest names `identity`; `None` when there is
/// none. Creates and changes nothing.
pub fn current_dir(root: &Path, kind: &str, identity: &Identity) -> Result<Option<PathBuf>, Refusal> {
    let dir = kind_dir(root, kind, identity)?;
    Ok((read_identity(&dir)?.as_ref() == Some(identity)).then_some(dir))
}

fn order_path(root: &Path, kind: &str) -> PathBuf {
    root.join(format!("{kind}.recent"))
}

fn recorded(root: &Path, kind: &str) -> Result<Vec<String>, Refusal> {
    Ok(match read_sealed(&order_path(root, kind), TAG)? {
        Sealed::Payload(bytes) => {
            String::from_utf8_lossy(&bytes).lines().filter(|name| is_generation(kind, name)).map(str::to_owned).collect()
        }
        Sealed::Missing | Sealed::Stale | Sealed::Corrupt => Vec::new(),
    })
}

/// Every generation folder of `kind` on disk, last used first: the recorded
/// order, then any folder it does not name (written before the order file
/// existed, or the file was lost) by its own write time, newest first.
fn by_use(root: &Path, kind: &str) -> Result<Vec<String>, Refusal> {
    let mut on_disk: Vec<(String, SystemTime)> = Vec::new();
    for entry in fs::read_dir(root).map_err(|_| CACHE_IO)? {
        let entry = entry.map_err(|_| CACHE_IO)?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        if !is_generation(kind, &name) {
            continue;
        }
        let meta = entry.metadata().map_err(|_| CACHE_IO)?;
        if meta.is_dir() {
            on_disk.push((name, meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
        }
    }
    on_disk.sort_by_key(|(_, written)| std::cmp::Reverse(*written));
    let mut order = recorded(root, kind)?;
    order.retain(|name| on_disk.iter().any(|(have, _)| have == name));
    for (name, _) in on_disk {
        if !order.contains(&name) {
            order.push(name);
        }
    }
    Ok(order)
}

/// Records `dir` as the last used generation of `kind`. One small read when
/// it already was.
pub(crate) fn note_use(root: &Path, kind: &str, dir: &Path) -> Result<(), Refusal> {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else { return Err(CACHE_IO) };
    if recorded(root, kind)?.first().is_some_and(|last| last == name) {
        return Ok(());
    }
    let mut order = by_use(root, kind)?;
    order.retain(|have| have != name);
    order.insert(0, name.to_owned());
    write_sealed(&order_path(root, kind), TAG, order.join("\n").as_bytes())
}

/// The bytes of every file under `dir`.
fn size(dir: &Path) -> Result<u64, Refusal> {
    let mut total = 0;
    for entry in fs::read_dir(dir).map_err(|_| CACHE_IO)? {
        let entry = entry.map_err(|_| CACHE_IO)?;
        let meta = entry.metadata().map_err(|_| CACHE_IO)?;
        total += if meta.is_dir() { size(&entry.path())? } else { meta.len() };
    }
    Ok(total)
}

/// Removes what a cut removal left.
fn finish_removals(root: &Path, kind: &str) -> Result<(), Refusal> {
    for entry in fs::read_dir(root).map_err(|_| CACHE_IO)? {
        let entry = entry.map_err(|_| CACHE_IO)?;
        if entry.file_name().to_str().and_then(|n| n.strip_suffix(DOOMED)).is_some_and(|n| is_generation(kind, n)) {
            fs::remove_dir_all(entry.path()).map_err(|_| CACHE_IO)?;
        }
    }
    Ok(())
}

/// Removes old generations of `kind`, after a finished fill of `identity`'s.
/// The generation of `identity` and the one used just before it always stay.
/// Of the others, from the last used to the oldest, one stays while all the
/// generations beside `identity`'s hold at most `percent` of its bytes. Call
/// under the kind's lock, and only when `identity`'s generation is complete:
/// its size is the measure.
pub(crate) fn evict(root: &Path, kind: &str, identity: &Identity, percent: u64) -> Result<Evicted, Refusal> {
    let mut done = Evicted::default();
    let dir = kind_dir(root, kind, identity)?;
    if read_identity(&dir)?.as_ref() != Some(identity) {
        return Ok(done);
    }
    note_use(root, kind, &dir)?;
    finish_removals(root, kind)?;
    let order = by_use(root, kind)?;
    if order.len() <= 2 {
        return Ok(done);
    }
    let room = u128::from(size(&dir)?) * u128::from(percent) / 100;
    let mut beside = u128::from(size(&root.join(&order[1]))?);
    for name in &order[2..] {
        let path = root.join(name);
        let bytes = size(&path)?;
        if beside + u128::from(bytes) <= room {
            beside += u128::from(bytes);
            continue;
        }
        remove(root, name)?;
        done.generations += 1;
        done.bytes += bytes;
    }
    Ok(done)
}

fn remove(root: &Path, name: &str) -> Result<(), Refusal> {
    let doomed = root.join(format!("{name}{DOOMED}"));
    fs::rename(root.join(name), &doomed).map_err(|_| CACHE_IO)?;
    fs::remove_dir_all(&doomed).map_err(|_| CACHE_IO)
}

/// The generations of `kind` beside the one of `identity`, which must be
/// there: without it nothing proves which ones are old
/// (`cache-no-current-generation`).
fn beside(root: &Path, kind: &str, identity: &Identity) -> Result<(PathBuf, Vec<String>), Refusal> {
    let dir = current_dir(root, kind, identity)?.ok_or(CACHE_NO_CURRENT)?;
    let mut others = by_use(root, kind)?;
    others.retain(|name| root.join(name) != dir);
    Ok((dir, others))
}

/// The bytes of `identity`'s generation of `kind` and of all the others.
/// Changes nothing and takes no lock.
pub fn measure(root: &Path, kind: &str, identity: &Identity) -> Result<Held, Refusal> {
    let (dir, others) = beside(root, kind, identity)?;
    let mut held = Held { current: size(&dir)?, old: others.len(), old_bytes: 0 };
    for name in others {
        held.old_bytes += size(&root.join(name))?;
    }
    Ok(held)
}

/// A kind's lock, held without its store open: no process has or gets the
/// kind open while it lives.
pub struct KindLock<'a> {
    root: &'a Path,
    kind: &'a str,
    _file: fs::File,
}

impl<'a> KindLock<'a> {
    /// `cache-in-use` while any process has the kind open.
    pub fn take(root: &'a Path, kind: &'a str) -> Result<Self, Refusal> {
        Ok(Self { root, kind, _file: crate::lock_kind(root, kind)? })
    }
}

/// Removes every generation of the locked kind but `identity`'s, which must
/// be there (`cache-no-current-generation`, nothing removed).
pub fn remove_old(lock: &KindLock<'_>, identity: &Identity) -> Result<Evicted, Refusal> {
    let (root, kind) = (lock.root, lock.kind);
    let (_, others) = beside(root, kind, identity)?;
    finish_removals(root, kind)?;
    let mut done = Evicted::default();
    for name in others {
        let bytes = size(&root.join(&name))?;
        remove(root, &name)?;
        done.generations += 1;
        done.bytes += bytes;
    }
    Ok(done)
}

/// What every generation of a kind takes, for a kind no program reads any
/// more. Changes nothing and takes no lock.
pub fn measure_all(root: &Path, kind: &str) -> Result<Evicted, Refusal> {
    if !root.is_dir() {
        return Ok(Evicted::default());
    }
    let mut all = Evicted::default();
    for name in by_use(root, kind)? {
        all.generations += 1;
        all.bytes += size(&root.join(name))?;
    }
    Ok(all)
}

/// Removes every generation of the locked kind and the record of their order.
pub fn remove_all(lock: &KindLock<'_>) -> Result<Evicted, Refusal> {
    let (root, kind) = (lock.root, lock.kind);
    finish_removals(root, kind)?;
    let mut done = Evicted::default();
    for name in by_use(root, kind)? {
        let bytes = size(&root.join(&name))?;
        remove(root, &name)?;
        done.generations += 1;
        done.bytes += bytes;
    }
    match fs::remove_file(order_path(root, kind)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(CACHE_IO),
        _ => Ok(done),
    }
}

#[cfg(test)]
#[path = "generation/tests.rs"]
mod tests;
