//! The measuring build's memory line (every build has [`super::memory_watch`]'s): every [`LINE_INTERVAL_MS`], one `[perf]`
//! line with what the OS counts for the process and what the allocator holds.
//!
//! ```text
//! mem local=20.2/14.1GiB shared=15.9/0.4GiB heaps=12.9GiB outside=1.2GiB
//!     def.buf=2.1/1.9 def.tex=6.0/5.7 def.written=3.1/3.0 gpuup.buf=0.4/0.3 ded.def=1.2
//!     private=6.3GiB ws=5.8GiB
//! ```
//!
//! - `local` / `shared`: `QueryVideoMemoryInfo` LOCAL / NON_LOCAL, budget /
//!   current usage of the process (`shared` above a few hundred MiB means the
//!   OS demoted card memory to system memory);
//! - `heaps`: the allocator's local heap bytes; `outside` = local usage less
//!   them (committed acceleration structures, view-word buffers, swap chain,
//!   PSOs, the driver's own);
//! - `<class>.<category>=heap/allocated` GiB per pool family (the gap is
//!   empty block space), `ded.<class>` the dedicated heaps;
//! - `private` / `ws`: the process's private commit and working set;
//! - `os.available` / `os.cache`: physical memory still available and the
//!   system file cache (low: streamed files are read from disk again).
//!
//! Called from the backend's budget query (once a second) and formats only
//! when the line is due; without the `telemetry` feature the caller's
//! `enabled()` test folds the call away.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::resource::alloc::{Allocator, CategoryStats, HeapCategory, HeapKind};
use crate::residency::{Budget, VideoMemory};

/// How often the line is written.
pub const LINE_INTERVAL_MS: u64 = 5_000;

static NEXT_LINE_MS: AtomicU64 = AtomicU64::new(0);

/// Whether the line is due at `now_ms`; a due answer arms the next interval.
pub(crate) fn due(next: &AtomicU64, now_ms: u64) -> bool {
    if now_ms < next.load(Ordering::Relaxed) {
        return false;
    }
    next.store(now_ms.saturating_add(LINE_INTERVAL_MS), Ordering::Relaxed);
    true
}

/// Writes the line when due. A reading the OS refuses is left out of the
/// line, never invented.
pub fn maybe_emit(now_ms: u64, budget: &Budget, allocator: &Allocator, heap_bytes: u64) {
    if !due(&NEXT_LINE_MS, now_ms) {
        return;
    }
    let video = budget.read().ok();
    let (rows, dedicated) = allocator.stats();
    let mut line = render(video.as_ref(), heap_bytes, &rows, &dedicated, super::memory_watch::process_memory());
    if let Some((available, cache)) = super::os_memory::available() {
        let _ = write!(line, " os.available={:.2}GiB os.cache={:.2}GiB", gib(available), gib(cache));
    }
    enginehook_contract::elog!(perf, info, "{line}");
    super::memory_detail::maybe_emit(
        now_ms,
        &super::memory_detail::Readings { video: video.as_ref(), heap_bytes, rows: &rows, dedicated: &dedicated },
    );
}

pub(crate) fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

pub(crate) fn class_name(class: HeapKind) -> &'static str {
    match class {
        HeapKind::Default => "def",
        HeapKind::Upload => "up",
        HeapKind::GpuUpload => "gpuup",
        HeapKind::Readback => "rb",
    }
}

/// Whether `class` is card-local memory (default and GPU-upload heaps).
pub(crate) fn local_class(class: HeapKind) -> bool {
    matches!(class, HeapKind::Default | HeapKind::GpuUpload)
}

pub(crate) fn category_name(category: HeapCategory) -> &'static str {
    match category {
        HeapCategory::Buffers => "buf",
        HeapCategory::Textures => "tex",
        HeapCategory::Written => "written",
        HeapCategory::RtDs => "rtds",
        HeapCategory::Msaa => "msaa",
        HeapCategory::Accel => "accel",
        HeapCategory::Build => "build",
    }
}

/// The line from its readings (pure: tested without a device).
pub(crate) fn render(
    video: Option<&VideoMemory>,
    heap_bytes: u64,
    rows: &[CategoryStats],
    dedicated: &[(HeapKind, u64)],
    process: Option<(u64, u64)>,
) -> String {
    let mut out = String::from("mem");
    if let Some(v) = video {
        let _ = write!(
            out,
            " local={:.2}/{:.2}GiB shared={:.2}/{:.2}GiB",
            gib(v.local.budget),
            gib(v.local.usage),
            gib(v.shared.budget),
            gib(v.shared.usage)
        );
    }
    let _ = write!(out, " heaps={:.2}GiB", gib(heap_bytes));
    if let Some(v) = video {
        let _ = write!(out, " outside={:.2}GiB", gib(v.local.usage.saturating_sub(heap_bytes)));
    }
    for row in rows {
        let (Some(class), Some(category)) = (row.class, row.category) else { continue };
        let _ = write!(
            out,
            " {}.{}={:.2}/{:.2}",
            class_name(class),
            category_name(category),
            gib(row.heap_bytes),
            gib(row.used_bytes)
        );
    }
    for &(class, bytes) in dedicated.iter().filter(|(_, b)| *b != 0) {
        let _ = write!(out, " ded.{}={:.2}", class_name(class), gib(bytes));
    }
    if let Some((private, ws)) = process {
        let _ = write!(out, " private={:.2}GiB ws={:.2}GiB", gib(private), gib(ws));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::residency::MemorySegment;

    const GIB: u64 = 1 << 30;

    #[test]
    fn the_line_is_due_once_per_interval() {
        let next = AtomicU64::new(0);
        assert!(due(&next, 100));
        assert!(!due(&next, 100 + LINE_INTERVAL_MS - 1));
        assert!(due(&next, 100 + LINE_INTERVAL_MS));
    }

    #[test]
    fn the_line_shows_the_os_readings_the_pools_and_the_process() {
        let video = VideoMemory {
            local: MemorySegment { budget: 20 * GIB, usage: 14 * GIB, ..Default::default() },
            shared: MemorySegment { budget: 16 * GIB, usage: GIB / 2, ..Default::default() },
        };
        let rows = [CategoryStats {
            class: Some(HeapKind::Default),
            category: Some(HeapCategory::Textures),
            heap_bytes: 6 * GIB,
            used_bytes: 5 * GIB,
            blocks: 96,
            ..Default::default()
        }];
        let line = render(Some(&video), 12 * GIB, &rows, &[(HeapKind::Default, GIB), (HeapKind::Upload, 0)], Some((6 * GIB, 5 * GIB)));
        assert_eq!(
            line,
            "mem local=20.00/14.00GiB shared=16.00/0.50GiB heaps=12.00GiB outside=2.00GiB \
             def.tex=6.00/5.00 ded.def=1.00 private=6.00GiB ws=5.00GiB"
        );
    }

    #[test]
    fn a_reading_the_os_refused_is_left_out() {
        assert_eq!(render(None, GIB, &[], &[], None), "mem heaps=1.00GiB");
    }
}
