//! Measuring and diagnostics builds: the group counts of the mesh records the
//! GPU writes, against the D3D12 limit of 65,535 groups per dimension.
//!
//! The adapter notes each execute with its record's address (the shared pool
//! is CPU memory) and the bound its CPU knows. The present closes the frame
//! with the direct queue's fence value; a reader thread waits for that value
//! and reads the final counts, before the title's own fence frees the
//! records for a later frame. No wait on a title thread, nothing read back
//! from video memory: about 20 ns per execute.
//!
//! A record is read again when the next frame is complete, for a list
//! recorded in one frame and submitted in the next. By then the pool has often
//! handed it out again and it holds other data (counts of 4,294,967,295 in
//! nearly every run), so the second read raises no maximum.

use std::cell::Cell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};

use crate::fence::FenceTimeline;
use crate::measure::mesh_change::{self, Change, Key};
use crate::measure::shadow_lights;

/// The D3D12 group limit per dimension.
pub const LIMIT: u32 = 65_535;
/// Bound of an execute whose limit no CPU value gives.
pub const UNKNOWN: u32 = u32::MAX;

/// Frames kept: the ones in flight and the one being recorded.
const FRAMES: usize = 4;
/// Executes kept per frame (about 2,500 in a dense scene).
const ENTRIES: usize = 8192;
/// Longest wait for a frame's fence before the reader gives the frame up.
const WAIT_MS: u32 = 2_000;
/// Shift of the pipeline change in an entry's word.
const CHANGE: u32 = 56;
/// Shift of the light part ([`crate::measure::shadow_lights::tag`]) in an entry's word;
/// the title's phase below it is a draw-list index, 91 at most.
const TAG: u32 = 40;
/// Entry bit: the record was empty at its first read.
const WAS_EMPTY: u64 = 1 << 52;
/// Bins of the bound histogram by their largest bound; the next two are
/// larger ones and unknown ones.
const BINS: [u32; 9] = [0, 16, 32, 64, 128, 256, 512, 1024, LIMIT];
const CELLS: usize = BINS.len() + 2;
/// Records per frame in the device-removed report.
const WORST: usize = 8;

/// Who writes the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    /// The batch-cull ring: video memory, only its bound is known here.
    Ring,
    /// The shared pool, drawn with its batch.
    Pool,
    /// The shared pool, drawn by the call that does not name its mesh.
    PoolCard,
}

impl Producer {
    const ALL: [Self; 3] = [Self::Ring, Self::Pool, Self::PoolCard];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ring => "ring",
            Self::Pool => "pool",
            Self::PoolCard => "pool-card",
        }
    }
}

/// One execute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Execute {
    pub producer: Producer,
    pub phase: u16,
    /// The record in CPU memory; 0 when the CPU cannot read it.
    pub record: usize,
    /// Most groups the record can hold, or [`UNKNOWN`].
    pub bound: u32,
    /// Set by [`executed`]; [`Change::Unseen`] in a note.
    pub change: Change,
}

impl Execute {
    fn packed(&self) -> u64 {
        u64::from(self.bound) | u64::from(self.phase & 0xFF) << 32 | (self.producer as u64) << 48 | (self.change as u64) << CHANGE
    }

    fn unpacked(record: usize, word: u64) -> Self {
        let producer = Producer::ALL[(word >> 48 & 0xF) as usize % Producer::ALL.len()];
        let change = Change::ALL[(word >> CHANGE) as usize % Change::ALL.len()];
        Self { producer, phase: (word >> 32) as u16 & 0xFF, record, bound: word as u32, change }
    }

    /// The count in the record now; `None` for a record the CPU cannot read
    /// or one that is not `(x, 1, 1)` (handed out for something else).
    fn groups(&self) -> Option<u32> {
        if self.record == 0 {
            return None;
        }
        // SAFETY: the adapter's checked address in the title's arena, mapped
        // for the whole run; the GPU may be writing it, a torn word is not
        // possible (aligned dwords).
        let words: [u32; 3] = std::array::from_fn(|i| unsafe { (self.record as *const u32).add(i).read_volatile() });
        (words[1..] == [1, 1]).then_some(words[0])
    }
}

/// The most groups `instances` of a mesh of `meshlets` add to one record:
/// each instance adds the mesh at most once, rounded up to whole 64-meshlet
/// entries in the arm whose output did not fit.
pub fn pool_bound(instances: u32, meshlets: u32) -> u32 {
    let entries = u64::from(instances) * u64::from(meshlets.div_ceil(64)) * 64;
    u32::try_from(entries).unwrap_or(UNKNOWN - 1).min(UNKNOWN - 1)
}

struct Frame {
    number: AtomicU64,
    used: AtomicU32,
    /// The fence value that ends it; 0 while it is recorded.
    fence: AtomicU64,
    entries: [(AtomicUsize, AtomicU64); ENTRIES],
}

impl Frame {
    const fn new() -> Self {
        Self {
            number: AtomicU64::new(0),
            used: AtomicU32::new(0),
            fence: AtomicU64::new(0),
            entries: [const { (AtomicUsize::new(0), AtomicU64::new(0)) }; ENTRIES],
        }
    }

    fn executes(&self) -> impl Iterator<Item = Execute> + '_ {
        let used = (self.used.load(Ordering::Acquire) as usize).min(ENTRIES);
        self.entries[..used].iter().map(|(record, word)| Execute::unpacked(record.load(Ordering::Relaxed), word.load(Ordering::Relaxed)))
    }
}

static LOG: [Frame; FRAMES] = [const { Frame::new() }; FRAMES];
static NOW: AtomicU64 = AtomicU64::new(0);

/// The presented frame being recorded.
pub fn now() -> u64 {
    NOW.load(Ordering::Relaxed)
}

fn frame(number: u64) -> &'static Frame {
    &LOG[(number % FRAMES as u64) as usize]
}

thread_local! {
    /// The entry this thread noted and has not recorded yet.
    static NOTED: Cell<Option<&'static AtomicU64>> = const { Cell::new(None) };
}

/// The list records a mesh execute with pipeline `key`: classifies the noted
/// one, if there is one. An execute no hook notes only moves the comparison on.
#[inline]
pub fn executed(list: usize, key: Key) {
    let change = mesh_change::step(list, NOW.load(Ordering::Relaxed), key);
    if let Some(word) = NOTED.take() {
        word.fetch_or((change as u64) << CHANGE, Ordering::Release);
    }
}

/// Pool records whose final count the CPU knew to be 0: no execute was made.
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Counts a pool record that is not drawn because it is empty.
#[inline]
pub fn skipped() {
    SKIPPED.fetch_add(1, Ordering::Relaxed);
}

/// Notes one execute on the thread that is about to record it.
#[inline]
pub fn note(execute: Execute) {
    shadow_lights::mesh((execute.record == 0 && execute.bound != UNKNOWN).then_some(execute.bound));
    let frame = frame(NOW.load(Ordering::Relaxed));
    let at = frame.used.fetch_add(1, Ordering::Relaxed) as usize;
    if let Some((record, word)) = frame.entries.get(at) {
        record.store(execute.record, Ordering::Relaxed);
        word.store(execute.packed() | u64::from(shadow_lights::tag()) << TAG, Ordering::Release);
        NOTED.set(Some(word));
    }
}

/// The largest value of one kind and the execute that had it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Most {
    pub value: u32,
    pub frame: u64,
    pub execute: Execute,
}

fn raise(most: &mut Option<Most>, value: u32, frame: u64, execute: Execute) {
    if most.is_none_or(|m| m.value < value) {
        *most = Some(Most { value, frame, execute });
    }
}

/// One producer's executes over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub executes: u64,
    /// Executes with no bound.
    pub unknown: u64,
    pub groups: Option<Most>,
    pub bound: Option<Most>,
    /// Records whose count, and executes whose bound, is over [`LIMIT`].
    pub groups_over: u64,
    pub bound_over: u64,
    /// Records with more groups than their bound: a reused record, or a
    /// bound that does not hold.
    pub past_bound: u64,
    /// Executes whose final count was read, and those of them that drew
    /// nothing, by [`Change`].
    pub read: [u64; Change::ALL.len()],
    pub empty: [u64; Change::ALL.len()],
    /// Records of `empty` that held a count one frame later: written after the
    /// first read, or handed out again. At most this many were not empty.
    pub refilled: u64,
    /// Executes by [`Change`] and bound bin.
    pub bins: [[u64; CELLS]; Change::ALL.len()],
}

/// The bin of a bound.
fn bin(bound: u32) -> usize {
    if bound == UNKNOWN { BINS.len() + 1 } else { BINS.iter().position(|&most| bound <= most).unwrap_or(BINS.len()) }
}

/// A bin's name: its bounds.
fn bin_name(bin: usize) -> String {
    match bin {
        0 => "0".into(),
        _ if bin < BINS.len() => format!("{}-{}", BINS[bin - 1] + 1, BINS[bin]),
        _ if bin == BINS.len() => format!("{}+", LIMIT + 1),
        _ => "unknown".into(),
    }
}

impl Sums {
    /// Adds an execute of a completed frame; `first` the first time it is
    /// read, `groups` its record's count.
    pub fn add(&mut self, frame: u64, execute: Execute, groups: Option<u32>, first: bool) {
        let known = execute.bound != UNKNOWN;
        if !first {
            return;
        }
        if let Some(x) = groups {
            raise(&mut self.groups, x, frame, execute);
            self.read[execute.change as usize] += 1;
            self.empty[execute.change as usize] += u64::from(x == 0);
            self.groups_over += u64::from(x > LIMIT);
            self.past_bound += u64::from(known && x > execute.bound);
        }
        self.executes += 1;
        self.bins[execute.change as usize][bin(execute.bound)] += 1;
        if known {
            raise(&mut self.bound, execute.bound, frame, execute);
            self.bound_over += u64::from(execute.bound > LIMIT);
        } else {
            self.unknown += 1;
        }
    }
}

/// A period: the sums by [`Producer`], and the executes past [`ENTRIES`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Period {
    pub sums: [Sums; Producer::ALL.len()],
    pub frames: u64,
    pub lost: u64,
    /// Empty pool records without an execute ([`skipped`]).
    pub skipped: u64,
    /// Final groups by [`shadow_lights::tag`], at the first read.
    pub tagged: [u64; shadow_lights::TAGS],
}

static PERIOD: Mutex<Period> = Mutex::new(Period { sums: [Sums { executes: 0, unknown: 0, groups: None, bound: None, groups_over: 0, bound_over: 0, past_bound: 0, read: [0; Change::ALL.len()], empty: [0; Change::ALL.len()], refilled: 0, bins: [[0; CELLS]; Change::ALL.len()] }; 3], frames: 0, lost: 0, skipped: 0, tagged: [0; shadow_lights::TAGS] });

/// The largest count and bound of the run, for the log and the report.
static RUN: Mutex<[Option<Most>; 2]> = Mutex::new([None; 2]);

/// The finished frames since the last call.
pub fn take() -> Period {
    let mut period = std::mem::take(&mut *PERIOD.lock().unwrap_or_else(PoisonError::into_inner));
    period.skipped = SKIPPED.swap(0, Ordering::Relaxed);
    period
}

/// The rows of a period in `gpu-cull.tsv` ([`crate::measure::gpu_time::cull`]'s
/// columns): `count` executes, `max`, `over` the limit; `mean` holds the phase
/// of the largest one. An `empty-issued` row holds the executes whose count was
/// read and, in `over`, those that drew nothing; `empty-skipped` the empty
/// records that had no execute; `empty-refilled` how many of the first may have
/// been read too early.
pub fn rows(p: &Period, period: u64) -> String {
    let mut out = String::new();
    for (producer, s) in Producer::ALL.iter().zip(&p.sums).filter(|(_, s)| s.executes > 0) {
        let name = producer.name();
        for (kind, most, count, over) in
            [("final-groups", s.groups, s.executes, s.groups_over), ("group-bound", s.bound, s.executes - s.unknown, s.bound_over)]
        {
            if let Some(m) = most {
                let _ = writeln!(out, "{period}\t{kind}\t{name}\t{}\t{count}\t\t\t\t{}\t{over}\t{}", p.frames, m.value, m.execute.phase);
            }
        }
        for (change, bins) in Change::ALL.iter().zip(&s.bins) {
            for (bin, n) in bins.iter().enumerate().filter(|(_, n)| **n > 0) {
                let _ = writeln!(out, "{period}\tbound-bin\t{name}/{}/{}\t{}\t{n}\t\t\t\t\t\t", change.name(), bin_name(bin), p.frames);
            }
        }
        for ((change, read), empty) in Change::ALL.iter().zip(s.read).zip(s.empty).filter(|((_, read), _)| *read > 0) {
            let _ = writeln!(out, "{period}\tempty-issued\t{name}/{}\t{}\t{read}\t\t\t\t\t{empty}\t", change.name(), p.frames);
        }
        for (key, n) in [("no-bound", s.unknown), ("past-bound", s.past_bound), ("empty-refilled", s.refilled)] {
            if n > 0 {
                let _ = writeln!(out, "{period}\t{key}\t{name}\t{}\t{n}\t\t\t\t\t\t", p.frames);
            }
        }
    }
    if p.skipped > 0 {
        let _ = writeln!(out, "{period}\tempty-skipped\tpool\t{}\t{}\t\t\t\t\t\t", p.frames, p.skipped);
    }
    if p.lost > 0 {
        let _ = writeln!(out, "{period}\tlost\tmesh-executes\t{}\t{}\t\t\t\t\t\t", p.frames, p.lost);
    }
    out
}

/// Logs a run maximum when it reaches a new power of two or the limit.
fn announce(p: &Period) {
    let mut run = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = [|s: &Sums| s.groups, |s: &Sums| s.bound].map(|of| p.sums.iter().filter_map(of).max_by_key(|m| m.value));
    for ((most, now), what) in run.iter_mut().zip(now).zip(["final group count", "group bound"]) {
        let Some(now) = now.filter(|now| most.is_none_or(|m| m.value < now.value)) else { continue };
        let step = |v: u32| (v > LIMIT, v.checked_ilog2());
        if most.is_none_or(|m| step(m.value) != step(now.value)) {
            tracing::info!(
                groups = now.value,
                over_limit = now.value > LIMIT,
                producer = now.execute.producer.name(),
                phase = now.execute.phase,
                bound = now.execute.bound,
                frame = now.frame,
                "mesh records: largest {what} so far"
            );
        }
        *most = Some(now);
    }
}

/// Reads the executes of frame `number` into `p`; a frame already reused is
/// skipped.
fn read(p: &mut Period, number: u64, first: bool) {
    let log = frame(number);
    if log.number.load(Ordering::Acquire) == number {
        read_log(p, log, number, first);
    }
}

fn read_log(p: &mut Period, log: &Frame, number: u64, first: bool) {
    for (execute, (_, word)) in log.executes().zip(&log.entries) {
        let (sums, groups) = (&mut p.sums[execute.producer as usize], execute.groups());
        sums.add(number, execute, groups, first);
        if let Some(x) = groups.filter(|_| first) {
            let tag = (word.load(Ordering::Relaxed) >> TAG) as usize & 0xFF;
            p.tagged[tag % shadow_lights::TAGS] += u64::from(x);
        }
        match groups {
            Some(0) if first => _ = word.fetch_or(WAS_EMPTY, Ordering::Relaxed),
            Some(1..) if !first => sums.refilled += u64::from(word.load(Ordering::Relaxed) & WAS_EMPTY != 0),
            _ => {}
        }
    }
    if first {
        p.frames += 1;
        p.lost += u64::from(log.used.load(Ordering::Relaxed).saturating_sub(ENTRIES as u32));
    }
}

type Closed = (u64, u64, Arc<dyn FenceTimeline>);

fn reader(frames: &mpsc::Receiver<Closed>) {
    while let Ok((number, value, timeline)) = frames.recv() {
        // Removed device or a stalled queue: the report reads the log itself.
        if timeline.wait_for(value, WAIT_MS).is_err() {
            continue;
        }
        let mut p = Period::default();
        read(&mut p, number, true);
        if number > 0 {
            read(&mut p, number - 1, false);
        }
        announce(&p);
        let mut total = PERIOD.lock().unwrap_or_else(PoisonError::into_inner);
        merge(&mut total, &p);
    }
}

fn merge(total: &mut Period, p: &Period) {
    total.frames += p.frames;
    total.lost += p.lost;
    total.skipped += p.skipped;
    for (t, n) in total.tagged.iter_mut().zip(p.tagged) {
        *t += n;
    }
    for (t, s) in total.sums.iter_mut().zip(&p.sums) {
        t.executes += s.executes;
        t.unknown += s.unknown;
        t.groups_over += s.groups_over;
        t.bound_over += s.bound_over;
        t.past_bound += s.past_bound;
        t.refilled += s.refilled;
        for (t, s) in t.read.iter_mut().chain(&mut t.empty).zip(s.read.iter().chain(&s.empty)) {
            *t += s;
        }
        for (t, s) in t.bins.iter_mut().flatten().zip(s.bins.iter().flatten()) {
            *t += s;
        }
        for (most, m) in [(&mut t.groups, s.groups), (&mut t.bound, s.bound)] {
            if let Some(m) = m {
                raise(most, m.value, m.frame, m.execute);
            }
        }
    }
}

/// Ends the frame whose last submission signals `value` on `timeline` (the
/// present's own copy), and starts the next.
pub fn present(timeline: &Arc<dyn FenceTimeline>, value: u64) {
    static READER: OnceLock<Option<mpsc::Sender<Closed>>> = OnceLock::new();
    let ended = NOW.load(Ordering::Relaxed);
    frame(ended).fence.store(value, Ordering::Release);
    let next = frame(ended + 1);
    next.used.store(0, Ordering::Relaxed);
    next.fence.store(0, Ordering::Relaxed);
    next.number.store(ended + 1, Ordering::Release);
    NOW.store(ended + 1, Ordering::Release);
    let reader = READER.get_or_init(|| {
        let (send, receive) = mpsc::channel();
        let started = std::thread::Builder::new().name("mesh-groups".into()).spawn(move || reader(&receive));
        started.inspect_err(|e| tracing::warn!(error = %e, "mesh group reader not started: final counts unread")).ok().map(|_| send)
    });
    if let Some(reader) = reader {
        let _ = reader.send((ended, value, timeline.clone()));
    }
}

/// The device-removed report: the run's maxima, and of the latest frames the
/// executes with the largest count or bound, read from the records now.
pub fn report(out: &mut String) {
    let run = *RUN.lock().unwrap_or_else(PoisonError::into_inner);
    for (most, what) in run.iter().zip(["count", "bound"]) {
        if let Some(m) = most {
            let _ = writeln!(out, "mesh-groups run largest {what}={} {} frame={}", m.value, line(&m.execute, None), m.frame);
        }
    }
    let now = NOW.load(Ordering::Acquire);
    for number in (now.saturating_sub(FRAMES as u64 - 1)..=now).rev() {
        let log = frame(number);
        if log.number.load(Ordering::Acquire) != number {
            continue;
        }
        let mut executes: Vec<(Execute, Option<u32>)> = log.executes().map(|e| (e, e.groups())).collect();
        let _ = writeln!(
            out,
            "mesh-groups frame={number} fence={} executes={} (fence 0: still being recorded; largest first; \
             only the frame that stopped holds its own counts, a finished frame's records hold other data)",
            log.fence.load(Ordering::Acquire),
            log.used.load(Ordering::Relaxed)
        );
        // A count over the limit first, then by count or bound.
        executes.sort_by_key(|(e, x)| {
            let bound = if e.bound == UNKNOWN { 0 } else { e.bound };
            std::cmp::Reverse((x.unwrap_or(0) > LIMIT, x.unwrap_or(0).max(bound)))
        });
        for (e, x) in executes.iter().take(WORST) {
            let _ = writeln!(out, "mesh-groups   {}", line(e, *x));
        }
    }
}

fn line(e: &Execute, x: Option<u32>) -> String {
    let number = |v: Option<u32>| v.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
    let bound = (e.bound != UNKNOWN).then_some(e.bound);
    let over = if x.is_some_and(|x| x > LIMIT) { " OVER-LIMIT" } else { "" };
    format!("{} phase={} record={:#x} x={} bound={}{over}", e.producer.name(), e.phase, e.record, number(x), number(bound))
}

#[cfg(test)]
#[path = "tests/mesh_groups.rs"]
mod tests;
