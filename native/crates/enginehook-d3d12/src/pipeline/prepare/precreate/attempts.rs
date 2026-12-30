//! Which pipelines a walk is making right now, on disk, for the process that
//! started it: when the driver ends or holds the walking process, the entries
//! that were begun and not ended are the suspects.
//!
//! The file is beside the marker of the walk ([`super::super::marks`]): a header with the
//! process id, then one record for each begin, each question to the driver (with
//! the driver key of the finished description) and each end, appended in one
//! write each. The system keeps what was written when the process dies. Three
//! writes of 33 bytes beside a driver create cost nothing that shows.
//!
//! Many workers walk at once, so a crash leaves several suspects. The next walk
//! asks those first and one at a time ([`Attempts::begin`]): a second crash then
//! names exactly one, which [`super::super::preparation`] writes into the prepared
//! log under its driver key ([`super::known`]). A walk that ends takes the file away.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::list::{Id, Record};
use crate::pipeline::make::driver_key::DriverKey;
use crate::pipeline::prepare::marks::ATTEMPTS;

const MAGIC: [u8; 12] = *b"eh-attempts2";
const HEADER: usize = MAGIC.len() + 4;
/// The kind, the recipe, the driver key ([`ASKED`]) or zeros.
const RECORD: usize = 33;
const BEGUN: u8 = b'>';
const ASKED: u8 = b'?';
const ENDED: u8 = b'<';

/// The file of the walk whose marker is `marker`.
pub(in crate::pipeline) fn path_of(marker: &Path) -> PathBuf {
    marker.with_extension(ATTEMPTS)
}

/// A pipeline that was begun and did not end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Open {
    pub(in crate::pipeline) recipe: u128,
    /// Its driver key, once the driver was asked for it.
    pub(in crate::pipeline) key: Option<DriverKey>,
}

/// The process whose walk wrote `bytes`, and what it began and did not end, in
/// the order it began. A cut last record says nothing.
fn read(bytes: &[u8]) -> Option<(u32, Vec<Open>)> {
    let (header, records) = bytes.split_first_chunk::<HEADER>()?;
    let pid = u32::from_le_bytes(*header.strip_prefix(&MAGIC)?.first_chunk()?);
    let mut open: Vec<Open> = Vec::new();
    for record in records.as_chunks::<RECORD>().0 {
        let number = |at: usize| u128::from_le_bytes(record[at..at + 16].try_into().expect("sixteen bytes"));
        let recipe = number(1);
        match record[0] {
            BEGUN => open.push(Open { recipe, key: None }),
            ASKED => open.iter_mut().filter(|at| at.recipe == recipe).for_each(|at| at.key = Some(DriverKey(number(17)))),
            _ => open.retain(|at| at.recipe != recipe),
        }
    }
    Some((pid, open))
}

/// What the walk of process `pid` beside `marker` began and did not end; nothing
/// when the file is another process's or there is none.
pub(in crate::pipeline) fn unfinished(marker: &Path, pid: u32) -> Vec<Open> {
    let bytes = std::fs::read(path_of(marker)).unwrap_or_default();
    read(&bytes).filter(|(of, _)| *of == pid).map(|(_, open)| open).unwrap_or_default()
}

thread_local! {
    /// The recipe this thread of the walk is at.
    static NOW: Cell<Option<u128>> = const { Cell::new(None) };
}

/// The file of this process's walk.
pub(in crate::pipeline) struct Attempts {
    path: PathBuf,
    file: File,
    /// What the walk before this one left unended.
    suspects: Vec<Open>,
}

impl Attempts {
    /// Starts the file of the walk whose marker is `marker`.
    pub(in crate::pipeline) fn begin(marker: &Path) -> io::Result<Self> {
        let path = path_of(marker);
        let suspects = std::fs::read(&path).ok().and_then(|bytes| read(&bytes)).map(|(_, open)| open).unwrap_or_default();
        let mut header = MAGIC.to_vec();
        header.extend_from_slice(&std::process::id().to_le_bytes());
        std::fs::write(&path, header)?;
        // Append: every record lands whole at the end, whatever thread writes it.
        let file = OpenOptions::new().append(true).open(&path)?;
        Ok(Self { path, file, suspects })
    }

    /// Whether the walk before this one ended while it made `id`.
    fn suspects(&self, id: Id) -> bool {
        matches!(id, Id::Pso(recipe) if self.suspects.iter().any(|open| open.recipe == recipe))
    }

    /// This thread begins with `id`.
    pub(super) fn begun(&self, id: Id) {
        NOW.set(if let Id::Pso(recipe) = id { Some(recipe) } else { None });
        self.write(BEGUN, 0);
    }

    /// This thread asks the driver for `key`, the description of what it began.
    pub(super) fn asked(&self, key: &DriverKey) {
        self.write(ASKED, key.0);
    }

    /// This thread is done with what it began.
    pub(super) fn ended(&self) {
        self.write(ENDED, 0);
        NOW.set(None);
    }

    fn write(&self, kind: u8, key: u128) {
        let Some(recipe) = NOW.get() else { return };
        let mut record = [kind; RECORD];
        record[1..17].copy_from_slice(&recipe.to_le_bytes());
        record[17..].copy_from_slice(&key.to_le_bytes());
        if let Err(error) = (&self.file).write_all(&record) {
            enginehook_telemetry::once! {
                tracing::warn!(%error, "pipeline: the pipelines in the making are not written down; a crash of the driver names none");
            }
        }
    }

    /// The walk reached its end: nothing is suspected any more.
    pub(super) fn done(self) {
        let Self { path, file, .. } = self;
        drop(file);
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::warn!(%error, "pipeline: the finished walk's list of attempts not removed");
        }
    }
}

/// The entries the walk before this one ended in, and the others.
pub(super) fn suspects_apart<'r>(entries: Vec<&'r Record>, attempts: Option<&Attempts>) -> (Vec<&'r Record>, Vec<&'r Record>) {
    entries.into_iter().partition(|record| attempts.is_some_and(|attempts| attempts.suspects(record.id())))
}

#[cfg(test)]
#[path = "attempts_tests.rs"]
mod tests;
