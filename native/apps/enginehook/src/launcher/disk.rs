//! The room on the cache's drive, against what the first conversion needs.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use enginehook_adapter::dstorage::texture_store::stamp;
use enginehook_host::layout;

const GB: u64 = 1 << 30;
/// The converted game data.
const CONVERSION: u64 = 190 * GB;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Room {
    /// The game's files were converted by this version: nothing big is left.
    pub converted: bool,
    /// Bytes of the conversion there already (it was interrupted).
    pub stored: u64,
    /// Bytes free on the drive, when it says so.
    pub free: Option<u64>,
}

impl Room {
    pub fn of(cache: &Path) -> Room {
        let store = cache.join(layout::CONVERTED);
        // The textures are converted last but for the shaders.
        let converted = stamp::store_dir(&store).is_ok_and(|d| d.join(stamp::STAMP).is_file());
        let files = walkdir::WalkDir::new(&store).into_iter().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file());
        let stored = if converted { 0 } else { files.map(|m| m.len()).sum() };
        Room { converted, stored, free: free(cache) }
    }

    /// Bytes the conversion still needs.
    pub fn needed(self) -> u64 {
        if self.converted { 0 } else { CONVERSION.saturating_sub(self.stored) }
    }

    pub fn is_short(self) -> bool {
        self.free.is_some_and(|free| free < self.needed())
    }

    /// What the Play page says.
    pub fn text(self) -> String {
        if self.converted {
            return "The game's files are converted. Later starts skip that work.".to_owned();
        }
        let free = self.free.map_or_else(|| "an unknown amount of".to_owned(), |f| format!("{} GB", f / GB));
        let more = if self.stored >= GB { " more" } else { "" };
        format!("The conversion needs about {} GB{more} on the cache's drive, which has {free} free.", self.needed().div_ceil(GB))
    }
}

/// Free bytes for this user where `path` is, or will be made.
fn free(path: &Path) -> Option<u64> {
    let there = path.ancestors().find(|p| p.is_dir())?;
    let wide: Vec<u16> = there.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a terminated path and one output.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_is_asked_only_before_the_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let room = Room::of(&dir.path().join("not/made/yet"));
        assert!(!room.converted && room.stored == 0 && room.free.is_some());
        let short = Room { converted: false, stored: 0, free: Some(50 * GB) };
        assert!(short.is_short());
        assert_eq!(short.text(), "The conversion needs about 190 GB on the cache's drive, which has 50 GB free.");
        let half = Room { stored: 150 * GB, ..short };
        assert!(!half.is_short() && half.text().contains("about 40 GB more"), "{}", half.text());
        assert!(!Room { converted: true, ..short }.is_short());
    }
}
