//! The measuring build's memory breakdown: every [`DETAIL_INTERVAL_MS`], one
//! `[perf] mem-detail` line and the same figures appended to `mem-detail.tsv`.
//!
//! It answers three questions the `mem` line leaves open: what the dedicated
//! heaps are, what the card's usage "outside the allocator" is, and what the
//! shared (system) usage is made of. Everything comes from bookkeeping the
//! code already does:
//!
//! - the book's live entries ([`Placement`] of each host object, summed by
//!   the adapter at report time, creators named from the booked callers);
//! - the committed resources made outside the allocator, counted at their
//!   creation site ([`made`], [`released`]): cumulative made, and live where
//!   the owner's drop is known;
//! - the console allocator's block totals
//!   ([`crate::console::allocator_data::live_bytes`]).
//!
//! - the process-lifetime host caches ([`register_cache`]): each owner reads
//!   its own count and bytes when the report is due (F13 of the RAM
//!   attribution: driver PSOs held by name, the pipeline library's blob, the
//!   mesh memo).
//!
//! Nothing here runs per resource on a hot path: the creation sites add to
//! two atomics, and the report is a walk of the book in bounded batches once
//! per interval on its own thread, behind `enginehook_telemetry::enabled()`.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};

use crate::resource::alloc::{CategoryStats, HeapCategory, HeapKind};
use super::memory_line::{category_name, class_name, gib, local_class};
use crate::residency::VideoMemory;

/// How often the breakdown is written.
pub const DETAIL_INTERVAL_MS: u64 = 10_000;
/// The dedicated allocations the report lists.
pub const DEDICATED_SHOWN: usize = 10;
/// The creators the report lists.
pub const CREATORS_SHOWN: usize = 12;

static NEXT_DETAIL_MS: AtomicU64 = AtomicU64::new(0);
static FILE: OnceLock<PathBuf> = OnceLock::new();
static PROVIDER: OnceLock<fn() -> Option<Detail>> = OnceLock::new();

/// Where a committed resource outside the allocator was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An acceleration structure's staging buffer (instance data, transforms).
    AccelUpload = 0,
    /// An acceleration structure's result, scratch or arena buffer.
    AccelDefault = 1,
    /// A segment of the upload stage (CPU-written content waiting for a copy).
    StageUpload = 2,
    /// The readback buffer the title asked for through its device's
    /// committed-resource call.
    TitleReadback = 3,
}

const ORIGINS: [(Origin, &str); 4] = [
    (Origin::AccelUpload, "accel.upload"),
    (Origin::AccelDefault, "accel.default"),
    (Origin::StageUpload, "stage.upload"),
    (Origin::TitleReadback, "title.readback"),
];

struct Tally {
    made_count: AtomicU64,
    made_bytes: AtomicU64,
    live_bytes: AtomicU64,
}

impl Tally {
    const fn new() -> Self {
        Self { made_count: AtomicU64::new(0), made_bytes: AtomicU64::new(0), live_bytes: AtomicU64::new(0) }
    }
}

static TALLIES: [Tally; ORIGINS.len()] = [const { Tally::new() }; ORIGINS.len()];

/// One committed resource of `bytes` made at `origin`.
#[inline]
pub fn made(origin: Origin, bytes: u64) {
    if enginehook_telemetry::enabled() {
        let t = &TALLIES[origin as usize];
        t.made_count.fetch_add(1, Ordering::Relaxed);
        t.made_bytes.fetch_add(bytes, Ordering::Relaxed);
        t.live_bytes.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// One committed resource of `bytes` made at `origin` was released. Only the
/// origins whose owner knows its drop call this; the others report `made`.
#[inline]
pub fn released(origin: Origin, bytes: u64) {
    if enginehook_telemetry::enabled() {
        TALLIES[origin as usize].live_bytes.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// One process-lifetime host cache, as its owner reads it at report time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheReading {
    /// The row name (`pso.live`, `pso.library-blob`, ...).
    pub name: &'static str,
    pub count: u64,
    /// Bytes the cache itself holds; 0 where only the owner's driver knows
    /// the cost (the note says so).
    pub bytes: u64,
    pub note: String,
}

/// The registered cache readers (a handful, each registered once).
static CACHES: Mutex<Vec<fn() -> Vec<CacheReading>>> = Mutex::new(Vec::new());

/// Registers a cache owner's reader; a reader registered twice is kept once.
/// Called once per owner, never on a hot path.
pub fn register_cache(reader: fn() -> Vec<CacheReading>) {
    let mut readers = CACHES.lock().unwrap_or_else(PoisonError::into_inner);
    if !readers.iter().any(|&r| std::ptr::fn_addr_eq(r, reader)) {
        readers.push(reader);
    }
}

/// Every registered cache's rows, read now.
fn read_caches() -> Vec<CacheReading> {
    let readers = CACHES.lock().unwrap_or_else(PoisonError::into_inner).clone();
    readers.into_iter().flat_map(|reader| reader()).collect()
}

/// The cache rows' line part and tsv rows (pure: tested without a device).
pub(crate) fn render_caches(caches: &[CacheReading], t: u64) -> (String, String) {
    let mut out = String::from(" caches:");
    let mut tsv = String::new();
    for c in caches {
        let _ = write!(out, " {}=n{}/{:.3}GiB", c.name, c.count, gib(c.bytes));
        if !c.note.is_empty() {
            let _ = write!(out, "({})", c.note);
        }
        row(&mut tsv, t, "cache", c.name, c.count, c.bytes, &c.note);
    }
    (out, tsv)
}

/// The identity of a booked object's memory (what the report groups by).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// `buf`, `tex`, `accel-bottom`, `accel-top`, `accel-arena`, `cpu`, `arena`.
    pub kind: &'static str,
    /// The allocator's heap kind; `None` for host RAM and committed objects.
    pub class: Option<HeapKind>,
    pub category: Option<HeapCategory>,
    /// The allocation is a heap of its own.
    pub dedicated: bool,
}

impl Key {
    pub(crate) fn label(&self) -> String {
        let mut out = String::from(self.kind);
        if let Some(class) = self.class {
            let _ = write!(out, ".{}", class_name(class));
        }
        if let Some(category) = self.category {
            let _ = write!(out, ".{}", category_name(category));
        }
        if self.dedicated {
            out.push_str(".ded");
        }
        out
    }
}

/// What one booked host object holds, read from its own fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub key: Key,
    /// Bytes in the GPU memory it was placed in (or committed for it).
    pub gpu_bytes: u64,
    /// Bytes of CPU-side memory it owns (staging, mapping, host RAM).
    pub cpu_bytes: u64,
}

/// Live entries of one [`Key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub key: Key,
    pub count: u64,
    pub gpu_bytes: u64,
    pub cpu_bytes: u64,
}

/// Live entries one creator asked for, in one heap kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatorRow {
    pub name: String,
    pub class: Option<HeapKind>,
    pub count: u64,
    pub gpu_bytes: u64,
    pub cpu_bytes: u64,
}

/// One dedicated allocation with its creator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DedicatedRow {
    pub gpu_bytes: u64,
    pub key: Key,
    pub plan: String,
    pub creator: String,
}

/// The book's side of the breakdown, summed by the adapter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub entries: u64,
    /// Bytes of entries whose release is pending (still held).
    pub retiring_bytes: u64,
    /// Bytes of every booked entry that is a heap of its own.
    pub dedicated_bytes: u64,
    pub groups: Vec<Group>,
    pub creators: Vec<CreatorRow>,
    pub dedicated: Vec<DedicatedRow>,
    /// The freed structures that wait for the top-level ones naming them.
    pub waiting: Waiting,
    /// The large resources the card writes ([`super::target_log`]).
    pub targets: Vec<super::target_log::Target>,
}

/// Ray tracing structures the title freed and a top-level structure may still
/// name: how many, their bytes, and the most those bytes ever were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub count: u64,
    pub bytes: u64,
    pub peak: u64,
}

/// Registers the book's summary (the adapter owns the book).
pub fn set_provider(provider: fn() -> Option<Detail>) {
    let _ = PROVIDER.set(provider);
}

/// Names the `mem-detail.tsv` file; once. The file is truncated and gets its
/// header here, so it holds this run only.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, "t_ms\tsection\tname\tcount\tbytes\tnote\n");
    }
}

fn due(next: &AtomicU64, now_ms: u64) -> bool {
    if now_ms < next.load(Ordering::Relaxed) {
        return false;
    }
    next.store(now_ms.saturating_add(DETAIL_INTERVAL_MS), Ordering::Relaxed);
    true
}

/// The pools' and OS readings the breakdown is read against.
pub(crate) struct Readings<'a> {
    pub video: Option<&'a VideoMemory>,
    pub heap_bytes: u64,
    pub rows: &'a [CategoryStats],
    pub dedicated: &'a [(HeapKind, u64)],
}

/// One due report: the caller's readings, owned.
struct Request {
    t: u64,
    video: Option<VideoMemory>,
    heap_bytes: u64,
    rows: Vec<CategoryStats>,
    dedicated: Vec<(HeapKind, u64)>,
}

/// Hands a due breakdown to the report's own thread and returns: the caller
/// is the present thread, and the book walk, the cache census, the
/// formatting and the file write take tens of milliseconds in a full scene.
/// A report still running when the next one is queued and waiting drops it.
pub(crate) fn maybe_emit(now_ms: u64, readings: &Readings<'_>) {
    if !due(&NEXT_DETAIL_MS, now_ms) {
        return;
    }
    static REPORTER: OnceLock<Option<SyncSender<Request>>> = OnceLock::new();
    let Some(reporter) = REPORTER.get_or_init(start_reporter) else { return };
    let _ = reporter.try_send(Request {
        t: now_ms,
        video: readings.video.copied(),
        heap_bytes: readings.heap_bytes,
        rows: readings.rows.to_vec(),
        dedicated: readings.dedicated.to_vec(),
    });
}

/// The report thread; `None` (said once) when the OS refuses it.
fn start_reporter() -> Option<SyncSender<Request>> {
    let (send, receive) = sync_channel::<Request>(1);
    let spawned = std::thread::Builder::new()
        .name("telemetry-mem-detail".into())
        .spawn(move || receive.into_iter().for_each(|request| emit(&request)));
    match spawned {
        Ok(_) => Some(send),
        Err(error) => {
            eprintln!("telemetry: mem-detail thread not started: {error}");
            None
        }
    }
}

/// Reads the book and the caches and writes one breakdown.
fn emit(request: &Request) {
    let now_ms = request.t;
    let Some(detail) = PROVIDER.get().and_then(|provider| provider()) else {
        return;
    };
    let readings = Readings {
        video: request.video.as_ref(),
        heap_bytes: request.heap_bytes,
        rows: &request.rows,
        dedicated: &request.dedicated,
    };
    let (mut line, mut tsv) = render(&detail, &readings, now_ms);
    let (cache_line, cache_tsv) = render_caches(&read_caches(), now_ms);
    line.push_str(&cache_line);
    tsv.push_str(&cache_tsv);
    enginehook_contract::elog!(perf, info, "{line}");
    if let Some(path) = FILE.get() {
        append(path, &tsv);
    }
    super::target_log::emit(now_ms, &detail.targets);
    super::target_use::emit(now_ms);
}

pub(crate) fn append(path: &PathBuf, tsv: &str) {
    use std::io::Write as _;
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = file.write_all(enginehook_contract::privacy::scrub(tsv).as_bytes());
}

fn row(tsv: &mut String, t: u64, section: &str, name: &str, count: u64, bytes: u64, note: &str) {
    let _ = writeln!(tsv, "{t}\t{section}\t{name}\t{count}\t{bytes}\t{note}");
}

/// One tsv row per pool: its blocks and heap bytes, and in the note what is
/// used, which blocks are empty and which a few ranges keep. Heap bytes far
/// above the used ones for minutes are memory the pool does not give back.
fn pool_rows(tsv: &mut String, t: u64, rows: &[CategoryStats]) {
    for s in rows {
        let (Some(class), Some(category)) = (s.class, s.category) else { continue };
        let name = format!("{}.{}", class_name(class), category_name(category));
        let note = format!(
            "used={} empty-blocks={} sparse-blocks={} sparse-free={}",
            s.used_bytes, s.empty_blocks, s.sparse_blocks, s.sparse_free_bytes
        );
        row(tsv, t, "pool", &name, s.blocks, s.heap_bytes, &note);
    }
}

/// The line and the tsv rows from the readings (pure: tested without a device).
pub(crate) fn render(detail: &Detail, r: &Readings<'_>, t: u64) -> (String, String) {
    let mut out = String::from("mem-detail");
    let mut tsv = String::new();
    let _ = write!(out, " entries={} retiring={:.2}GiB", detail.entries, gib(detail.retiring_bytes));
    row(&mut tsv, t, "book-total", "entries", detail.entries, 0, "");
    row(&mut tsv, t, "book-total", "retiring", 0, detail.retiring_bytes, "");
    pool_rows(&mut tsv, t, r.rows);

    // Booked entries by (kind, heap, category).
    let mut groups = detail.groups.clone();
    groups.sort_by_key(|g| std::cmp::Reverse(g.gpu_bytes + g.cpu_bytes));
    out.push_str(" book:");
    for g in &groups {
        let label = g.key.label();
        let _ = write!(out, " {label}={}/{:.2}", g.count, gib(g.gpu_bytes));
        if g.cpu_bytes != 0 {
            let _ = write!(out, "+{:.2}cpu", gib(g.cpu_bytes));
        }
        row(&mut tsv, t, "book", &label, g.count, g.gpu_bytes, &format!("cpu={}", g.cpu_bytes));
    }

    // Dedicated heaps: the book's share against the allocator's total.
    let ded_total: u64 = r.dedicated.iter().map(|(_, b)| b).sum();
    let _ = write!(
        out,
        " ded.total={:.2} ded.booked={:.2} ded.unbooked={:.2}",
        gib(ded_total),
        gib(detail.dedicated_bytes),
        gib(ded_total.saturating_sub(detail.dedicated_bytes))
    );
    row(&mut tsv, t, "dedicated-total", "allocator", 0, ded_total, "");
    row(&mut tsv, t, "dedicated-total", "booked", 0, detail.dedicated_bytes, "");
    out.push_str(" ded.top:");
    for d in &detail.dedicated {
        let _ = write!(out, " [{:.2}GiB {} {} by {}]", gib(d.gpu_bytes), d.key.label(), d.plan, d.creator);
        row(&mut tsv, t, "dedicated", &d.key.label(), 1, d.gpu_bytes, &format!("{} by {}", d.plan, d.creator));
    }

    let w = detail.waiting;
    let _ = write!(out, " accel.waiting={}/{:.2}", w.count, gib(w.bytes));
    row(&mut tsv, t, "structures", "freed-waiting", w.count, w.bytes, &format!("peak={}", w.peak));

    // Creators, largest first.
    out.push_str(" creators:");
    for c in &detail.creators {
        let heap = c.class.map_or("host", class_name);
        let _ = write!(out, " [{} {} n={} {:.2}GiB]", c.name, heap, c.count, gib(c.gpu_bytes + c.cpu_bytes));
        row(&mut tsv, t, "creator", &format!("{} {heap}", c.name), c.count, c.gpu_bytes, &format!("cpu={}", c.cpu_bytes));
    }

    // Committed resources outside the allocator.
    out.push_str(" committed:");
    for (origin, name) in ORIGINS {
        let tally = &TALLIES[origin as usize];
        let (count, made, live) = (
            tally.made_count.load(Ordering::Relaxed),
            tally.made_bytes.load(Ordering::Relaxed),
            tally.live_bytes.load(Ordering::Relaxed),
        );
        let _ = write!(out, " {name}=made {count}/{:.2} live {:.2}", gib(made), gib(live));
        row(&mut tsv, t, "committed", name, count, made, &format!("live={live}"));
    }
    let (console_upload, console_output) = crate::console::allocator_data::live_bytes();
    let _ = write!(out, " console.upload={:.2} console.output={:.2}", gib(console_upload), gib(console_output));
    row(&mut tsv, t, "console-allocator", "upload", 0, console_upload, "");
    row(&mut tsv, t, "console-allocator", "output", 0, console_output, "");

    // The card's usage outside the allocator, against what is explained: the
    // committed structures (a placed one is in the allocator's heaps, as the
    // console allocator's blocks are) and what the ledger knows by name. The
    // rest is the driver's: pipeline code first of all ([`super::shared_ledger`]
    // books its rises under what was made in the same second).
    let accel_local: u64 = detail
        .groups
        .iter()
        .filter(|g| g.key.kind.starts_with("accel") && g.key.class.is_none())
        .map(|g| g.gpu_bytes)
        .sum();
    let accel_upload: u64 =
        detail.groups.iter().filter(|g| g.key.kind.starts_with("accel")).map(|g| g.cpu_bytes).sum();
    let named = super::shared_ledger::card_items();
    let known_local = accel_local + named.iter().map(|(_, bytes)| bytes).sum::<u64>();
    if let Some(v) = r.video {
        let outside = v.local.usage.saturating_sub(r.heap_bytes);
        let _ = write!(
            out,
            " outside={:.2} outside.accel={:.2} outside.driver={:.2}",
            gib(outside),
            gib(accel_local),
            gib(outside.saturating_sub(known_local))
        );
        row(&mut tsv, t, "outside", "total", 0, outside, "");
        row(&mut tsv, t, "outside", "accel", 0, accel_local, "");
        for (name, bytes) in named {
            row(&mut tsv, t, "outside", name, 0, bytes, "");
        }
        row(&mut tsv, t, "outside", "driver", 0, outside.saturating_sub(known_local), "");
        for (name, bytes) in super::shared_ledger::driver_rises() {
            row(&mut tsv, t, "driver-rose", name, 0, bytes.max(0) as u64, &format!("net={bytes}"));
        }
    }

    // The shared (system) usage, against the upload and readback heaps.
    let shared_heaps: u64 = r.rows.iter().filter(|s| s.class.is_some_and(|c| !local_class(c))).map(|s| s.heap_bytes).sum();
    let shared_ded: u64 = r.dedicated.iter().filter(|(c, _)| !local_class(*c)).map(|(_, b)| b).sum();
    let stage_live = TALLIES[Origin::StageUpload as usize].live_bytes.load(Ordering::Relaxed);
    let accel_up_live = accel_upload;
    let known_shared = shared_heaps + shared_ded + stage_live + console_upload + accel_up_live;
    if let Some(v) = r.video {
        let _ = write!(
            out,
            " shared={:.2} shared.pools={:.2} shared.ded={:.2} shared.stage={:.2} shared.console={:.2} shared.accel={:.2} shared.unexplained={:.2}",
            gib(v.shared.usage),
            gib(shared_heaps),
            gib(shared_ded),
            gib(stage_live),
            gib(console_upload),
            gib(accel_up_live),
            gib(v.shared.usage.saturating_sub(known_shared))
        );
        row(&mut tsv, t, "shared", "total", 0, v.shared.usage, "");
        row(&mut tsv, t, "shared", "pools", 0, shared_heaps, "");
        row(&mut tsv, t, "shared", "dedicated", 0, shared_ded, "");
        row(&mut tsv, t, "shared", "stage", 0, stage_live, "");
        row(&mut tsv, t, "shared", "console-upload", 0, console_upload, "");
        row(&mut tsv, t, "shared", "accel-upload", 0, accel_up_live, "");
        row(&mut tsv, t, "shared", "unexplained", 0, v.shared.usage.saturating_sub(known_shared), "");
    }
    (out, tsv)
}

#[cfg(test)]
#[path = "tests/memory_detail.rs"]
mod tests;
