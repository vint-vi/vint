//! One kind of file for all that the pipeline store writes down piece by
//! piece: a header, then checksummed records ([`crate::records`]), append only.
//!
//! ```text
//! header: [magic 8][version u32][0 u32][belongs u128][xxh3-64 of these 32 bytes]
//! record: [len u32][xxh3-64 of payload u64][payload]
//! ```
//!
//! `belongs` is a hash of what the content depends on (a driver, a translator);
//! 0 for a file that depends on nothing.
//!
//! **A cut at any byte costs the records behind it, and nothing else.** A
//! process that is killed leaves a prefix of what it wrote. A PC that stops may
//! leave the new length with zeros where the bytes had not arrived, for the last
//! records or for some between two whole ones. No record is empty, so zeros never read as one:
//! the reader steps over them, and [`LogFile::open`] cuts what is behind the
//! last whole record (`pipeline-store-tail`). What was cut is not repaired and
//! not kept: no reader could use it.
//!
//! **A file is read only under its own header.** Another magic, version or
//! `belongs` is another program's file: [`read`] says [`Found::Other`], the open
//! puts it aside under another name (`pipeline-store-old`) and starts anew. The
//! header is on the disk before the file has its name.
//!
//! One process writes a file at a time: the open refuses a second writer
//! ([`io::ErrorKind::ResourceBusy`]). Reading needs no lock.

use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::checksum::checksum;
use crate::records::{self, Log, Scan};

/// The bytes before the first record.
pub const HEADER: usize = 40;

/// What a file has to say of itself to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub magic: [u8; 8],
    pub version: u32,
    pub belongs: u128,
}

impl Header {
    fn bytes(&self) -> [u8; HEADER] {
        let mut out = [0; HEADER];
        out[..8].copy_from_slice(&self.magic);
        out[8..12].copy_from_slice(&self.version.to_le_bytes());
        out[16..32].copy_from_slice(&self.belongs.to_le_bytes());
        let sum = checksum(&out[..32]);
        out[32..].copy_from_slice(&sum.to_le_bytes());
        out
    }
}

/// What is at a path.
#[derive(Debug)]
pub enum Found {
    Missing,
    /// Nothing but zeros: a new file whose bytes never reached the disk.
    Zeroed,
    /// Another program's, or a damaged header: not read.
    Other,
    Held(Contents),
}

/// A file's bytes and where its whole records are.
#[derive(Debug, Default)]
pub struct Contents {
    bytes: Vec<u8>,
    records: Vec<Range<usize>>,
    /// Bytes between whole records that belong to none.
    pub damaged: usize,
    /// Bytes behind the last whole record.
    pub tail: usize,
    /// The tail is zeros only: a PC that stopped, not a process.
    pub zeroed: bool,
}

impl Contents {
    fn of(bytes: Vec<u8>) -> Self {
        let mut found = Vec::new();
        let Scan { end, damaged } = records::scan(&bytes, HEADER, |at, payload| found.push(at..at + payload.len()));
        let tail = bytes.len() - end;
        let zeroed = tail > 0 && bytes[end..].iter().all(|b| *b == 0);
        Self { records: found, damaged, tail, zeroed, bytes }
    }

    /// The payload of every whole record, in file order.
    pub fn payloads(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.records.iter().map(|at| &self.bytes[at.clone()])
    }

    /// The `n`th of [`Self::payloads`].
    pub fn payload(&self, n: usize) -> &[u8] {
        &self.bytes[self.records[n].clone()]
    }

    /// Where the `n`th payload begins in the file.
    pub fn start(&self, n: usize) -> u64 {
        self.records[n].start as u64
    }

    /// Whether nothing is missing between the first record and the last.
    pub fn whole(&self) -> bool {
        self.damaged == 0
    }
}

/// Reads the file at `path`. Changes nothing.
pub fn read(path: &Path, header: &Header) -> io::Result<Found> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Found::Missing),
        Err(error) => return Err(error),
    };
    Ok(if bytes.starts_with(&header.bytes()) {
        Found::Held(Contents::of(bytes))
    } else if bytes.iter().all(|b| *b == 0) {
        Found::Zeroed
    } else {
        Found::Other
    })
}

/// The writing end.
#[derive(Debug)]
pub struct LogFile {
    log: Log,
    path: PathBuf,
}

fn writer(path: &Path) -> io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    // Others may read (1), none may write, delete or rename it.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    options.open(path).map_err(|error| match error.raw_os_error() {
        // ERROR_SHARING_VIOLATION
        #[cfg(windows)]
        Some(32) => ErrorKind::ResourceBusy.into(),
        _ => error,
    })
}

impl LogFile {
    /// Opens the file at `path` for appending, made when there is none, and
    /// answers what it holds.
    pub fn open(path: &Path, header: &Header) -> io::Result<(Self, Contents)> {
        // Taken before the look: what is read stays what is there.
        let held = match writer(path) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let (mut file, contents) = match (held, read(path, header)?) {
            (Some(file), Found::Held(contents)) => (file, contents),
            (held, found) => {
                drop(held);
                if matches!(found, Found::Other) {
                    let kept = records::set_aside(path)?;
                    tracing::info!(reason = "pipeline-store-old", kept = %kept.display(), "a file of another format or for something else was put aside");
                }
                if let Some(folder) = path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                rewrite(path, header, std::iter::empty())?;
                (writer(path)?, Contents::default())
            }
        };
        if contents.damaged > 0 {
            tracing::warn!(reason = "pipeline-store-damaged", file = %path.display(), bytes = contents.damaged, "damaged records in it are left out");
        }
        let end = (contents.bytes.len().max(HEADER) - contents.tail) as u64;
        if contents.tail > 0 {
            tracing::warn!(reason = "pipeline-store-tail", file = %path.display(), bytes = contents.tail, zeroed = contents.zeroed, "it ended in a record that was not whole: cut");
            file.set_len(end)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(end))?;
        Ok((Self { log: Log::new(file, end), path: path.to_owned() }, contents))
    }

    /// Hands one record for each payload (none empty) to the system in one
    /// write: they outlive this process at once, and the PC after
    /// [`Self::sync`]. After an error the file holds what it held before.
    pub fn append<'p>(&mut self, payloads: impl IntoIterator<Item = &'p [u8]>) -> io::Result<()> {
        let mut out = Vec::new();
        for payload in payloads {
            debug_assert!(!payload.is_empty(), "an empty record reads as zeros");
            out.extend_from_slice(&records::frame(payload));
        }
        if out.is_empty() { Ok(()) } else { self.log.append(&out).map(|_| ()) }
    }

    /// Back once every record appended is on the disk.
    pub fn sync(&self) -> io::Result<()> {
        self.log.sync()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Puts a file with these records in the place of the one at `path`: whoever
/// looks finds the old one or the new one, whole. Nobody may have it open for
/// writing.
pub fn rewrite<'p>(path: &Path, header: &Header, payloads: impl IntoIterator<Item = &'p [u8]>) -> io::Result<()> {
    let mut out = header.bytes().to_vec();
    payloads.into_iter().for_each(|payload| out.extend_from_slice(&records::frame(payload)));
    records::write_atomic(path, &out)
}

/// Whether a rewrite pays: more than a third of `records` say nothing any more.
pub fn worth_rewriting(records: usize, live: usize) -> bool {
    records.saturating_sub(live) * 3 > records
}

#[cfg(test)]
#[path = "log_file/tests.rs"]
mod tests;
