//! What the process's memory is, once a second: `memory.tsv`. The `private`
//! rows add up to the private commit exactly; `rest` is what no row above it
//! names (driver and OS heaps, stacks), split every 30 s by the walk of
//! `commit-owners.tsv`. Everything here is read from counters and the
//! owners' own books: no walk, no title lock but the chunk book's.

use std::fmt::Write as _;
use std::path::Path;

use super::ProcMem;

/// One reading of the owners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// Usage of the two video memory segments: both are charged to the
    /// process's commit.
    pub video_local: u64,
    pub video_shared: u64,
    pub cpu_arenas: u64,
    pub chunks_a: u64,
    pub chunks_b: u64,
    pub chunks_cached: u64,
    /// The descriptor and constants regions: our memory, also opened as a
    /// D3D12 heap, so the shared segment counts it a second time.
    pub descriptors: u64,
    pub title_blocks: u64,
    /// Read buffers of coded reads: waiting for reuse, and out with a read.
    pub sources_idle: u64,
    pub sources_out: u64,
    pub audio: u64,
    /// Every live allocation of this program's allocator (`sources_*` and
    /// `audio` are inside it).
    pub own_heap: u64,
}

/// The machine's side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub available: u64,
    pub file_cache: u64,
    /// Working set of the OS's memory compression store, when it has one.
    pub compressed: Option<u64>,
}

/// The counts `rest` is read against, as `(row, counter)`: driver pipelines
/// the process holds, how many it ever bound, and the variants of them a draw
/// ever asked for.
pub const COUNTS: [(&str, &str); 4] = [
    ("pipelines-held", PIPELINES_HELD),
    ("pipelines-bound", "console/list-pipelines-first-bound"),
    ("masked-variants-taken", "pipeline/masked-used"),
    ("limited-variants-used", "pipeline/mesh-limited-used"),
];
pub const PIPELINES_HELD: &str = "pipeline/pso-kept";

/// A count row; a counter no list holds is an `error` row, never a 0.
pub fn count_row(row: &'static str, events: Option<u64>) -> (&'static str, &'static str, i64) {
    events.map_or(("error", row, -1), |n| ("count", row, n as i64))
}

/// Header of `memory.tsv`.
pub const HEADER: &str = "t_s\tsection\tname\tbytes\n";

/// The rows of one second. A `private` row may be negative: two readings a
/// moment apart, never hidden.
pub fn rows(r: &Reading, memory: &ProcMem, machine: &Machine) -> Vec<(&'static str, &'static str, i64)> {
    let named_heap = r.sources_idle + r.sources_out + r.audio;
    let mut out: Vec<(&'static str, &'static str, i64)> = vec![
        ("private", "video-local", r.video_local as i64),
        ("private", "video-shared", r.video_shared as i64 - r.descriptors as i64),
        ("private", "descriptor-regions", r.descriptors as i64),
        ("private", "cpu-heap-arenas", r.cpu_arenas as i64),
        ("private", "streamed-objects", r.chunks_a as i64),
        ("private", "streamed-staging", r.chunks_b as i64),
        ("private", "streamed-cached", r.chunks_cached as i64),
        ("private", "title-blocks", r.title_blocks as i64),
        ("private", "read-sources-idle", r.sources_idle as i64),
        ("private", "read-sources-in-use", r.sources_out as i64),
        ("private", "audio-heap", r.audio as i64),
        ("private", "own-heap-other", r.own_heap as i64 - named_heap as i64),
    ];
    let named: i64 = out.iter().map(|row| row.2).sum();
    out.push(("private", "rest", memory.private as i64 - named));
    out.push(("process", "private", memory.private as i64));
    out.push(("process", "working-set", memory.working_set as i64));
    out.push(("process", "private-working-set", memory.private_working_set as i64));
    out.push(("machine", "available", machine.available as i64));
    out.push(("machine", "file-cache", machine.file_cache as i64));
    if let Some(compressed) = machine.compressed {
        out.push(("machine", "compressed", compressed as i64));
    }
    out
}

pub fn tsv(t: f64, rows: &[(&'static str, &'static str, i64)]) -> String {
    let mut out = String::new();
    for (section, name, bytes) in rows {
        let _ = writeln!(out, "{t:.1}\t{section}\t{name}\t{bytes}");
    }
    out
}

/// The working set of the process named `Memory Compression` in the answer of
/// `NtQuerySystemInformation(SystemProcessInformation)` (x64 records: next at
/// 0, image name at 0x38, working set at 0x90). `base` is the address the
/// buffer was filled at: the name's pointer lies inside it.
pub fn compression_store(buffer: &[u8], base: usize) -> Option<u64> {
    let at = named_process(buffer, base)?;
    Some(u64::from_le_bytes(buffer.get(at + 0x90..at + 0x98)?.try_into().ok()?))
}

/// Where the compression store's record starts.
fn named_process(buffer: &[u8], base: usize) -> Option<usize> {
    const NAMES: [&str; 2] = ["Memory Compression", "MemCompression"];
    let word = |at: usize| Some(u64::from_le_bytes(buffer.get(at..at + 8)?.try_into().ok()?));
    let mut at = 0usize;
    loop {
        let bytes = word(at + 0x38)? as u16 as usize;
        let start = (word(at + 0x40)? as usize).checked_sub(base);
        if let Some(name) = start.and_then(|s| buffer.get(s..s.checked_add(bytes)?)) {
            let units: Vec<u16> = name.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            if NAMES.iter().any(|n| n.encode_utf16().eq(units.iter().copied())) {
                return Some(at);
            }
        }
        match word(at)? as u32 as usize {
            0 => return None,
            next => at += next,
        }
    }
}

/// Starts the file for this run.
#[cfg(windows)]
pub fn create(path: &Path) {
    let _ = std::fs::write(path, HEADER);
}

/// The private working sets of every process but `own` and the compression
/// store, from the same list (process id at 0x50, private working set at 8).
pub fn other_processes(buffer: &[u8], own: u32) -> u64 {
    let word = |at: usize| Some(u64::from_le_bytes(buffer.get(at..at + 8)?.try_into().ok()?));
    let (mut at, mut sum) = (0usize, 0);
    while let (Some(next), Some(held), Some(id)) = (word(at), word(at + 8), word(at + 0x50)) {
        if id != u64::from(own) {
            sum += held;
        }
        match next as u32 as usize {
            0 => break,
            next => at += next,
        }
    }
    sum.saturating_sub(compression_private(buffer))
}

/// The compression store's part of that sum.
fn compression_private(buffer: &[u8]) -> u64 {
    named_process(buffer, buffer.as_ptr() as usize)
        .and_then(|at| Some(u64::from_le_bytes(buffer.get(at + 8..at + 16)?.try_into().ok()?)))
        .unwrap_or(0)
}

/// Appends this second's rows; `processes` is the system process list
/// `sys::context_switches` just filled.
#[cfg(windows)]
pub fn write(path: &Path, t: f64, memory: &ProcMem, processes: &[u8]) {
    use std::io::Write as _;
    let (available, file_cache) = enginehook_d3d12::machine::memory::os_memory::available().unwrap_or_default();
    let machine = Machine {
        available,
        file_cache,
        compressed: compression_store(processes, processes.as_ptr() as usize),
    };
    let mut rows = rows(&read(), memory, &machine);
    for held in enginehook_adapter::streamed_chunks::held::read() {
        rows.push(("held", held.name, held.bytes as i64));
        rows.push(("held-chunks", held.name, held.chunks as i64));
    }
    rows.extend(COUNTS.map(|(row, counter)| count_row(row, crate::measure::counters_dump::events(counter))));
    let body = tsv(t, &rows);
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = file.write_all(body.as_bytes());
    }
}

#[cfg(windows)]
fn read() -> Reading {
    use enginehook_adapter::{cpu_alloc_sites, cpu_heaps, descriptors, dstorage, streamed_chunks};
    let (video_local, video_shared) = enginehook_d3d12::machine::memory::os_memory::video();
    let (chunks_a, chunks_b, chunks_cached) = streamed_chunks::committed_bytes();
    let (sources_idle, sources_out) = dstorage::title::source_pool::SOURCES.held_bytes();
    let title_blocks = cpu_alloc_sites::booked_bytes()
        + cpu_alloc_sites::audio::booked_bytes()
        + cpu_alloc_sites::fxdb::booked_bytes()
        + cpu_alloc_sites::scratch::booked_bytes()
        + cpu_alloc_sites::arena_buffer::booked_bytes();
    Reading {
        video_local,
        video_shared,
        cpu_arenas: cpu_heaps::committed_bytes() as u64,
        chunks_a: chunks_a as u64,
        chunks_b: chunks_b as u64,
        chunks_cached: chunks_cached as u64,
        descriptors: descriptors::regions::committed_bytes() as u64,
        title_blocks: title_blocks as u64,
        sources_idle: sources_idle as u64,
        sources_out: sources_out as u64,
        audio: enginehook_hle::modules::audio::held_bytes() as u64,
        own_heap: crate::measure::heap_tally::live().1,
    }
}
