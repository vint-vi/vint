//! How many entries the driver's own cache files of our name hold, for the
//! end of `enginehook prewarm` and for the launcher. Reads only.
//!
//! The AMD driver keeps a table in RAM for each of the two files of an
//! application name (code, and a second set of records). It holds
//! [`INDEX_ENTRIES`] entries in [`INDEX_BYTES`] and doubles at each power of
//! two; seen at the first step, assumed after it.
//!
//! A file is a header, then the entries one after the other: `NTRY`, the
//! entry's number, where it ends, its hashes, its packed bytes. After the last
//! comes `FOTR` with the number of entries: the count here is checked against
//! it (297 of 297 files on the development PC agree). Another layout is
//! refused by name, never counted as none.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use enginehook_contract::refusal::Refusal;

/// Entries of one file its table holds before it doubles.
const INDEX_ENTRIES: usize = 65_536;
/// Entries of one file that are no reason to start afresh: the list a release
/// brings fills about 70,000 in an empty cache, so a new one needs the second
/// table too and would free nothing.
pub const FULL_ENTRIES: usize = 2 * INDEX_ENTRIES;
/// The table's bytes until then.
const INDEX_BYTES: u64 = 128 << 20;
/// A file could not be read, or is of another layout.
pub const DRIVER_CACHE_UNREAD: Refusal = Refusal::new("driver-cache-files-unread");
/// A cache made afresh holds more than [`FULL_ENTRIES`] entries in a file.
pub const DRIVER_CACHE_OVER: Refusal = Refusal::new("driver-cache-over-index");

/// Bytes before the first entry.
const HEADER: u64 = 56;
const MARK: [u8; 4] = *b"NTRY";
const FOOTER: [u8; 4] = *b"FOTR";

/// One of the driver's files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverFile {
    pub name: String,
    pub entries: usize,
}

impl DriverFile {
    pub fn over(&self) -> bool {
        self.entries > FULL_ENTRIES
    }

    /// What its table takes above that of [`FULL_ENTRIES`]: what a new cache frees.
    pub fn extra_ram(&self) -> u64 {
        (self.entries.div_ceil(INDEX_ENTRIES).next_power_of_two().max(2) as u64 - 2) * INDEX_BYTES
    }
}

/// The entries of the file at `path`; `stop` ends it early, as an error.
fn entries_of(path: &Path, stop: &AtomicBool) -> io::Result<usize> {
    use std::os::windows::fs::FileExt as _;
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let (mut at, mut entries) = (HEADER, 0);
    let mut head = [0u8; 20];
    while at + head.len() as u64 <= size {
        if stop.load(Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if file.seek_read(&mut head, at)? != head.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let word = |from: usize| u64::from_le_bytes(head[from..from + 8].try_into().expect("eight bytes"));
        // Zeros: a file the driver has not finished yet.
        if head[..4] == [0; 4] || head[..4] == FOOTER && word(4) == entries as u64 {
            break;
        }
        let end = word(12);
        if head[..4] != MARK || end <= at || end > size {
            return Err(io::ErrorKind::InvalidData.into());
        }
        (at, entries) = (end, entries + 1);
    }
    Ok(entries)
}

/// The files in `dir` whose name begins with `key`, by name.
#[cfg_attr(not(feature = "amd"), allow(dead_code))]
fn files_of(dir: &Path, key: &str, stop: &AtomicBool) -> io::Result<Vec<DriverFile>> {
    let listing = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        listing => listing?,
    };
    let mut files = Vec::new();
    for entry in listing {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let mut parts = name.split('.');
        if parts.next().is_some_and(|first| first.eq_ignore_ascii_case(key)) && parts.next_back() == Some("parc") {
            files.push(DriverFile { entries: entries_of(&entry.path(), stop)?, name });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

/// The driver's files of the name the cache folder `root` is prepared under.
/// None in a flavour without an application name, or before the first
/// preparation. No device is needed. The files are open while this runs: it
/// must not overlap a start of the game, whose driver opens them.
///
/// Refusal: `driver-cache-files-unread`.
#[cfg(feature = "amd")]
pub fn driver_files(root: &Path, stop: &AtomicBool) -> Result<Vec<DriverFile>, Refusal> {
    use crate::driver_cache::{dxc_cache, game_name, name_hash};
    let generation = super::old_sets::libraries(root)?.map(|dir| super::epoch::read(&dir)).transpose().map_err(|_| DRIVER_CACHE_UNREAD)?;
    let (Some(generation), Some(dir)) = (generation.flatten(), dxc_cache()) else { return Ok(Vec::new()) };
    files_of(&dir, &format!("{:08x}", name_hash(&game_name(&generation))), stop).map_err(|error| {
        if error.kind() != io::ErrorKind::Interrupted {
            tracing::warn!(%error, "pipeline: the driver's cache files not counted");
        }
        DRIVER_CACHE_UNREAD
    })
}

/// None: this flavour's device has no application name.
#[cfg(not(feature = "amd"))]
pub fn driver_files(_root: &Path, _stop: &AtomicBool) -> Result<Vec<DriverFile>, Refusal> {
    Ok(Vec::new())
}

#[cfg(test)]
#[path = "tests/driver_files.rs"]
mod tests;
