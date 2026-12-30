//! The listed pipelines a walk could not make although nothing is wrong with
//! them ([`super::SKIP_DRIVER_FAILED`]: as a rule no memory, with many workers
//! compiling), and what the end of a walk writes down.
//!
//! The walk asks for them once more itself, one at a time. What fails then too
//! is left out: the walk ends, and its file (beside its other notes) names
//! them. The next launch is not prepared and walks just those ([`Kind::Rest`]).
//! As long as each such walk makes some, the next goes on; once one makes none
//! they are the title's, which asks the driver when it needs them, until a walk
//! over the whole list leaves others. So a pipeline that never fits does not
//! prepare at every launch.
//!
//! A walk whose device was lost writes nothing: it is not finished, and the
//! next launch walks the whole list.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use enginehook_cache::{Sealed, read_sealed, write_sealed};

use super::list::{Id, Record};

/// The file's extension.
pub(in crate::pipeline) const UNMADE: &str = "unmade";
/// The tag of the file: this layout of its bytes.
const TAG: u64 = 1;

/// What a walk goes over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The first entries only (`--limit`): never finished.
    Limited,
    /// The whole list.
    Whole,
    /// What the walk before left out; the rest of the list is prepared.
    Rest(HashSet<u128>),
}

impl Kind {
    /// The entries of `records` this walk goes over, with every root.
    pub(super) fn of(&self, records: Vec<Record>) -> Vec<Record> {
        let Kind::Rest(rest) = self else { return records };
        let wanted = |record: &Record| match record.id() {
            Id::Root(_) => true,
            Id::Pso(recipe) => rest.contains(&recipe),
        };
        records.into_iter().filter(wanted).collect()
    }
}

/// How a walk ended.
pub(super) struct Ended<'a> {
    /// The device was lost.
    pub(super) lost: bool,
    /// The recipes that failed twice.
    pub(super) unmade: &'a [u128],
}

/// What the file says: whether the next launch asks for them, and which.
fn read(path: &Path) -> Option<(bool, HashSet<u128>)> {
    match read_sealed(path, TAG) {
        Ok(Sealed::Payload(bytes)) => {
            let (due, ids) = bytes.split_first()?;
            Some((*due != 0, ids.as_chunks::<16>().0.iter().map(|id| u128::from_le_bytes(*id)).collect()))
        }
        _ => None,
    }
}

fn path_of(beside: &Path) -> PathBuf {
    beside.with_extension(UNMADE)
}

/// VINT, 2026-12-30. A status check must never remove an unreadable note.
/// A damaged list cannot certify that every requested pipeline is prepared.
pub(in crate::pipeline) fn pending_on_disk(beside: &Path) -> bool {
    match enginehook_cache::inspect_sealed(&path_of(beside), TAG) {
        Ok(Sealed::Missing) => false,
        Ok(Sealed::Payload(bytes)) => bytes.first() != Some(&0) || bytes.len() % 16 != 1,
        _ => true,
    }
}

/// The pipelines the next launch asks for again, if the walk that wrote its
/// notes `beside` left some.
pub(in crate::pipeline) fn due(beside: &Path) -> Option<HashSet<u128>> {
    read(&path_of(beside)).filter(|(due, _)| *due).map(|(_, ids)| ids)
}

/// Writes down the end of a walk of `kind`, whose notes are `beside`: what it
/// could not make, then, for a whole one, that it finished (`finished`).
/// Answers how many pipelines are left out, or `None` when the walk is not
/// finished: `--limit`, or a lost device.
pub(super) fn end(beside: &Path, kind: &Kind, ended: &Ended<'_>, finished: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<Option<usize>> {
    if ended.lost || *kind == Kind::Limited {
        return Ok(None);
    }
    let path = path_of(beside);
    let left: HashSet<u128> = ended.unmade.iter().copied().collect();
    if left.is_empty() {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    } else {
        let due = match kind {
            Kind::Rest(asked) => left.len() < asked.len(),
            _ => read(&path).is_none_or(|(due, before)| due || !left.is_subset(&before)),
        };
        let bytes: Vec<u8> = std::iter::once(u8::from(due)).chain(left.iter().flat_map(|id| id.to_le_bytes())).collect();
        write_sealed(&path, TAG, &bytes).map_err(|refusal| std::io::Error::other(refusal.name()))?;
    }
    if *kind == Kind::Whole {
        finished()?;
    }
    Ok(Some(left.len()))
}

#[cfg(test)]
#[path = "unmade_tests.rs"]
mod tests;
