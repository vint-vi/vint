//! An append-only file of checksummed records: a header the owner writes, then
//! `[len u32][xxh3-64 of payload u64][payload]`, little-endian, any number of
//! times. The lists the program adds to while the title runs are such files.
//!
//! What every such file is promised here:
//!
//! - a record that does not hold costs that record alone: the reader looks for
//!   the next whole one behind it ([`scan`]);
//! - a file is never made shorter without the file as it was kept beside it
//!   ([`open`], [`replace`]);
//! - a file whose header the owner refuses is put aside, over nothing
//!   ([`set_aside`]);
//! - a write that failed half-way leaves no half record under the next one
//!   ([`Log::append`]).
//!
//! What a payload means is the owner's: a whole record it cannot decode (a
//! newer program's) is its to carry along unread.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The bytes before a payload: its length and checksum.
pub const FRAME: usize = 12;
/// Behind a damaged record, a longer one is not looked for.
const MAX_SOUGHT: usize = 1 << 20;

/// One record as the file holds it.
pub fn frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&xxhash_rust::xxh3::xxh3_64(payload).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// What [`scan`] found besides the records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scan {
    /// The end of the last whole record: the file is good up to here, but for
    /// `damaged`.
    pub end: usize,
    /// Bytes before `end` that belong to no whole record.
    pub damaged: usize,
}

/// The payload of the whole record at `at`, at most `max` bytes long.
fn whole(bytes: &[u8], at: usize, max: usize) -> Option<&[u8]> {
    let (len, rest) = bytes.get(at..)?.split_first_chunk::<4>()?;
    let (sum, rest) = rest.split_first_chunk::<8>()?;
    let len = u32::from_le_bytes(*len) as usize;
    // No owner writes an empty record; zeroed sectors are full of them.
    if len == 0 || len > max {
        return None;
    }
    let payload = rest.get(..len)?;
    (xxhash_rust::xxh3::xxh3_64(payload) == u64::from_le_bytes(*sum)).then_some(payload)
}

/// Hands every whole record of `bytes` from `start` to `on`: the payload's
/// offset and the payload, in file order.
pub fn scan<'a>(bytes: &'a [u8], start: usize, mut on: impl FnMut(usize, &'a [u8])) -> Scan {
    let mut out = Scan { end: start, damaged: 0 };
    let mut at = start;
    loop {
        if let Some(payload) = whole(bytes, at, usize::MAX) {
            on(at + FRAME, payload);
            out.damaged += at - out.end;
            at += FRAME + payload.len();
            out.end = at;
        } else {
            // The length may be what is damaged: the next record is where one
            // holds.
            match (at + 1..bytes.len()).find(|&next| whole(bytes, next, MAX_SOUGHT).is_some()) {
                Some(next) => at = next,
                None => return out,
            }
        }
    }
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Copies the file at `path` to `<name>.before-cut`, the copy before it
/// replaced: all that one held and this one lacks is what could not be read.
fn keep_copy(path: &Path) -> io::Result<PathBuf> {
    let (part, kept) = (beside(path, ".before-cut.tmp"), beside(path, ".before-cut"));
    if let Err(error) = std::fs::copy(path, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    std::fs::rename(&part, &kept)?;
    Ok(kept)
}

/// Renames the file at `path` to `<name>.old`, or the first of `.old2`,
/// `.old3`, ... that is free: it may be a newer program's.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let mut to = beside(path, ".old");
    let mut n = 2;
    while to.try_exists()? {
        to = beside(path, &format!(".old{n}"));
        n += 1;
    }
    std::fs::rename(path, &to)?;
    Ok(to)
}

/// Writes `bytes` to `path` through `<name>.tmp`: written, synced, then
/// renamed over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    enginehook_contract::durable::replace(&beside(path, ".tmp"), path, &[bytes])
}

/// [`write_atomic`] over a file that is kept as it was (`<name>.before-cut`).
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.try_exists()? {
        keep_copy(path)?;
    }
    write_atomic(path, bytes)
}

/// A file [`Log`] can take a failed write back from.
pub trait Tail: Write {
    /// Makes the file `len` bytes long and writes on from there.
    fn cut(&mut self, len: u64) -> io::Result<()>;
}

impl Tail for File {
    fn cut(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)?;
        self.seek(SeekFrom::Start(len)).map(|_| ())
    }
}

/// The writing end of a record file.
#[derive(Debug)]
pub struct Log<F = File> {
    file: F,
    end: u64,
    /// A failed write could not be taken back: nothing is written any more.
    broken: bool,
}

impl<F: Tail> Log<F> {
    /// Writes on at `end`, where `file` stands.
    pub fn new(file: F, end: u64) -> Self {
        Self { file, end, broken: false }
    }

    /// Appends whole records; answers where they start. After an error the
    /// file holds what it held before, and a later append may succeed.
    pub fn append(&mut self, records: &[u8]) -> io::Result<u64> {
        if self.broken {
            return Err(io::Error::other("an earlier failed write could not be taken back"));
        }
        let at = self.end;
        if let Err(error) = self.file.write_all(records).and_then(|()| self.file.flush()) {
            self.broken = self.file.cut(at).is_err();
            return Err(error);
        }
        self.end += records.len() as u64;
        Ok(at)
    }
}

impl Log<File> {
    /// Back once everything appended is on the disk: what a PC that stops
    /// leaves of a later append is behind it.
    pub fn sync(&self) -> io::Result<()> {
        let _disk = enginehook_contract::progress::DiskWork::enter();
        self.file.sync_data()
    }
}

/// Opens the file at `path` for appending. `end` is what [`scan`] answered for
/// it; `None` when its header is not `header`, or there is no file: what is
/// there is put aside and the file starts anew.
///
/// Bytes behind `end` are a record cut short: they go, once the file is kept.
/// When it cannot be kept they stay, and the records go on behind them.
pub fn open(path: &Path, header: &[u8], end: Option<u64>) -> io::Result<Log> {
    let len = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
    };
    let Some(end) = end else {
        if len > 0 {
            let kept = set_aside(path)?;
            tracing::info!(kept = %kept.display(), "record file of another format or identity put aside");
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        let mut log = Log::new(file, 0);
        log.append(header)?;
        return Ok(log);
    };
    if len < end {
        return Err(io::Error::other("the file became shorter since it was read"));
    }
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut at = len;
    if len > end {
        match keep_copy(path) {
            Ok(kept) => {
                tracing::warn!(refusal = "record-file-torn", bytes = len - end, kept = %kept.display(), "record file ended in a record cut short: removed, the file as it was is kept");
                file.set_len(end)?;
                at = end;
            }
            Err(error) => {
                tracing::warn!(refusal = "record-file-not-kept", file = %path.display(), %error, "record file ends in a record cut short and cannot be copied: left as it is, new records go behind it");
            }
        }
    }
    file.seek(SeekFrom::Start(at))?;
    Ok(Log::new(file, at))
}

#[cfg(test)]
#[path = "records/tests.rs"]
mod tests;
