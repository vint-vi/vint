//! Migration of the earlier index-and-packs layout into the store.
//!
//! The converted bytes of the old layout are the same bytes the store holds:
//! same key, same stored payload, same XXH3 checksum, same kind and raw
//! length. Only the container differs, so the prewarm copies every live
//! payload verbatim (no decode, no reconversion) instead of converting
//! the title's assets again.
//!
//! The old packs are read sequentially in large windows, in pack and offset
//! order. Each payload's checksum is verified as it is copied; a mismatch
//! stops the migration with `cache-entry-corrupt` and the old files stay.
//! Payloads go through the store's own coalesced writer, which checkpoints as
//! usual. The old files are removed only after the final manifest is written.
//! An interrupted migration restarts from the checkpoint: keys already in
//! the store are skipped and the old files are still there.

use std::fs::{self, File};
use std::path::Path;
use std::time::Instant;

use enginehook_contract::progress::{Signal, note};
use enginehook_contract::refusal::Refusal;

use super::AssetStore;
use crate::checksum::checksum;
use crate::index::{Entry, Index};
use crate::key::Key;
use crate::pack::{pack_path, read_some};
use crate::refusals::{CACHE_ENTRY_CORRUPT, CACHE_IO, CACHE_PACK_MISSING};

/// One read of the old packs covers at most this much (a single larger
/// payload is read alone).
const WINDOW: u64 = 32 << 20;
/// Progress is reported every this many copied bytes.
const REPORT_EVERY: u64 = 2 << 30;

/// What the migration tells its caller (the prewarm prints it).
#[derive(Clone, Copy, Debug)]
pub enum Migrate {
    /// `units` payloads of `bytes` stored bytes are about to be copied.
    Begin { units: usize, bytes: u64 },
    /// So much is copied so far.
    Copied { units: usize, bytes: u64 },
    /// Everything is in the store and the old files are removed.
    Done { units: usize, bytes: u64, secs: f64 },
}

/// Removes the old layout's files. Failures are ignored: leftovers are
/// harmless to the store and the next prewarm removes them.
pub(super) fn remove_old_layout(dir: &Path) {
    for f in ["index.bin", "index.journal", "index.bin.tmp"] {
        let _ = fs::remove_file(dir.join(f));
    }
    let _ = fs::remove_dir_all(dir.join("packs"));
}

/// Reads exactly `buf.len()` bytes at `off`; the end of file is a payload the
/// index names but the pack does not hold.
fn read_window(file: &File, buf: &mut [u8], off: u64) -> Result<(), Refusal> {
    let mut done = 0;
    while done < buf.len() {
        match read_some(file, &mut buf[done..], off + done as u64) {
            Ok(0) => return Err(CACHE_ENTRY_CORRUPT),
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(CACHE_IO),
        }
    }
    Ok(())
}

impl AssetStore {
    /// Copies every live payload of the old layout in this store's folder
    /// that the store does not hold yet, writes the final manifest, then
    /// removes the old files.
    pub(super) fn migrate(&self, on: &dyn Fn(Migrate)) -> Result<(), Refusal> {
        let began = Instant::now();
        let index = Index::load(&self.dir.join("index.bin"))?;
        let mut todo: Vec<(Key, Entry)> = index.loaded().filter(|(k, _)| !self.contains(*k)).collect();
        todo.sort_unstable_by_key(|(_, e)| (e.pack, e.offset));
        let total: u64 = todo.iter().map(|(_, e)| u64::from(e.stored_len)).sum();
        on(Migrate::Begin { units: todo.len(), bytes: total });

        let packs = self.dir.join("packs");
        let mut open: Option<(u16, File)> = None;
        let mut window: Vec<u8> = Vec::new();
        let (mut units, mut bytes, mut reported) = (0usize, 0u64, 0u64);
        let mut i = 0;
        while i < todo.len() {
            let (pack, start) = (todo[i].1.pack, todo[i].1.offset);
            let mut end = start;
            let mut j = i;
            while j < todo.len() && todo[j].1.pack == pack {
                let e = &todo[j].1;
                let upto = e.offset + u64::from(e.stored_len);
                if j > i && upto.max(end) - start > WINDOW {
                    break;
                }
                end = end.max(upto);
                j += 1;
            }
            if open.as_ref().map(|(p, _)| *p) != Some(pack) {
                let file = File::open(pack_path(&packs, pack)).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound { CACHE_PACK_MISSING } else { CACHE_IO }
                })?;
                open = Some((pack, file));
            }
            let Some((_, file)) = open.as_ref() else { return Err(CACHE_IO) };
            window.clear();
            enginehook_telemetry::zeroed!(CACHE_REBUILD, end - start, window.resize((end - start) as usize, 0));
            read_window(file, &mut window, start)?;
            note(Signal::Convert);
            for (key, e) in &todo[i..j] {
                let at = (e.offset - start) as usize;
                let payload = &window[at..at + e.stored_len as usize];
                if checksum(payload) != e.checksum {
                    return Err(CACHE_ENTRY_CORRUPT);
                }
                self.put_wait(*key, e.kind, e.raw_len, payload.to_vec())?;
                units += 1;
                bytes += u64::from(e.stored_len);
            }
            if bytes - reported >= REPORT_EVERY {
                reported = bytes;
                on(Migrate::Copied { units, bytes });
            }
            i = j;
        }
        drop(open);
        self.finish()?;
        remove_old_layout(&self.dir);
        on(Migrate::Done { units, bytes, secs: began.elapsed().as_secs_f64() });
        Ok(())
    }
}

#[cfg(test)]
#[path = "migrate/tests.rs"]
mod tests;
