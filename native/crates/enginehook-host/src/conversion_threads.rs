//! How many threads the conversion before play uses (the first start's
//! window, `enginehook prewarm`, `enginehook precompile`): one rule for every
//! phase, from the processors and the user's `conversion_threads` ([`count`],
//! pure; [`now`] reads the host).
//!
//! - **The user's number** is every phase's count, at most the processors
//!   there are. It is not lowered for memory: the user may know better.
//! - **Automatic, processors**: some stay free on a small PC ([`free`]). A
//!   large one keeps the counts the conversion was measured with; every
//!   worker runs below normal priority, so the desktop goes first there too.
//! - **Automatic, memory**: only the driver compiles are bounded, while they
//!   run and by the memory free at that moment ([`Room`]). The other phases
//!   have no measured cost per worker, so no bound is claimed for them.
//!
//! Never zero.

use std::sync::atomic::{AtomicUsize, Ordering};

mod room;

pub use room::Room;

const MIB: u64 = 1 << 20;

/// Up to this many logical processors a PC is small ([`free`]).
const SMALL: usize = 8;
/// From this many on, our own work takes every processor, as measured.
const LARGE: usize = 16;

/// A phase of the conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Our own work: archive pieces, textures, shader translation.
    Own,
    /// The driver's compiles of the listed pipelines. Their threads ask
    /// [`Room`] before each one.
    Pipelines,
}

/// Processors `phase` leaves free on a PC with `logical` of them, never more
/// than half.
fn free(phase: Phase, logical: usize) -> usize {
    let free = match phase {
        Phase::Own if logical >= LARGE => 0,
        Phase::Own => 2,
        Phase::Pipelines if logical <= SMALL => 3,
        Phase::Pipelines => 2,
    };
    free.min(logical / 2)
}

/// The threads of `phase` on a PC with `logical` processors; `chosen` is the
/// user's number (`None`: automatic). At least one.
pub fn count(phase: Phase, logical: usize, chosen: Option<usize>) -> usize {
    let logical = logical.max(1);
    match chosen {
        Some(chosen) => chosen.clamp(1, logical),
        None => logical - free(phase, logical),
    }
}

/// The user's number; 0: automatic.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

/// Takes the user's number from the settings (`None`: automatic). Before the
/// first phase.
pub fn choose(threads: Option<usize>) {
    CHOSEN.store(threads.unwrap_or(0), Ordering::Relaxed);
}

fn chosen() -> Option<usize> {
    Some(CHOSEN.load(Ordering::Relaxed)).filter(|&n| n > 0)
}

/// [`count`] on this PC, now, with the user's number.
pub fn now(phase: Phase) -> usize {
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chosen = chosen();
    let threads = count(phase, logical, chosen);
    let available_mib = available().map(|bytes| bytes / MIB);
    tracing::info!(?phase, threads, ?chosen, logical, ?available_mib, "conversion: threads");
    threads
}

/// The memory free for this process now: the physical memory available, or
/// what is left of the commit limit when that is less (a small page file).
#[cfg(windows)]
fn available() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a structure of the length it states, written by the call.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then(|| status.ullAvailPhys.min(status.ullAvailPageFile))
}

#[cfg(not(windows))]
fn available() -> Option<u64> {
    None
}

#[cfg(test)]
#[path = "conversion_threads_tests.rs"]
mod tests;
