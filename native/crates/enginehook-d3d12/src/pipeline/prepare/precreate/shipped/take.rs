//! The player's side: the shipped list becomes the first content of the pre-create
//! list ([`super::super::stored::merge_extras`]).
//!
//! Once for each list: the mark in `recipes.log` carries its checksum, so a release
//! with a new list adds what that one has more. What the player's list has already is
//! not written again, and what is made already is not made again: the walk that
//! follows is the one of every preparation.
//!
//! A variant that a draw of our runs asked for is written down as used, but
//! [`BEFORE`] days ago: the walk makes it, the player's own uses come first, and
//! after that many weeks of play in which nothing drew with it the walk leaves
//! it out, as any other.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use enginehook_cache::pipeline_logs::{KEEP_DAYS, Opened, RECIPES_FILE, Writer, today};
use enginehook_contract::refusal::Refusal;

use super::super::list::{Id, List, Record};
use super::super::{flavour, merge, stored};
use super::{Contents, Title, format};
use crate::pipeline::stage::stage_store;

/// The list was made for another build of the game.
const OTHER_BUILD: Refusal = Refusal::new("shipped-list-other-build");
/// The file is there and cannot be read.
const UNREADABLE: Refusal = Refusal::new("shipped-list-unreadable");

/// How long ago a draw of our runs counts as.
const BEFORE: u32 = KEEP_DAYS / 2;

/// The list beside the program, and the game it has to be for.
pub struct ShippedList {
    file: PathBuf,
    title: Title,
}

impl ShippedList {
    /// The list in `file`, for the title whose executable has the BLAKE3 `image_hash`.
    /// `None` when that is no hash.
    pub fn new(file: PathBuf, image_hash: &str) -> Option<Self> {
        let title = *blake3::Hash::from_hex(image_hash).ok()?.as_bytes();
        Some(Self { file, title })
    }

    /// VINT, 2027-01-01. Whether the list is for this title, whole, and was
    /// never joined into the logs of the cache folder `root`: a release with
    /// a new list prepares once more, also where the last preparation is
    /// complete. A list that cannot be taken is never waited for, or every
    /// start would prepare.
    pub fn waits(&self, root: &Path) -> bool {
        if !self.file.exists() {
            return false;
        }
        let Some(looked) = looked_at(self) else { return false };
        // The log is large and its marks are plain words in it: they are
        // looked for without reading the records.
        let held = match std::fs::read(stage_store::folder(root).join(RECIPES_FILE)) {
            Ok(log) => memchr::memmem::find(&log, looked.mark().as_bytes()).is_some(),
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        };
        if held {
            return false;
        }
        match format::read(&looked.bytes) {
            Ok(_) => true,
            Err(refusal) => {
                left(&self.file, refusal);
                false
            }
        }
    }
}

/// A list that is for this title, not unpacked yet.
pub(in crate::pipeline::prepare::precreate) struct Looked<'a> {
    file: &'a Path,
    bytes: Vec<u8>,
    checksum: u128,
}

fn left(file: &Path, refusal: Refusal) {
    tracing::warn!(refusal = refusal.name(), file = %file.display(), "pipeline: the list this version brings is not taken; the pipelines are those of earlier sessions alone");
}

/// Reads the front of the list; `None` when there is none to take, by name.
pub(in crate::pipeline::prepare::precreate) fn looked_at(list: &ShippedList) -> Option<Looked<'_>> {
    let bytes = match std::fs::read(&list.file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!("pipeline: this version brings no list of pipelines");
            return None;
        }
        Err(_) => {
            left(&list.file, UNREADABLE);
            return None;
        }
    };
    match format::head(&bytes) {
        Ok(head) if head.title == list.title => Some(Looked { file: &list.file, bytes, checksum: head.checksum }),
        Ok(_) => {
            left(&list.file, OTHER_BUILD);
            None
        }
        Err(refusal) => {
            left(&list.file, refusal);
            None
        }
    }
}

impl Looked<'_> {
    /// The mark of the finished join.
    pub(in crate::pipeline::prepare::precreate) fn mark(&self) -> String {
        format!("shipped {:032x}", self.checksum)
    }

    /// Adds what `held`, the player's list as it is in the logs just `opened`, lacks,
    /// and answers how many; `None` when nothing is to be marked: it was done
    /// before, or the list is damaged.
    pub(in crate::pipeline::prepare::precreate) fn join(&self, writer: &Writer, opened: &Opened, held: &mut List) -> Option<usize> {
        if opened.recipes.marked(&self.mark()) {
            return None;
        }
        let Contents { roots, entries, .. } = match format::read(&self.bytes) {
            Ok(contents) => contents,
            Err(refusal) => {
                left(self.file, refusal);
                return None;
            }
        };
        let listed = entries.len();
        let drawn: Vec<Record> = entries.iter().filter(|entry| entry.drawn).map(|entry| entry.record.clone()).collect();
        let records = roots.into_iter().chain(entries.into_iter().map(|entry| entry.record)).collect();
        let before = held.records.len();
        held.records = merge::union(std::mem::take(&mut held.records), records).0;
        let added = stored::add(writer, &held.records[before..], &[]);
        // A use is under the key the list has the variant by, which is another
        // one when a build of another flavour recorded it.
        let own = flavour::Roots::of(&held.records);
        let keys: HashMap<Id, u128> = held.records.iter().rev().map(|record| (own.id(record), record.id().key())).collect();
        let day = today().saturating_sub(BEFORE);
        for record in &drawn {
            let key = keys.get(&own.id(record)).copied().unwrap_or_else(|| record.id().key());
            writer.used_on(key, record.form() as u8, day);
        }
        tracing::info!(listed, added, drawn = drawn.len(), "pipeline: the list this version brings is joined");
        Some(added)
    }
}

const _: () = assert!(BEFORE > 0 && BEFORE < KEEP_DAYS);
