//! The graphics driver's cache of our pipelines, for the Play page: when a
//! file of it is past what a new one would need
//! (`enginehook_d3d12::pipeline::driver_files`), a button offers to make it
//! afresh. Nothing starts by itself.
//!
//! Counting opens the driver's files, and the driver of a game that starts
//! must find them free. So a start first ends the count and waits until its
//! file is closed ([`release`]).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use enginehook_d3d12::pipeline::{self, DriverFile};
use enginehook_host::layout;

/// A count has to end.
static STOP: AtomicBool = AtomicBool::new(false);
/// Held while a count has a file open.
static OPEN: Mutex<()> = Mutex::new(());

/// What the Play page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct DriverCache {
    /// The RAM a clean cache frees; 0: nothing to offer, or not known.
    pub frees: u64,
    /// The player pressed the button and has to confirm.
    pub confirm: bool,
}

/// A count may begin; on the window's thread, as [`release`].
pub(super) fn allow() {
    STOP.store(false, Relaxed);
}

/// The RAM a clean cache frees; for a thread that may wait for the disk. A
/// cache that cannot be read offers nothing: it costs no more than RAM.
pub(super) fn look(cache: &Path) -> u64 {
    let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    pipeline::driver_files(&cache.join(layout::CONVERTED), &STOP).map_or(0, |files| freed(&files))
}

fn freed(files: &[DriverFile]) -> u64 {
    files.iter().map(DriverFile::extra_ram).sum()
}

/// Ends a count and comes back when its file is closed.
pub(super) fn release() {
    STOP.store(true, Relaxed);
    drop(OPEN.lock().unwrap_or_else(PoisonError::into_inner));
}

impl DriverCache {
    /// The card's text; nothing without something to free.
    pub fn text(&self) -> Option<String> {
        let mb = self.frees >> 20;
        match (mb, self.confirm) {
            (0, _) => None,
            (_, false) => Some(format!("The driver's shader cache has grown. Cleaning it takes 9 to 15 minutes and frees {mb} MB of RAM.")),
            (_, true) => Some("All shaders compile again, 9 to 15 minutes. If you stop, the next start does the rest.".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_past_the_limit_is_offered_with_what_it_frees() {
        let files = |of: [usize; 2]| of.map(|entries| DriverFile { name: String::new(), entries });
        let of = |entries| DriverCache { frees: freed(&files(entries)), confirm: false };
        assert_eq!(of([131_072, 69_951]).text(), None, "what a new player's first preparation leaves");
        assert!(of([131_073, 100]).text().unwrap().ends_with("frees 256 MB of RAM."));
        assert!(of([173_688, 167_418]).text().unwrap().ends_with("frees 512 MB of RAM."));
        assert!(DriverCache { confirm: true, ..of([131_073, 100]) }.text().unwrap().contains("9 to 15 minutes"));
        assert_eq!(look(Path::new(r"C:\no such cache")), 0);
    }

    #[test]
    fn a_start_waits_until_the_count_has_closed_its_file() {
        let held = OPEN.lock().unwrap();
        let start = std::thread::spawn(release);
        while !STOP.load(Relaxed) {
            std::thread::yield_now();
        }
        assert!(!start.is_finished());
        drop(held);
        start.join().unwrap();
        allow();
        assert!(!STOP.load(Relaxed));
    }
}
