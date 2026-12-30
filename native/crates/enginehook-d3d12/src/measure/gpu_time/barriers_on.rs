//! `gpu-barriers.tsv` (module doc of `gpu_time::barriers`): the sums the lists
//! of the statistics generations add at their close, one short lock each,
//! written once per second by the reader thread. A listed frame's records go
//! to `gpu-barrier-list.tsv` the same way, with what each resource is and the
//! order in which the list parts were executed.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::barriers::{list_tsv, tsv, ListCensus, Totals, LIST_HEADER, TSV_HEADER};

static TOTALS: Mutex<Totals> = Mutex::new(Totals::new());
static FILE: OnceLock<PathBuf> = OnceLock::new();
static LIST: Mutex<String> = Mutex::new(String::new());
static LIST_FILE: OnceLock<PathBuf> = OnceLock::new();
/// The listed parts no execute carried yet (compute, part) and their number,
/// the execute hook's fast test.
static PARTS: Mutex<Option<HashSet<(bool, u64)>>> = Mutex::new(None);
static PARTS_WAITING: AtomicUsize = AtomicUsize::new(0);

/// Names the file the report appends to; once. Truncated with its header.
pub(super) fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
        let list = path.with_file_name("gpu-barrier-list.tsv");
        let _ = std::fs::write(&list, LIST_HEADER);
        let _ = LIST_FILE.set(list);
    }
}

/// What the live native resource at `resource` is.
fn describe(resource: usize) -> String {
    let pointer = resource as *mut std::ffi::c_void;
    // SAFETY: a barrier the closing list just recorded names it, so the title
    // keeps it alive until that list ran; borrowed for the call.
    let Some(native) = (unsafe { ID3D12Resource::from_raw_borrowed(&pointer) }) else { return String::new() };
    // SAFETY: a live resource.
    let d = unsafe { native.GetDesc() };
    format!("dim={} {}x{}x{} mips={} format={} flags={:#x}", d.Dimension.0, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.Flags.0)
}

/// The records of a listed frame's closing list.
fn close_lines(compute: bool, lines: &[super::barriers::Line]) {
    let frame = super::marker_on::presented();
    let mut text = list_tsv(frame, compute, lines);
    let resources: HashSet<usize> = lines.iter().map(|l| l.shape.resource).collect();
    let queue = if compute { "compute" } else { "direct" };
    for resource in resources {
        let _ = writeln!(text, "r\t{frame}\t{queue}\t\t\t\t\t\t\t{}\t{resource:#x}\t\t\t\t\t", describe(resource));
    }
    LIST.lock().unwrap_or_else(PoisonError::into_inner).push_str(&text);
    let mut parts = PARTS.lock().unwrap_or_else(PoisonError::into_inner);
    let parts = parts.get_or_insert_with(HashSet::new);
    parts.extend(lines.iter().map(|l| (compute, l.part)));
    PARTS_WAITING.store(parts.len(), Ordering::Relaxed);
}

/// Execute `exec` of a queue carries `ids`, in order: one load outside a
/// listed frame.
pub(super) fn executed(compute: bool, exec: u64, ids: impl Iterator<Item = u64>) {
    if PARTS_WAITING.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut parts = PARTS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(parts) = parts.as_mut() else { return };
    let (queue, frame) = (if compute { "compute" } else { "direct" }, super::marker_on::presented());
    let mut text = String::new();
    for id in ids {
        if parts.remove(&(compute, id)) {
            let _ = writeln!(text, "x\t{frame}\t{queue}\t{id}\t{exec}\t\t\t\t\t\t\t\t\t\t\t");
        }
    }
    PARTS_WAITING.store(parts.len(), Ordering::Relaxed);
    LIST.lock().unwrap_or_else(PoisonError::into_inner).push_str(&text);
}

/// Whether a list that begins recording now keeps its records.
pub(crate) fn listed() -> bool {
    super::barriers::listed_frame(super::marker_on::presented())
}

/// A sampled list closes.
pub(crate) fn close(census: &mut ListCensus) {
    if let Some((compute, lines)) = census.take_lines().filter(|(_, lines)| !lines.is_empty()) {
        close_lines(compute, &lines);
    }
    census.close(&mut TOTALS.lock().unwrap_or_else(PoisonError::into_inner));
}

/// Writes the sums since the last report.
pub(super) fn report(period: u64, frames: u64) {
    let lines = std::mem::take(&mut *LIST.lock().unwrap_or_else(PoisonError::into_inner));
    if let Some(path) = LIST_FILE.get().filter(|_| !lines.is_empty()) {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            // As below: a failed write loses a measurement.
            let _ = file.write_all(lines.as_bytes());
        }
    }
    let totals = std::mem::take(&mut *TOTALS.lock().unwrap_or_else(PoisonError::into_inner));
    let Some(path) = FILE.get().filter(|_| !totals.is_empty()) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        // A failed write loses a measurement, not the frame.
        let _ = file.write_all(tsv(period, frames, &totals).as_bytes());
    }
}
