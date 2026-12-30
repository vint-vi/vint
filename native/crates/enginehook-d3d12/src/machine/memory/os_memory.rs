//! What the machine's memory and disk did: running totals ([`read`]), which
//! the measuring build books once a second from the backend's budget query and
//! every build reads once per memory line ([`super::memory_watch`]). It separates the
//! three reasons a read is slow: the file cache holds nothing (`available`
//! low, disk bytes high), memory is written to and read back from the page
//! file, or another process loads the disk. Nothing reads it to decide.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_telemetry::{count, counters};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};

counters! {
    // Bytes this process read from files (cached reads and DirectStorage).
    pub OS_PROCESS_READ = "os/process-read";
    // Bytes every process read from files.
    pub OS_SYSTEM_READ = "os/system-read";
    // Bytes read from disk to resolve page faults (page file, mapped files,
    // file-cache misses) and the reads that took.
    pub OS_PAGE_IN = "os/page-in";
    pub OS_PAGE_IN_READS = "os/page-in-reads";
    // Bytes of modified memory written to the page file.
    pub OS_PAGE_OUT = "os/page-out";
}

pub(crate) const PAGE: u64 = 4096;
const SYSTEM_PERFORMANCE_INFORMATION: u32 = 2;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, out: *mut u32, bytes: u32, written: *mut u32) -> i32;
}

/// Running totals of one reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub process_read: u64,
    pub system_read: u64,
    pub page_in: u32,
    pub page_in_reads: u32,
    pub page_out: u32,
}

/// The totals in a `SYSTEM_PERFORMANCE_INFORMATION` (its leading words, the
/// same since NT 4): `IoReadTransferCount` at 8, `PageReadCount` at 80,
/// `PageReadIoCount` at 84, `DirtyPagesWriteCount` at 96.
pub fn decode(words: &[u32], process_read: u64) -> Option<Reading> {
    let at = |byte: usize| words.get(byte / 4).copied();
    Some(Reading {
        process_read,
        system_read: u64::from(at(8)?) | u64::from(at(12)?) << 32,
        page_in: at(80)?,
        page_in_reads: at(84)?,
        page_out: at(96)?,
    })
}

/// The totals now; `None` when the system refuses.
pub(crate) fn read() -> Option<Reading> {
    let mut io = IO_COUNTERS::default();
    // SAFETY: the pseudo handle of this process and a live out struct.
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut io) }.ok()?;
    let mut words = [0u32; 256];
    let mut written = 0u32;
    // SAFETY: `words` is a live buffer of the size passed, larger than the
    // structure on every Windows version (344 bytes on Windows 11).
    let status = unsafe {
        NtQuerySystemInformation(SYSTEM_PERFORMANCE_INFORMATION, words.as_mut_ptr(), size_of_val(&words) as u32, &mut written)
    };
    (status >= 0).then(|| decode(&words[..written as usize / 4], io.ReadTransferCount)).flatten()
}

/// The process's usage of the two video memory segments at the last budget
/// query: local (the card) and shared (system memory the GPU reads).
static VIDEO: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Notes one reading of both segments (once a second).
pub(crate) fn note_video(video: &crate::residency::VideoMemory) {
    VIDEO[0].store(video.local.usage, Ordering::Relaxed);
    VIDEO[1].store(video.shared.usage, Ordering::Relaxed);
}

/// `(local, shared)` bytes of the last reading; zeroes before the first.
pub fn video() -> (u64, u64) {
    (VIDEO[0].load(Ordering::Relaxed), VIDEO[1].load(Ordering::Relaxed))
}

static LAST: Mutex<Option<Reading>> = Mutex::new(None);

/// Books what changed since the last call. A refused reading books nothing.
pub fn sample() {
    if !enginehook_telemetry::enabled() {
        return;
    }
    let Some(now) = read() else { return };
    let Some(_last) = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now) else { return };
    let _bytes = |pages: u32| u64::from(pages) * PAGE;
    count!(OS_PROCESS_READ, now.process_read.wrapping_sub(_last.process_read));
    count!(OS_SYSTEM_READ, now.system_read.wrapping_sub(_last.system_read));
    count!(OS_PAGE_IN, _bytes(now.page_in.wrapping_sub(_last.page_in)));
    count!(OS_PAGE_IN_READS, now.page_in_reads.wrapping_sub(_last.page_in_reads));
    count!(OS_PAGE_OUT, _bytes(now.page_out.wrapping_sub(_last.page_out)));
}

/// Physical memory still available and the system file cache, in bytes.
pub fn available() -> Option<(u64, u64)> {
    let mut info = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
    // SAFETY: a live out struct of the size passed.
    unsafe { GetPerformanceInfo(&mut info, info.cb) }.ok()?;
    Some(((info.PhysicalAvailable * info.PageSize) as u64, (info.SystemCache * info.PageSize) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_totals_are_read_at_their_offsets() {
        let mut words = [0u32; 30];
        (words[2], words[3]) = (5, 1);
        (words[20], words[21], words[24]) = (7, 8, 9);
        let want = Reading { process_read: 3, system_read: (1 << 32) + 5, page_in: 7, page_in_reads: 8, page_out: 9 };
        assert_eq!(decode(&words, 3), Some(want));
        assert_eq!(decode(&words[..20], 3), None, "a short answer is no reading");
    }

    /// The documented available-page count sits at its known offset (44), so
    /// the layout this module decodes is the one the OS answers.
    #[test]
    fn the_layout_matches_the_documented_api() {
        let mut words = [0u32; 256];
        let mut written = 0;
        // SAFETY: as in `read`.
        let status = unsafe { NtQuerySystemInformation(SYSTEM_PERFORMANCE_INFORMATION, words.as_mut_ptr(), 1024, &mut written) };
        assert!(status >= 0 && written >= 100);
        let (documented, _) = available().unwrap();
        let raw = u64::from(words[11]) * PAGE;
        assert!(raw.abs_diff(documented) < 2 << 30, "{raw} {documented}");
        assert!(read().unwrap().process_read <= read().unwrap().process_read);
    }
}
