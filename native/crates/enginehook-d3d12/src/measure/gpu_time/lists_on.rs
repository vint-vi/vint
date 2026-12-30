//! The full measuring tier's list split (module doc of `gpu_time::lists`):
//! the part heap, the slots, the execute matching and the `gpu-lists`
//! report (log lines and `gpu-lists.tsv`).
//!
//! Only detail generations ([`super::program::detail_frame`]) take a slot:
//! four timestamps and one 4-value resolve per part, all at the list's
//! boundaries. Other generations cost one frame-counter load at the reset.
//! The execute hook costs one atomic load per execute while no detail part
//! waits for its execute. Nothing here waits for the GPU: slots are read on
//! the frame hook at most every [`SCAN`].

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12Device, ID3D12GraphicsCommandList, D3D12_QUERY_TYPE_TIMESTAMP};

use super::lists::{part_ready, part_times, report_line, stretches, tsv_header, tsv_rows, Ledger, Part, PartRecord, CLOSE, END, FIRST, PER_PART, START};
use super::on::Queries;
use super::program::detail_frame;
use super::ticks_to_ns;

/// Part slots (8192 timestamps): a detail frame opens about 300 parts.
const PARTS: u32 = 2048;
/// How often the frame hook reads the closed slots.
const SCAN: Duration = Duration::from_millis(250);
/// How often the report is written (several detail frames per period).
const REPORT: Duration = Duration::from_secs(5);
/// The age at which an unread slot or an unmatched execute is given up.
const STALE: Duration = Duration::from_secs(3);
/// Op sets per kind in the log line.
const TOP: usize = 4;

enum Slot {
    Free,
    Armed { ticket: u64, frame: u64, compute: bool, since: Instant },
    Closed { ticket: u64, since: Instant, rec: PartRecord },
    /// Accounted; kept for its execute's stretches.
    Read { ticket: u64, since: Instant, ends: Option<(u64, u64)>, frame: u64, mask: u16 },
}

impl Slot {
    fn ticket(&self) -> u64 {
        match self {
            Slot::Free => 0,
            Slot::Armed { ticket, .. } | Slot::Closed { ticket, .. } | Slot::Read { ticket, .. } => *ticket,
        }
    }
}

struct Exec {
    timer: usize,
    seq: u64,
    compute: bool,
    items: Vec<Option<(u32, u64)>>,
    values: Option<(u64, u64)>,
    since: Instant,
}

struct Inner {
    slots: Vec<Slot>,
    next: usize,
    tickets: u64,
    /// Closed parts by their native list, until an execute carries them.
    waiting: HashMap<usize, (u32, u64)>,
    execs: Vec<Exec>,
    ledger: Ledger,
    scanned: Instant,
    since: Instant,
    period: u64,
}

struct Heap {
    queries: Queries,
    frequency: u64,
    inner: Mutex<Inner>,
}

// SAFETY: a slot's mapped values are touched by the CPU only while it is
// reserved (zeroing) or read under `inner`; the COM objects are
// free-threaded.
unsafe impl Send for Heap {}
// SAFETY: as above.
unsafe impl Sync for Heap {}

static HEAP: OnceLock<Heap> = OnceLock::new();
static FILE: OnceLock<PathBuf> = OnceLock::new();
/// Entries of `waiting` (the execute hook's fast test).
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// Execute records waiting for their timer values.
static EXECS: AtomicUsize = AtomicUsize::new(0);

/// Creates the part heap (once).
pub(super) fn init(device: &ID3D12Device, frequency: u64) {
    if HEAP.get().is_some() {
        return;
    }
    match Queries::create(device, PARTS * u32::from(PER_PART)) {
        Ok(queries) => {
            let now = Instant::now();
            let inner = Inner {
                slots: (0..PARTS).map(|_| Slot::Free).collect(),
                next: 0,
                tickets: 0,
                waiting: HashMap::new(),
                execs: Vec::new(),
                ledger: Ledger::default(),
                scanned: now,
                since: now,
                period: 0,
            };
            let _ = HEAP.set(Heap { queries, frequency, inner: Mutex::new(inner) });
        }
        Err(e) => tracing::warn!(error = %e, "gpu list heap not created: lists run unsplit"),
    }
}

/// Names `gpu-lists.tsv` (once); truncated with its header.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, tsv_header());
    }
}

fn base(slot: u32) -> u32 {
    slot * u32::from(PER_PART)
}

fn stamp(heap: &Heap, list: &ID3D12GraphicsCommandList, slot: u32, index: u16) {
    // SAFETY: an open list and the live heap; the index is inside it.
    unsafe { list.EndQuery(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, base(slot) + u32::from(index)) };
}

/// A part opens on `list` (a reset or the far side of a cut): in a detail
/// generation it takes a slot and writes its `START`.
pub fn open(list: &ID3D12GraphicsCommandList, part: &mut Part, compute: bool) {
    *part = Part::default();
    let frame = super::marker_on::presented();
    if !detail_frame(frame) {
        return;
    }
    let Some(heap) = HEAP.get() else { return };
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    let count = inner.slots.len();
    let Some(at) = (0..count).map(|step| (inner.next + step) % count).find(|&at| matches!(inner.slots[at], Slot::Free)) else {
        inner.ledger.refused += 1;
        return;
    };
    inner.tickets += 1;
    let ticket = inner.tickets;
    inner.slots[at] = Slot::Armed { ticket, frame, compute, since: Instant::now() };
    inner.next = (at + 1) % count;
    drop(inner);
    heap.queries.clear_range(base(at as u32) as usize, usize::from(PER_PART));
    part.open((at as u32, ticket));
    stamp(heap, list, at as u32, START);
}

/// The part's first call: its `FIRST`.
pub fn first(list: &ID3D12GraphicsCommandList, part: &Part) {
    if let (Some(heap), Some((slot, _))) = (HEAP.get(), part.slot) {
        stamp(heap, list, slot, FIRST);
    }
}

/// The part's close begins (before the measuring build's own close work):
/// its `CLOSE` (and `FIRST` for a passless part, so every value resolved
/// was written).
pub fn close_begin(list: &ID3D12GraphicsCommandList, part: &Part) {
    let (Some(heap), Some((slot, _))) = (HEAP.get(), part.slot) else { return };
    if !part.first {
        stamp(heap, list, slot, FIRST);
    }
    stamp(heap, list, slot, CLOSE);
}

/// The part's last command: its `END`, the slot's resolve, and the part
/// handed to its slot and to the execute matching.
pub fn close_end(list: &ID3D12GraphicsCommandList, part: &mut Part) {
    let Some(heap) = HEAP.get() else { return };
    let Some((slot, ticket)) = part.take() else { return };
    stamp(heap, list, slot, END);
    let start = base(slot);
    // SAFETY: an open list, the live heap and readback; the range is inside
    // both and every query in it was written by this part.
    unsafe {
        list.ResolveQueryData(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, start, u32::from(PER_PART), &heap.queries.readback, 8 * u64::from(start))
    };
    let raw = list.cast::<ID3D12CommandList>().map(|l| l.as_raw() as usize).unwrap_or(0);
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    let Slot::Armed { ticket: armed, frame, compute, .. } = inner.slots[slot as usize] else { return };
    if armed != ticket {
        return;
    }
    let rec = PartRecord { compute_list: compute, frame, first: part.first, ops: part.ops, before: part.before };
    inner.slots[slot as usize] = Slot::Closed { ticket, since: Instant::now(), rec };
    if raw != 0 {
        inner.waiting.insert(raw, (slot, ticket));
        WAITING.store(inner.waiting.len(), Ordering::Relaxed);
    }
}

/// A timed execute `seq` of the timer at `timer`: when it carries detail
/// parts, the lists in order are kept for its stretches.
pub fn note_execute(timer: usize, seq: u64, compute: bool, lists: &[Option<ID3D12CommandList>]) {
    if WAITING.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(heap) = HEAP.get() else { return };
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    let items: Vec<Option<(u32, u64)>> =
        lists.iter().map(|l| l.as_ref().and_then(|l| inner.waiting.remove(&(l.as_raw() as usize)))).collect();
    WAITING.store(inner.waiting.len(), Ordering::Relaxed);
    if items.iter().all(Option::is_none) {
        return;
    }
    inner.execs.push(Exec { timer, seq, compute, items, values: None, since: Instant::now() });
    EXECS.store(inner.execs.len(), Ordering::Relaxed);
}

/// The timer values of execute `seq` arrived.
pub fn timer_read(timer: usize, seq: u64, begin: u64, end: u64) {
    if EXECS.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(heap) = HEAP.get() else { return };
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(e) = inner.execs.iter_mut().find(|e| e.timer == timer && e.seq == seq) {
        e.values = Some((begin, end));
    }
}

/// One presented frame: reads the slots at most every [`SCAN`] and writes
/// the report every [`REPORT`].
pub fn tick() {
    let Some(heap) = HEAP.get() else { return };
    let now = Instant::now();
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    if now.duration_since(inner.scanned) < SCAN {
        return;
    }
    inner.scanned = now;
    scan(heap, &mut inner, now);
    super::timeline_on::flush(now);
    if now.duration_since(inner.since) >= REPORT {
        inner.since = now;
        inner.period += 1;
        report(&inner.ledger, inner.period);
        inner.ledger.clear();
    }
}

fn scan(heap: &Heap, inner: &mut Inner, now: Instant) {
    let ns = |t: u64| ticks_to_ns(t, heap.frequency);
    let Inner { slots, waiting, execs, ledger, .. } = inner;
    for (at, slot) in slots.iter_mut().enumerate() {
        if let Slot::Armed { since, .. } = slot {
            // A list that never closed its part (released while recording).
            if now.duration_since(*since) >= STALE * 4 {
                ledger.lost += 1;
                *slot = Slot::Free;
            }
            continue;
        }
        if let Slot::Closed { ticket, since, rec } = slot {
            let values = heap.queries.values(base(at as u32) as usize, usize::from(PER_PART));
            if part_ready(&values, true) {
                let times = part_times(&values, rec.first);
                match &times {
                    Some(t) => ledger.part(rec, t, ns),
                    None => ledger.torn += 1,
                }
                *slot = Slot::Read { ticket: *ticket, since: *since, ends: times.map(|t| (t.start, t.end)), frame: rec.frame, mask: rec.ops.mask() };
            } else if now.duration_since(*since) >= STALE {
                ledger.lost += 1;
                *slot = Slot::Free;
            }
        }
    }
    execs.retain(|e| {
        let Some(timer) = e.values else {
            return now.duration_since(e.since) < STALE;
        };
        let mut items = Vec::with_capacity(e.items.len());
        // The detail parts of the execute, for the cross-queue timeline.
        let mut parts: Vec<(u64, u16, (u64, u64))> = Vec::new();
        let mut frame = None;
        for item in &e.items {
            let ends = match item {
                Some((at, ticket)) => match &slots[*at as usize] {
                    Slot::Closed { ticket: t, .. } if t == ticket => return now.duration_since(e.since) < STALE,
                    Slot::Read { ticket: t, ends, frame: f, mask, .. } if t == ticket => {
                        frame.get_or_insert(*f);
                        if let Some(ends) = ends {
                            parts.push((*ticket, *mask, *ends));
                        }
                        *ends
                    }
                    _ => None,
                },
                None => None,
            };
            items.push(ends);
        }
        ledger.execute(e.compute, e.items.len(), &stretches(timer, &items), ns);
        if let Some(frame) = frame {
            super::timeline_on::record(e.timer, e.seq, frame, timer, &parts);
        }
        false
    });
    EXECS.store(execs.len(), Ordering::Relaxed);
    let referenced: Vec<(u32, u64)> = execs.iter().flat_map(|e| e.items.iter().flatten().copied()).collect();
    for (at, slot) in slots.iter_mut().enumerate() {
        if let Slot::Read { ticket, since, .. } = slot {
            let held = referenced.contains(&(at as u32, *ticket)) || waiting.values().any(|w| *w == (at as u32, *ticket));
            if !held || now.duration_since(*since) >= STALE {
                *slot = Slot::Free;
            }
        }
    }
    waiting.retain(|_, (at, ticket)| slots[*at as usize].ticket() == *ticket);
    WAITING.store(waiting.len(), Ordering::Relaxed);
}

fn report(ledger: &Ledger, period: u64) {
    enginehook_contract::elog!(perf, info, "{}", report_line(ledger, false, TOP));
    if ledger.executes[1] > 0 || ledger.rows.keys().any(|k| k.0) {
        enginehook_contract::elog!(perf, info, "{}", report_line(ledger, true, TOP));
    }
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(tsv_rows(period, ledger).as_bytes());
}
