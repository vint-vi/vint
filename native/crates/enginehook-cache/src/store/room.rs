//! The room on the store's volume: what a conversion needs before it starts,
//! and the writer's stop before the disk is full.
//!
//! The writer never takes the last bytes: it keeps room for the manifests it
//! still has to write, so what it wrote is always recorded. Short of that it
//! writes a checkpoint first, whose dead ranges may be room enough
//! ([`super::reuse`]); then it refuses by name (`cache-disk-full`) and the
//! next open goes on from the checkpoint.

use std::io;
use std::path::Path;

use enginehook_contract::refusal::Refusal;

use super::{AssetStore, CHECKPOINT_BYTES, Pace, Writer};
use crate::refusals::{CACHE_DISK_FULL, CACHE_IO};
use crate::table::REC;

/// Kept free beside the manifests: other programs write too.
const SPARE: u64 = 64 << 20;
/// Manifests that may be on the disk at once beyond those there: the next
/// checkpoint beside the last, the final one and its copy.
const MANIFESTS: u64 = 3;

/// Free bytes the caller may use on the volume of `dir`.
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Result<u64, Refusal> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is a NUL-terminated path that outlives the call; `free` is a valid out pointer.
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(windows_core::PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.map_err(|_| CACHE_IO)?;
    Ok(free)
}

#[cfg(not(windows))]
pub fn free_space(_dir: &Path) -> Result<u64, Refusal> {
    Ok(u64::MAX)
}

/// The refusal of a failed write.
pub(crate) fn refusal(error: &io::Error) -> Refusal {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => CACHE_DISK_FULL,
        _ => CACHE_IO,
    }
}

impl AssetStore {
    /// Free bytes the volume must have before a conversion that writes about
    /// `new` payload bytes and supersedes `freed` stored ones, for a store of
    /// `entries` in the end (pure).
    pub fn room_for(new: u64, freed: u64, entries: u64) -> u64 {
        let grows = if freed < Pace::default().worth {
            new
        } else {
            // What dies is room only after the next checkpoint, and a part of
            // it in ranges too short.
            let kept = new.saturating_sub(freed - freed / 10);
            new.min((kept + CHECKPOINT_BYTES).max(2 * CHECKPOINT_BYTES))
        };
        grows + MANIFESTS * entries * REC as u64 + SPARE
    }
}

impl Writer {
    /// Whether the file may grow by a chunk, or by one payload of `len` bytes.
    fn has_room(&self, len: u64) -> bool {
        let entries = (self.shared.base.len() + self.shared.fresh.read().len()) as u64;
        let need = len.max(self.pace.chunk as u64) + MANIFESTS * entries * REC as u64 + self.pace.spare();
        // A volume that does not tell its room fails by the write itself.
        self.free().is_none_or(|free| free >= need)
    }

    fn free(&self) -> Option<u64> {
        #[cfg(test)]
        if let Some(capacity) = self.pace.capacity {
            return Some(capacity.saturating_sub(self.spot.end));
        }
        free_space(&self.dir).ok()
    }

    /// Makes sure of a place for `len` bytes, with nothing buffered and the
    /// next write at the file's end.
    pub(super) fn find_room(&mut self, len: u64) -> Result<(), Refusal> {
        if self.has_room(len) {
            return Ok(());
        }
        // Soon after another checkpoint little has died since: no use in
        // writing one manifest after the other for the last ranges.
        let worth = !self.checkpointed || self.since_checkpoint >= self.pace.checkpoint / 16;
        self.manifest(false)?;
        if worth && self.spot.moves_on(0, len) {
            self.spot.move_on(len);
            return Ok(());
        }
        Err(CACHE_DISK_FULL)
    }
}

impl Pace {
    fn spare(&self) -> u64 {
        #[cfg(test)]
        if self.capacity.is_some() {
            return 0;
        }
        SPARE
    }
}

#[cfg(test)]
#[path = "room/tests.rs"]
mod tests;
