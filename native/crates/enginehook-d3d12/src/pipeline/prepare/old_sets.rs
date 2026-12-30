//! The translated shaders of other builds, for the launcher: what they take
//! on disk, and their removal when the player asks. Nothing else removes them.
//!
//! A set is one of the shader store ([`super::super::stage::stage_store`]), and with it the
//! pipeline files of other builds and versions ([`super::marks`]). Every set
//! but this build's is old; the stages it shares with this build's stay. So is
//! each folder of the `shaders` kind, which earlier versions wrote: whole
//! sets of their own, which this one does not read. The list of pipelines they
//! kept goes with them, once it is imported ([`super::old_places`]).
//!
//! The name of this build's set holds facts the device reports (vendor,
//! AGS, its extension bits, whether its driver is RADV and its point samplers
//! cut). A process without a device, as the launcher, does not know them, and
//! without them it would name a set no run uses.
//! So a run writes them down when it opens the store ([`note_device`]), one
//! line per flavour of the program, and they are read here. Without the line,
//! or when there is no set of the resulting name, nothing is old and
//! nothing is deleted.

use std::path::{Path, PathBuf};

use enginehook_cache::{CACHE_IO, KindLock, Sealed, current_dir, measure_all, read_sealed, remove_all, sets, write_sealed};
use enginehook_contract::refusal::Refusal;

use super::disk::{library_identity, stage_set, walk_key};
use super::super::stage::translate::{self, Device};
use super::super::{prepare::{marks, old_places}, stage::stage_store};

/// The device facts the last run opened the store under.
const FILE: &str = "shaders.device";
const TAG: u64 = 1;
/// The kind of the sets that earlier versions wrote.
const EARLIER: &str = "shaders";
/// No run of this flavour has opened the store yet.
const DEVICE_UNKNOWN: Refusal = Refusal::new("shader-sets-device-unknown");

/// What the translated shaders take on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShaderSets {
    /// Bytes of the set this program uses.
    pub current: u64,
    /// The other sets.
    pub old: usize,
    /// There is an imported list of pipelines of an earlier version.
    pub old_list: bool,
    /// The bytes of what is old.
    pub old_bytes: u64,
}

fn decode(line: &str) -> Option<(&str, Device)> {
    let mut parts = line.split('\t');
    let flavour = parts.next()?;
    let mut number = || parts.next()?.parse::<u32>().ok();
    let device = (number()?, number()? != 0, number()?, number()? != 0, number()? != 0);
    (parts.next().is_none()).then_some((flavour, device))
}

fn text(root: &Path) -> Result<String, Refusal> {
    Ok(match read_sealed(&root.join(FILE), TAG)? {
        Sealed::Payload(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Sealed::Missing | Sealed::Stale | Sealed::Corrupt => String::new(),
    })
}

fn noted(root: &Path, flavour: &str) -> Result<Device, Refusal> {
    text(root)?.lines().filter_map(decode).find(|(of, _)| *of == flavour).map(|(_, device)| device).ok_or(DEVICE_UNKNOWN)
}

fn note(root: &Path, flavour: &str, (vendor, ags, bits, radv, cut): Device) -> Result<(), Refusal> {
    let had = text(root)?;
    let mut lines: Vec<String> = had.lines().filter(|l| decode(l).is_some_and(|(of, _)| of != flavour)).map(str::to_owned).collect();
    lines.push(format!("{flavour}\t{vendor}\t{}\t{bits}\t{}\t{}", u32::from(ags), u32::from(radv), u32::from(cut)));
    let now = lines.join("\n");
    if now == had { Ok(()) } else { write_sealed(&root.join(FILE), TAG, now.as_bytes()) }
}

/// Writes down the device facts this process's store is opened under. A
/// failure is logged: only the launcher's button needs the file.
pub(in crate::pipeline) fn note_device(root: &Path) {
    let Some(device) = translate::host_device() else { return };
    if let Err(refusal) = note(root, crate::gpu_build::FLAVOUR, device) {
        tracing::warn!(refusal = refusal.name(), "pipeline: the device of the shader set not written down");
    }
}

/// Makes [`stage_set`] the one a run on this PC has.
fn know_device(root: &Path) -> Result<(), Refusal> {
    if translate::host_device().is_none() {
        let (vendor, ags, bits, radv, cut) = device_of(root)?;
        translate::set_host_device(vendor, ags, bits, radv, cut);
    }
    Ok(())
}

/// The device facts the last run of this flavour opened the store under `root`
/// with. Refusals: `shader-sets-device-unknown`, `cache-io`.
pub(in crate::pipeline) fn device_of(root: &Path) -> Result<Device, Refusal> {
    noted(root, crate::gpu_build::FLAVOUR)
}

/// The pipelines' folder when it is this format's.
pub(in crate::pipeline) fn libraries(root: &Path) -> Result<Option<PathBuf>, Refusal> {
    current_dir(root, "pipelines", &library_identity())
}

/// What the sets of the cache folder `root` take. Changes nothing on disk.
///
/// Refusals: `shader-sets-device-unknown`, `cache-no-current-generation` (this
/// build has no set yet), `cache-io`.
pub fn shader_sets(root: &Path) -> Result<ShaderSets, Refusal> {
    know_device(root)?;
    sets_of(root, stage_set(), &walk_key())
}

/// The prepared logs of driver caches that are gone; none while the
/// generation of the present one is not known.
fn prepared(root: &Path) -> Result<old_places::Files, Refusal> {
    let generation = libraries(root)?.map(|dir| super::epoch::read(&dir)).transpose().map_err(|_| CACHE_IO)?.flatten();
    generation.map_or(Ok(Vec::new()), |generation| old_places::prepared(root, &generation))
}

fn sets_of(root: &Path, set: u128, walk_key: &str) -> Result<ShaderSets, Refusal> {
    let held = sets::weigh(&stage_store::folder(root), set)?;
    let earlier = measure_all(root, EARLIER)?;
    let mut sets = ShaderSets { current: held.current, old: held.old + earlier.generations, old_list: false, old_bytes: held.old_bytes + earlier.bytes };
    if let Some(dir) = libraries(root)? {
        let [own, old] = marks::sets(&dir, walk_key).map_err(|_| CACHE_IO)?;
        sets.current += own.iter().map(|(.., bytes)| bytes).sum::<u64>();
        let builds: std::collections::HashSet<&str> = old.iter().map(|(_, stem, _)| stem.as_str()).collect();
        sets.old = sets.old.max(builds.len());
        sets.old_bytes += old.iter().map(|(.., bytes)| bytes).sum::<u64>();
    }
    let lists = old_places::lists(root)?;
    sets.old_list = !lists.is_empty();
    sets.old_bytes += old_places::bytes(&lists) + old_places::bytes(&prepared(root)?);
    Ok(sets)
}

/// Deletes the sets of other builds and answers the bytes freed. This
/// build's set, the pipeline logs, a list that is not imported yet, the driver's cache
/// and the converted game data are not touched.
///
/// Refusals, with nothing deleted: those of [`shader_sets`], and
/// `cache-in-use` while a process has the shaders open. `cache-io`: a file
/// could not be deleted; those before it are gone.
pub fn delete_old_shader_sets(root: &Path) -> Result<u64, Refusal> {
    know_device(root)?;
    delete_of(root, stage_set(), &walk_key())
}

fn delete_of(root: &Path, set: u128, walk_key: &str) -> Result<u64, Refusal> {
    // Before the lock: it would make the folder.
    sets_of(root, set, walk_key)?;
    // An earlier version that runs has this one; a run of this one the store's.
    let lock = KindLock::take(root, EARLIER)?;
    let mut gone = sets::delete_others(&stage_store::folder(root), set)?;
    gone += remove_all(&lock)?.bytes;
    if let Some(dir) = libraries(root)? {
        gone += marks::remove_old(&dir, walk_key).map_err(|_| CACHE_IO)?;
    }
    for (path, bytes) in old_places::lists(root)?.into_iter().chain(prepared(root)?) {
        std::fs::remove_file(path).map_err(|_| CACHE_IO)?;
        gone += bytes;
    }
    Ok(gone)
}

#[cfg(test)]
#[path = "tests/old_sets.rs"]
mod tests;
