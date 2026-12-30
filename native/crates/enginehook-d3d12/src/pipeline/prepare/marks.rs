//! What says that the pipelines are prepared, in files: one mark per adapter
//! and build, and the driver each adapter had.
//!
//! The compiled code of every pipeline is in the driver's own cache
//! ([`super::epoch`]); nothing here holds any of it. A finished walk
//! ([`super::precreate`]) leaves its mark, `<adapter>-<16 hex of the walk
//! key>.walked`: sealed with the adapter and the driver version, it holds what
//! the walk covered (the walk key of `super::disk`, the derivation code, the
//! screen effects left out). So two builds used in turn both find theirs, and a
//! mark of another driver, build or choice is none. Beside it, by the same
//! name: what the driver refused (`.refused`), what a walk has in the making
//! (`.attempts`), what it had no room for (`.unmade`).
//!
//! `<adapter>.driver` says which driver an adapter had when its cache was last
//! used: another one now, and the cache starts afresh ([`other_driver`]).
//!
//! Earlier versions kept a pipeline library per build here (`.psolib`, with
//! `.held` and `.prepared`): no longer read, but for the driver version in their
//! seal while there is no `.driver` file yet. They stay until the player deletes
//! the files of other builds ([`super::old_sets`], [`remove_old`]).

use std::io;
use std::path::{Path, PathBuf};

use enginehook_cache::{Sealed, read_sealed, sealed_tag, write_sealed};
use enginehook_contract::refusal::Refusal;

use super::precreate::unmade::UNMADE;

const WALKED: &str = "walked";
// Only a complete walk with no pipeline records can write this suffix.
// Earlier marks have no such proof and still need a link in the prepared log.
const EMPTY_WALK: &[u8] = b"empty-pipeline-walk = 1\n";
/// The file that says what the driver refused ([`super::precreate`]).
pub(in crate::pipeline) const REFUSED: &str = "refused";
/// The pipelines a walk has in the making ([`super::precreate`]).
pub(in crate::pipeline) const ATTEMPTS: &str = "attempts";
const DRIVER: &str = "driver";
/// What this version writes for a build.
const OURS: [&str; 4] = [WALKED, REFUSED, ATTEMPTS, UNMADE];
/// What earlier versions wrote beside those.
const LIBRARY: &str = "psolib";
const EARLIER: [&str; 3] = [LIBRARY, "held", "prepared"];

fn named(refusal: Refusal) -> io::Error {
    io::Error::other(refusal.name())
}

/// The mark of one build on one adapter, for one choice of what is prepared.
#[derive(Clone, Debug)]
pub(in crate::pipeline) struct Mark {
    path: PathBuf,
    /// The adapter and its driver.
    tag: u64,
    covers: String,
}

/// What a mark says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum State {
    /// A walk over the whole list finished for just this.
    Finished,
    /// The whole list contained no pipeline recipes, including derived ones.
    FinishedEmpty,
    /// VINT, 2026-12-30. Only the screen effects differ. Play can
    /// translate those forms, but the walk did not prepare their PSOs.
    OtherEffects { empty: bool },
    /// None did, or the last one that began did not end.
    None,
    OtherDriver,
    /// Finished for something else (`covers`).
    OtherInputs,
}

impl Mark {
    /// The mark of the build `walk_key` in `dir` on the adapter whose files
    /// begin with `adapter`, sealed with `tag`. `inputs`: what a walk covers
    /// beyond the walk key.
    pub(in crate::pipeline) fn of(dir: &Path, adapter: &str, tag: u64, walk_key: &str, inputs: &str) -> Self {
        Self { path: own(dir, adapter, walk_key), tag, covers: format!("walk = {walk_key}\n{inputs}") }
    }

    /// The file; the others of the same walk are beside it, by their extension.
    pub(in crate::pipeline) fn path(&self) -> &Path {
        &self.path
    }

    /// The adapter and its driver.
    pub(in crate::pipeline) fn tag(&self) -> u64 {
        self.tag
    }

    /// When the walk ended whose mark is there, whatever it covered.
    pub(in crate::pipeline) fn written(&self) -> Option<std::time::SystemTime> {
        std::fs::metadata(&self.path).and_then(|file| file.modified()).ok()
    }

    pub(in crate::pipeline) fn state(&self) -> Result<State, Refusal> {
        self.state_with(read_sealed)
    }

    // VINT, 2026-12-30. The status command supplies a non-repairing reader.
    pub(super) fn state_with(&self, read: fn(&Path, u64) -> Result<Sealed, Refusal>) -> Result<State, Refusal> {
        // The seal first: `read_sealed` takes a foreign file away.
        match sealed_tag(&self.path)? {
            None => return Ok(State::None),
            Some(tag) if tag != self.tag => return Ok(State::OtherDriver),
            Some(_) => {}
        }
        Ok(match read(&self.path, self.tag)? {
            Sealed::Payload(bytes) if bytes == self.covers.as_bytes() => State::Finished,
            Sealed::Payload(bytes) if bytes.strip_prefix(self.covers.as_bytes()) == Some(EMPTY_WALK) => State::FinishedEmpty,
            Sealed::Payload(bytes) => self.other_inputs(&bytes),
            Sealed::Missing | Sealed::Stale | Sealed::Corrupt => State::None,
        })
    }

    /// Accept only a canonical mask after the same full walk key and
    /// derivation revision. Unknown or extra fields still require a walk.
    fn other_inputs(&self, bytes: &[u8]) -> State {
        let (body, empty) = bytes.strip_suffix(EMPTY_WALK).map_or((bytes, false), |b| (b, true));
        if let Some((base, _)) = self.covers.rsplit_once("\nleft_out = ")
            && base.contains("\nderive = ")
            && let Ok(text) = std::str::from_utf8(body)
            && let Some((prefix, mask)) = text.rsplit_once("\nleft_out = ")
            && prefix == base
            && let Some(mask) = mask.strip_suffix('\n')
            && let Ok(bits) = mask.parse::<u8>()
            && bits.to_string() == mask
            && super::super::Effects::from_bits(bits).bits() == bits
        {
            return State::OtherEffects { empty };
        }
        State::OtherInputs
    }

    /// Whether what is listed is prepared, as far as this file goes. One that
    /// cannot be read says no.
    pub(in crate::pipeline) fn finished(&self) -> bool {
        matches!(self.state(), Ok(State::Finished | State::FinishedEmpty))
    }

    /// A walk over the whole list begins: until it ends, nothing is prepared.
    pub(in crate::pipeline) fn begin(&self) -> io::Result<()> {
        gone(&self.path)
    }

    /// A first installation can have shaders but no recipes to link yet.
    pub(super) fn finish_empty(&self) -> io::Result<()> {
        let payload = [self.covers.as_bytes(), EMPTY_WALK].concat();
        write_sealed(&self.path, self.tag, &payload).map_err(named)
    }

    /// That walk ended.
    pub(in crate::pipeline) fn finish(&self) -> io::Result<()> {
        write_sealed(&self.path, self.tag, self.covers.as_bytes()).map_err(named)
    }
}

fn gone(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn own(dir: &Path, adapter: &str, walk_key: &str) -> PathBuf {
    let build = walk_key.get(..16).unwrap_or(walk_key);
    dir.join(format!("{adapter}-{build}.{WALKED}"))
}

/// The adapter part of a file's stem.
fn adapter_of(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((adapter, build)) if build.len() == 16 && build.bytes().all(|b| b.is_ascii_hexdigit()) => adapter,
        _ => stem,
    }
}

/// The files of `dir` with one of `extensions`: path, stem and extension.
fn on_disk(dir: &Path, extensions: &[&'static str]) -> io::Result<Vec<(PathBuf, String, &'static str)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(extension) = extensions.iter().find(|x| path.extension().is_some_and(|have| have == **x)) else { continue };
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) {
            found.push((path, stem, *extension));
        }
    }
    Ok(found)
}

/// Whether the cache in `dir` was last used by `adapter` under another driver
/// than `tag`'s. Without a file that says so: no. The seals alone are read:
/// nothing is taken away.
pub(in crate::pipeline) fn other_driver(dir: &Path, adapter: &str, tag: u64) -> io::Result<bool> {
    let path = dir.join(format!("{adapter}.{DRIVER}"));
    if path.exists() {
        return Ok(sealed_tag(&path).map_err(named)?.is_some_and(|was| was != tag));
    }
    // A cache of an earlier version: its libraries carry the driver, and one of
    // this driver is enough.
    let mut other = false;
    for (path, stem, _) in on_disk(dir, &[LIBRARY])? {
        if adapter_of(&stem) == adapter && let Some(was) = sealed_tag(&path).map_err(named)? {
            if was == tag {
                return Ok(false);
            }
            other = true;
        }
    }
    Ok(other)
}

/// Writes down that `adapter` uses the cache in `dir` under the driver of
/// `tag`.
pub(in crate::pipeline) fn note_driver(dir: &Path, adapter: &str, tag: u64) -> io::Result<()> {
    let path = dir.join(format!("{adapter}.{DRIVER}"));
    if sealed_tag(&path).map_err(named)? == Some(tag) {
        return Ok(());
    }
    write_sealed(&path, tag, &[]).map_err(named)
}

/// Takes every mark of `dir` away with the files beside it, whatever the adapter
/// and build: the driver cache they speak of is another one now.
pub(in crate::pipeline) fn remove_all(dir: &Path) -> io::Result<()> {
    on_disk(dir, &OURS)?.iter().try_for_each(|(path, ..)| gone(path))
}

/// The files in `dir` of the build `walk_key`, then those of other builds and
/// earlier versions, each with its stem and bytes. An adapter without a mark of
/// this build is left out: nothing says that its files are old.
pub(in crate::pipeline) fn sets(dir: &Path, walk_key: &str) -> io::Result<[Vec<(PathBuf, String, u64)>; 2]> {
    let every: Vec<&'static str> = OURS.into_iter().chain(EARLIER).collect();
    let mut sets = [Vec::new(), Vec::new()];
    for (path, stem, extension) in on_disk(dir, &every)? {
        let own = own(dir, adapter_of(&stem), walk_key);
        if !matches!(sealed_tag(&own), Ok(Some(_))) {
            continue;
        }
        let current = OURS.contains(&extension) && own.file_stem().is_some_and(|own| own == stem.as_str());
        let bytes = std::fs::metadata(&path).map_or(0, |file| file.len());
        sets[usize::from(!current)].push((path, stem, bytes));
    }
    Ok(sets)
}

/// Removes the files of builds other than `walk_key` ([`sets`]); answers the
/// bytes freed.
pub(in crate::pipeline) fn remove_old(dir: &Path, walk_key: &str) -> io::Result<u64> {
    let [_, old] = sets(dir, walk_key)?;
    let mut freed = 0;
    for (path, _, bytes) in old {
        gone(&path)?;
        freed += bytes;
    }
    Ok(freed)
}

#[cfg(test)]
#[path = "tests/marks.rs"]
mod tests;
