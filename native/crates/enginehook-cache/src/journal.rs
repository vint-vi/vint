//! The index journal `index.journal`: an append-only log of index records
//! written after `index.bin`, so a batch of new entries costs its own bytes
//! instead of a rewrite of the whole index.
//!
//! Layout: a 32-byte header (`EHCJRNL\0`, version, reserved, the body checksum
//! of the `index.bin` it extends, a checksum of the header), then fixed-size
//! records: the 48-byte index record followed by its XXH3 checksum.
//!
//! Order contract (the writer's): pack bytes are written and synced first,
//! then the records naming them are appended and synced. A record is
//! therefore never durable before its pack bytes. A crash can only tear the
//! last append; [`scan`] stops at the first record whose checksum fails and
//! [`Journal::open`] cuts the file there.
//!
//! A journal names the `index.bin` it extends. After a compaction (`index.bin`
//! rewritten, then the journal replaced by an empty one naming the new file)
//! a crash between the two steps leaves a journal naming the old `index.bin`:
//! its records are already inside the new one and it is ignored.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use enginehook_contract::progress::DiskWork;

use crate::checksum::checksum;
use crate::index::RECORD_LEN;

pub const MAGIC: [u8; 8] = *b"EHCJRNL\0";
pub const VERSION: u32 = 1;
pub const HEADER_LEN: usize = 32;
/// One record: the index record and its checksum.
pub const RECORD: usize = RECORD_LEN + 8;

pub(crate) fn path_for(index_path: &Path) -> PathBuf {
    index_path.with_extension("journal")
}

fn header(base: u64) -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[..8].copy_from_slice(&MAGIC);
    h[8..12].copy_from_slice(&VERSION.to_le_bytes());
    h[16..24].copy_from_slice(&base.to_le_bytes());
    let sum = checksum(&h[..24]);
    h[24..].copy_from_slice(&sum.to_le_bytes());
    h
}

/// Appends the journal form of one 48-byte index record to `out`.
pub(crate) fn push_record(record: &[u8], out: &mut Vec<u8>) {
    debug_assert_eq!(record.len(), RECORD_LEN);
    out.extend_from_slice(record);
    out.extend_from_slice(&checksum(record).to_le_bytes());
}

/// Calls `f` with the index record of every valid journal record of `bytes`
/// that extends the `index.bin` whose body checksum is `base`. `None`: the
/// journal is absent-looking (short, wrong magic/version/checksum) or names
/// another `index.bin`; nothing is replayed. `Some((valid_len, records))`
/// otherwise: the torn tail past `valid_len` is not replayed.
pub(crate) fn scan(bytes: &[u8], base: u64, mut f: impl FnMut(&[u8])) -> Option<(u64, usize)> {
    if bytes.len() < HEADER_LEN || bytes[..HEADER_LEN] != header(base) {
        return None;
    }
    let mut records = 0;
    for rec in bytes[HEADER_LEN..].chunks_exact(RECORD) {
        let (body, sum) = rec.split_at(RECORD_LEN);
        if checksum(body).to_le_bytes() != sum {
            break;
        }
        f(body);
        records += 1;
    }
    Some(((HEADER_LEN + records * RECORD) as u64, records))
}

pub(crate) struct Journal {
    file: File,
    /// Length of the valid part: where the next append lands.
    len: u64,
    records: usize,
    /// The last append failed part-way: the next one cuts the file at `len`.
    torn: bool,
}

impl Journal {
    /// Opens the journal extending the `index.bin` with body checksum `base`:
    /// valid records are kept (a torn tail is cut), anything else (absent,
    /// stale, damaged header) is replaced by an empty journal.
    pub fn open(path: &Path, base: u64) -> io::Result<Self> {
        if let Ok(bytes) = std::fs::read(path)
            && let Some((len, records)) = scan(&bytes, base, |_| {})
        {
            let file = OpenOptions::new().write(true).open(path)?;
            if bytes.len() as u64 != len {
                file.set_len(len)?;
                file.sync_all()?;
            }
            return Ok(Self { file, len, records, torn: false });
        }
        Self::create(path, base)
    }

    fn create(path: &Path, base: u64) -> io::Result<Self> {
        let tmp = path.with_extension("journal.tmp");
        enginehook_contract::durable::replace(&tmp, path, &[&header(base)])?;
        let file = OpenOptions::new().write(true).open(path)?;
        Ok(Self { file, len: HEADER_LEN as u64, records: 0, torn: false })
    }

    /// Records held (valid at open plus appended since).
    pub fn records(&self) -> usize {
        self.records
    }

    /// Appends `records` (whole journal records, see [`push_record`]) and
    /// makes them durable. The caller has synced the pack bytes they name.
    pub fn append(&mut self, records: &[u8]) -> io::Result<()> {
        debug_assert_eq!(records.len() % RECORD, 0);
        let _disk = DiskWork::enter();
        let result = (|| {
            if self.torn {
                self.file.set_len(self.len)?;
            }
            self.file.seek(SeekFrom::Start(self.len))?;
            self.file.write_all(records)?;
            self.file.sync_data()
        })();
        match result {
            Ok(()) => {
                self.len += records.len() as u64;
                self.records += records.len() / RECORD;
                self.torn = false;
                Ok(())
            }
            Err(e) => {
                self.torn = true;
                Err(e)
            }
        }
    }

    /// Empties the journal and makes it extend the new `index.bin` (body
    /// checksum `base`), after that file was written. A crash part-way leaves
    /// an empty or half-written header: the journal is then ignored, which is
    /// right, since `index.bin` already holds every record.
    pub fn reset(&mut self, base: u64) -> io::Result<()> {
        let _disk = DiskWork::enter();
        self.torn = true;
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(base))?;
        self.file.sync_all()?;
        self.len = HEADER_LEN as u64;
        self.records = 0;
        self.torn = false;
        Ok(())
    }
}

#[cfg(test)]
#[path = "journal/tests.rs"]
mod tests;
