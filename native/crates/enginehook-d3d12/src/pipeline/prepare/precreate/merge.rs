//! Combining pre-create lists: the union of every run and machine.
//!
//! The list only grows. Lists of other machines or runs are brought in by
//! `enginehook prewarm`: every `*.pso-list` file in the folder of the old list,
//! an earlier version's list under the same header identity or a copy of another
//! machine's `recipes.log`, is read, and the records the list lacks are added to it (dedup by
//! [`super::list::Record::id`], the recipe without the name), in file-name order
//! ([`super::stored::merge_extras`]).
//!
//! What a list still names after a game update needs no rule of its own: the
//! header carries the list identity (stage keys keyed by source), a file of
//! another identity is refused by name (`precreate-list-format`, not merged), and
//! a record whose source stage is gone is a skipped entry of the walk
//! (`pipeline/precreate-skipped`), never created.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[cfg(test)]
use super::list;
use super::list::Record;

/// The extension of an extra list file beside the main one.
pub(in crate::pipeline) const EXTRA_EXT: &str = "pso-list";

/// What one merge did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Merged {
    /// Extra files found.
    pub(in crate::pipeline) extras: usize,
    /// Extra files refused (another identity or format).
    pub(in crate::pipeline) refused: usize,
    /// Records added to the main list.
    pub(in crate::pipeline) added: usize,
    /// Records in the main list after the merge.
    pub(in crate::pipeline) total: usize,
}

/// `base` followed by the records of `extra` it does not hold (by id), and
/// how many were added. The order of `base` is kept.
///
/// A pipeline another build flavour recorded on its own root signature is the
/// same one ([`super::flavour`]).
pub(in crate::pipeline) fn union(mut base: Vec<Record>, extra: Vec<Record>) -> (Vec<Record>, usize) {
    let roots = super::flavour::Roots::of(base.iter().chain(&extra));
    let mut seen: HashSet<_> = base.iter().map(|record| roots.id(record)).collect();
    let before = base.len();
    for record in extra {
        if seen.insert(roots.id(&record)) {
            base.push(record);
        }
    }
    let added = base.len() - before;
    (base, added)
}

/// The bytes of an old list file holding `records` under `identity`, one record
/// per id.
#[cfg(test)]
pub(in crate::pipeline) fn file_bytes(identity: &str, records: &[Record]) -> Vec<u8> {
    let mut bytes = list::header(identity);
    let mut seen = HashSet::new();
    for record in records {
        if seen.insert(record.id()) {
            bytes.extend_from_slice(&list::frame(&list::encode(record)));
        }
    }
    bytes
}

/// The extra list files in `dir`, by file name: `*.pso-list`.
pub(in crate::pipeline) fn extra_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == EXTRA_EXT))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}
