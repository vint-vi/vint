//! The listed pipelines the driver refused, so that no later start asks for
//! them again.
//!
//! The walk notes a recipe when the create answers `E_INVALIDARG`: the
//! description itself is refused, and the same one is refused every time.
//! So it does for one that the driver crashed or hung in, which the prepared log
//! names by driver key ([`super::known`]): the game, which asks here by recipe,
//! builds no description to look there.
//! Any other failure (memory, a lost device) says nothing about the recipe and
//! is not noted. The file is beside the marker of this build's walk
//! ([`super::super::marks`]), so other translated shaders or another root
//! derivation start without it, and its tag names the
//! driver and the replacement shaders, so a new one of either asks again.
//!
//! Only the walk reads it. The title's own create of such a pipeline goes to
//! the driver as ever.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use enginehook_cache::{Sealed, read_sealed, write_sealed};

use super::list::{Id, Record};
use crate::pipeline::{prepare::marks, stage::replace, variant::variants};

pub(in crate::pipeline) struct Refused {
    path: PathBuf,
    tag: u64,
    known: HashSet<u128>,
}

impl Refused {
    /// What earlier walks beside `marker`, on the adapter and driver
    /// `driver_tag`, noted.
    pub(in crate::pipeline) fn open(marker: &Path, driver_tag: u64) -> Self {
        let path = marker.with_extension(marks::REFUSED);
        let tag = xxhash_rust::xxh3::xxh3_64_with_seed(replace::table_bytes(), driver_tag);
        let known = match read_sealed(&path, tag) {
            Ok(Sealed::Payload(bytes)) => bytes.as_chunks::<16>().0.iter().map(|id| u128::from_le_bytes(*id)).collect(),
            Ok(Sealed::Missing | Sealed::Stale | Sealed::Corrupt) => HashSet::new(),
            Err(refusal) => {
                tracing::warn!(refusal = refusal.name(), "pipeline: list of refused pipelines not read; the driver is asked again");
                HashSet::new()
            }
        };
        Self { path, tag, known }
    }

    /// Whether an earlier walk had `id` refused.
    pub(in crate::pipeline) fn knows(&self, id: Id) -> bool {
        matches!(id, Id::Pso(recipe) if self.known.contains(&recipe))
    }

    /// Writes down what a walk had refused (`E_INVALIDARG`).
    pub(in crate::pipeline) fn add(&self, recipes: &[u128]) {
        let fresh: HashSet<u128> = recipes.iter().copied().collect();
        if fresh.is_subset(&self.known) {
            return;
        }
        let bytes: Vec<u8> = self.known.union(&fresh).flat_map(|id| id.to_le_bytes()).collect();
        if let Err(refusal) = write_sealed(&self.path, self.tag, &bytes) {
            tracing::warn!(refusal = refusal.name(), "pipeline: list of refused pipelines not written; the driver is asked again");
        }
    }
}

/// Why the walk does not open an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Left {
    Unasked,
    /// The driver refused it, or crashed in it, in an earlier walk.
    Refused,
}

impl Left {
    pub(super) fn of(record: &Record, refused: &Refused) -> Option<Self> {
        match record.id() {
            id if variants::unasked(id) => Some(Self::Unasked),
            id if refused.knows(id) => Some(Self::Refused),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "refused_tests.rs"]
mod tests;
