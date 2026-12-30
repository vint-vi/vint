//! The measuring build's record of every range the allocator hands out and
//! takes back (`alloc-trace.bin`), to compute offline how much heap memory
//! another block size or another split of the pools would hold for the same
//! play (`tests_replay`): one run answers for every candidate.
//!
//! [`RECORD`] bytes a record, little endian: time in ms, then pool, operation
//! and alignment, the size in 256-byte units, and the place (block and
//! offset), which names a live range. A range is recorded after it was taken
//! and before it is given back, so the records of one place stay in order
//! whichever thread writes them. Written only when the file is named, which
//! the `telemetry-memory` build does.

use std::io::Write as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// Bytes of one record.
pub const RECORD: usize = 20;
/// Records kept before a write to the file.
const BATCH: usize = 4096;
/// Set in the pool byte of a heap of its own.
pub const DEDICATED: u8 = 0x80;

/// One operation on a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub ms: u32,
    /// [`super::heaps::pool_index`], with [`DEDICATED`].
    pub pool: u8,
    pub taken: bool,
    pub align_log2: u8,
    pub units: u32,
    /// Names the range while it lives.
    pub place: u64,
}

impl Event {
    pub fn encode(&self) -> [u8; RECORD] {
        let mut out = [0; RECORD];
        out[0..4].copy_from_slice(&self.ms.to_le_bytes());
        (out[4], out[5], out[6]) = (self.pool, u8::from(self.taken), self.align_log2);
        out[8..12].copy_from_slice(&self.units.to_le_bytes());
        out[12..20].copy_from_slice(&self.place.to_le_bytes());
        out
    }

    #[cfg(test)]
    pub fn decode(record: &[u8; RECORD]) -> Self {
        let word = |at: usize| u32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
        Self {
            ms: word(0),
            pool: record[4],
            taken: record[5] != 0,
            align_log2: record[6],
            units: word(8),
            place: u64::from(word(12)) | u64::from(word(16)) << 32,
        }
    }
}

struct Writer {
    file: std::fs::File,
    batch: Vec<u8>,
    start: Instant,
}

static WRITER: OnceLock<Mutex<Writer>> = OnceLock::new();

/// Names the file, and `heaps-made.tsv` beside it; once, before the device is
/// made.
pub fn set_file(path: &Path) {
    super::made_log::set_file(&path.with_file_name("heaps-made.tsv"));
    let Ok(file) = std::fs::File::create(path) else { return };
    let batch = Vec::with_capacity(BATCH * RECORD);
    let _ = WRITER.set(Mutex::new(Writer { file, batch, start: Instant::now() }));
}

/// Records one operation, when the file is named. The reserve's own empty
/// blocks are not in it.
#[inline]
pub(super) fn record(pool: u8, taken: bool, size: u64, align: u64, place: u64) {
    if !enginehook_telemetry::enabled() {
        return;
    }
    let Some(writer) = WRITER.get() else { return };
    let mut w = writer.lock().unwrap_or_else(PoisonError::into_inner);
    let event = Event {
        ms: w.start.elapsed().as_millis() as u32,
        pool,
        taken,
        align_log2: align.max(1).trailing_zeros() as u8,
        units: size.div_ceil(256) as u32,
        place,
    };
    w.batch.extend_from_slice(&event.encode());
    if w.batch.len() >= BATCH * RECORD {
        let Writer { file, batch, .. } = &mut *w;
        let _ = file.write_all(batch);
        batch.clear();
    }
}
