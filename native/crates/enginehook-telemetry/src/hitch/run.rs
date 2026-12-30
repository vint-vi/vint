//! The threads of the hitch report: one looks where the frame's threads are
//! while a frame runs late, one finds the late frames, reads the system a few
//! times a second and writes the files. The frame path hands over one small
//! record per present and never writes or waits.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use enginehook_contract::late;

use super::chain::{Busy, Event, Frame, Kind, NO_CPU, Thread, walk};
use super::system::{self, Reading};
use super::text::{EVENTS_HEADER, HEADER, Hitch, Look};
use super::{LATE_MS, is_late, ring, who};
use crate::clock;
use crate::roles::{Role, role_of};
use crate::stall::{Places, Sampler};

/// CPU cycles of the followed threads at a present: thread id (0: none), cycles.
pub(crate) type Cycles = [(u32, u64); 9];

/// What the present hands over.
#[derive(Clone, Copy, Debug)]
struct Record {
    frame: Frame,
    memory: Option<(u32, u64)>,
    cycles: Cycles,
    /// Ticks this recording took on the present thread.
    cost: u64,
}

/// Frames after a late one that are waited for before it is written.
const AFTER: u64 = 6;
/// Frames either side of a late one whose events are written.
const SIDE: usize = 2;
/// Frames remembered.
const FRAMES: usize = 256;
/// The writer's round.
const ROUND: Duration = Duration::from_millis(50);
/// Time between two readings of the process list.
const SYSTEM: Duration = Duration::from_millis(250);
/// Bytes of `hitch-events.tsv` per run; the report goes on past it.
const EVENT_BYTES: usize = 512 << 20;
/// How often a late frame is looked at, and how many times at most.
const LOOK: Duration = Duration::from_millis(4);
const LOOKS: u32 = 25;

static TX: OnceLock<SyncSender<Record>> = OnceLock::new();
static LOST: AtomicU64 = AtomicU64::new(0);
/// A frame older than this is late (ticks; 0: not known yet).
static LATE: AtomicU64 = AtomicU64::new(0);
static LOOKED: Mutex<VecDeque<(u64, u32, Vec<usize>)>> = Mutex::new(VecDeque::new());
static GPU: Mutex<VecDeque<Busy>> = Mutex::new(VecDeque::new());
/// QPC and TSC at the start, for the GPU's times.
static ORIGIN: OnceLock<(i64, u64)> = OnceLock::new();
static VIDEO: OnceLock<fn() -> Option<[u64; 2]>> = OnceLock::new();

/// Registers the reading of video memory: bytes in use and the budget. The
/// first one wins.
pub fn set_video_memory(read: fn() -> Option<[u64; 2]>) {
    let _ = VIDEO.set(read);
}

fn qpc() -> i64 {
    let mut now = 0;
    // SAFETY: a live out pointer; the call cannot fail.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now
}

/// One execute's GPU time, from QPC to the clock of the events.
pub(super) fn gpu(lane: &'static str, begin_qpc: u64, end_qpc: u64) {
    let Some((qpc0, tsc0)) = ORIGIN.get().copied() else { return };
    let (qpc1, tsc1) = (qpc(), clock::ticks());
    if qpc1 <= qpc0 {
        return;
    }
    let rate = clock::elapsed(tsc0, tsc1) as f64 / (qpc1 - qpc0) as f64;
    // Counted back from now, so an error of the rate stays small.
    let at = |q: u64| tsc1.saturating_sub(((qpc1 as f64 - q as f64) * rate).max(0.0) as u64);
    let mut held = GPU.lock().unwrap_or_else(PoisonError::into_inner);
    if held.len() == 16 << 10 {
        held.pop_front();
    }
    held.push_back(Busy { lane, begin: at(begin_qpc), end: at(end_qpc) });
}

/// One frame was presented at TSC `at`, `wall` ticks after the one before.
pub(crate) fn presented(frame: u64, at: u64, wall: Option<u64>, cycles: Cycles) {
    let Some(tx) = TX.get() else { return };
    ring::mark(at);
    let Some(wall) = wall else { return };
    let frame = Frame { frame, begin: at - wall, end: at, tid: crate::perf::thread_id() };
    let memory = system::memory();
    let cost = clock::elapsed(at, clock::ticks());
    if let Err(TrySendError::Full(_)) = tx.try_send(Record { frame, memory, cycles, cost }) {
        LOST.fetch_add(1, Relaxed);
    }
}

/// A report file, behind the privacy filter.
type Report = enginehook_contract::privacy::Lines<BufWriter<File>>;

/// Starts the report into `dir`: `hitches.txt`, `hitches.tsv` and
/// `hitch-events.tsv`. `title` names a title address, `emit` writes a log
/// line. Once.
pub fn start(dir: &Path, title: fn(usize) -> Option<String>, emit: fn(&str)) -> std::io::Result<()> {
    if TX.get().is_some() {
        return Ok(());
    }
    let _ = ORIGIN.set((qpc(), clock::ticks()));
    let create = |name: &str, header: &str| -> std::io::Result<Report> {
        let mut out = enginehook_contract::privacy::Lines::new(BufWriter::with_capacity(256 << 10, File::create(dir.join(name))?));
        out.write_all(header.as_bytes())?;
        out.flush()?;
        Ok(out)
    };
    let files = Files {
        text: create("hitches.txt", "")?,
        rows: create("hitches.tsv", HEADER)?,
        events: create("hitch-events.tsv", EVENTS_HEADER)?,
        event_bytes: 0,
    };
    let (tx, rx) = sync_channel(1024);
    std::thread::Builder::new().name("telemetry-hitch".into()).spawn(move || Writer::new(files, title, emit).run(&rx))?;
    std::thread::Builder::new().name("telemetry-hitch-look".into()).spawn(look)?;
    let _ = TX.set(tx);
    Ok(())
}

/// Looks where the frame's threads are, every [`LOOK`] of a late frame.
fn look() {
    let mut sampler = Sampler::new();
    let (mut frame, mut looks) = (0, 0);
    loop {
        std::thread::sleep(LOOK);
        let late = LATE.load(Relaxed);
        let (presents, last) = crate::perf::last_present();
        if presents != frame {
            (frame, looks) = (presents, 0);
        }
        if late == 0 || presents == 0 || looks == LOOKS || clock::ticks().saturating_sub(last) < late {
            continue;
        }
        looks += 1;
        for tid in crate::frame_cpu::frame_threads() {
            let at = clock::ticks();
            let stack = sampler.stack(tid, 32);
            let mut held = LOOKED.lock().unwrap_or_else(PoisonError::into_inner);
            if held.len() == 1024 {
                held.pop_front();
            }
            held.push_back((at, tid, stack.frames));
        }
    }
}

struct Files {
    text: Report,
    rows: Report,
    events: Report,
    event_bytes: usize,
}

struct Writer {
    files: Files,
    places: Places,
    emit: fn(&str),
    frames: VecDeque<Record>,
    late: VecDeque<(Record, u64)>,
    readings: VecDeque<Reading>,
    video: VecDeque<(u64, [u64; 2])>,
    /// Events up to this moment are written.
    written: u64,
    origin: Option<u64>,
    /// Hitches, unexplained ticks and hitch ticks so far.
    seen: (u64, u64, u64),
    cost: (u64, u64),
}

impl Writer {
    fn new(files: Files, title: fn(usize) -> Option<String>, emit: fn(&str)) -> Self {
        Self {
            files,
            places: Places::new(title),
            emit,
            frames: VecDeque::new(),
            late: VecDeque::new(),
            readings: VecDeque::new(),
            video: VecDeque::new(),
            written: 0,
            origin: None,
            seen: (0, 0, 0),
            cost: (0, 0),
        }
    }

    fn run(mut self, rx: &Receiver<Record>) {
        let start = (Instant::now(), clock::ticks());
        let mut buffer = vec![0u64; 128 << 10];
        let mut system_due = Instant::now();
        let mut told = Instant::now();
        loop {
            std::thread::sleep(ROUND);
            let per_ns = clock::rate(start, (Instant::now(), clock::ticks()));
            if start.0.elapsed() > Duration::from_secs(1) {
                ring::set_rate(per_ns);
            }
            let before = self.late.len();
            while let Ok(record) = rx.try_recv() {
                self.take(record, per_ns * 1e6);
            }
            if let Some(Some(video)) = VIDEO.get().map(|read| read()) {
                keep(&mut self.video, (clock::ticks(), video), 256);
            }
            // At once after a late frame: the readings then stand close to it.
            if self.late.len() > before || Instant::now() >= system_due {
                if let Some(reading) = system::read(&mut buffer) {
                    keep(&mut self.readings, reading, 32);
                }
                system_due = Instant::now() + SYSTEM;
            }
            let newest = self.frames.back().map_or(0, |r| r.frame.frame);
            let mut wrote = false;
            while let Some((record, median)) = self.late.front().copied() {
                // The frames after it carry its GPU times and thread readings.
                if newest < record.frame.frame + AFTER && clock::ticks().saturating_sub(record.frame.end) < (per_ns * 2e9) as u64 {
                    break;
                }
                self.late.pop_front();
                self.write(&record, median, per_ns * 1e6);
                wrote = true;
            }
            if wrote {
                // A failed write loses a measurement, not a frame.
                let _ = self.files.text.flush();
                let _ = self.files.rows.flush();
                let _ = self.files.events.flush();
            }
            if told.elapsed() > Duration::from_secs(30) && self.cost.1 != 0 {
                told = Instant::now();
                let ms = per_ns * 1e6;
                (self.emit)(&format!(
                    "hitches so far: {} frames, {:.0} ms, unexplained {:.0} ms; present record {:.1} us/frame, lost {}",
                    self.seen.0,
                    self.seen.2 as f64 / ms,
                    self.seen.1 as f64 / ms,
                    self.cost.0 as f64 / self.cost.1 as f64 / ms * 1e3,
                    LOST.load(Relaxed)
                ));
            }
        }
    }

    fn take(&mut self, record: Record, per_ms: f64) {
        self.origin.get_or_insert(record.frame.begin);
        self.cost = (self.cost.0 + record.cost, self.cost.1 + 1);
        let mut walls: Vec<u64> = self.frames.iter().rev().take(late::BEFORE).map(|r| r.frame.end - r.frame.begin).collect();
        let median = late::usual(&mut walls);
        LATE.store((LATE_MS * per_ms).max(median as f64 * 1.5) as u64, Relaxed);
        if is_late(record.frame.end - record.frame.begin, median, per_ms) {
            self.late.push_back((record, median));
        }
        keep(&mut self.frames, record, FRAMES);
    }

    /// The threads' events since `since`, with the CPU readings the presents
    /// took of the followed threads.
    fn threads(&self, since: u64) -> Vec<Thread> {
        let mut threads = ring::threads(since);
        for record in self.frames.iter().filter(|r| r.frame.end >= since) {
            for (tid, cycles) in record.cycles.iter().filter(|(tid, cycles)| *tid != 0 && *cycles != 0) {
                let at = record.frame.end;
                let mark = Event { kind: Kind::Mark, name: "", object: 0, value: 0, start: at, end: at, cycles: *cycles, cpu: NO_CPU };
                match threads.iter_mut().find(|t| t.tid == *tid) {
                    Some(t) => t.events.push(mark),
                    None => threads.push(Thread { tid: *tid, events: vec![mark], lapped: 0 }),
                }
            }
        }
        for thread in &mut threads {
            thread.events.sort_by_key(|e| e.end);
        }
        threads
    }

    fn write(&mut self, record: &Record, median: u64, per_ms: f64) {
        let frame = record.frame;
        let near = |by: i64| self.frames.iter().find(|r| r.frame.frame as i64 == frame.frame as i64 + by).map(|r| r.frame);
        let from = (1..=SIDE as i64).rev().find_map(|by| near(-by)).map_or(frame.begin, |f| f.begin);
        let to = (1..=SIDE as i64).rev().find_map(near).map_or(frame.end, |f| f.end);
        // A signal may be older than the frame it is waited for in.
        let threads = self.threads(from.saturating_sub((200.0 * per_ms) as u64));
        let gpu: Vec<Busy> = {
            let held = GPU.lock().unwrap_or_else(PoisonError::into_inner);
            held.iter().filter(|b| b.end > from && b.begin < frame.end).copied().collect()
        };
        let segments = walk(&threads, &frame, &gpu);
        let machine = self.machine(record, per_ms);
        self.places.refresh();
        let looked: Vec<_> = {
            let held = LOOKED.lock().unwrap_or_else(PoisonError::into_inner);
            held.iter().filter(|(at, ..)| *at >= frame.begin && *at <= frame.end).cloned().collect()
        };
        let looks: Vec<Look> = looked.into_iter().map(|(at, tid, frames)| Look { at, tid, chain: self.places.chain(&frames) }).collect();
        let waited = who::between(frame.begin, frame.end);
        let waiters: Vec<(usize, u64, String)> = waited.into_iter().map(|(n, object, frames)| (n, object, self.places.chain(&frames))).collect();
        let role = |tid| role_of(tid).unwrap_or(Role::Other).name();
        let hitch = Hitch {
            frame,
            t_s: frame.end.saturating_sub(self.origin.unwrap_or(frame.end)) as f64 / per_ms / 1e3,
            median,
            ticks_per_ms: per_ms,
            segments: &segments,
            threads: &threads,
            gpu: &gpu,
            gpu_from: from,
            role: &role,
            looks: &looks,
            waiters: &waiters,
            machine,
        };
        self.seen.0 += 1;
        self.seen.1 += super::chain::remainder(&segments);
        self.seen.2 += frame.end - frame.begin;
        let _ = self.files.text.write_all(hitch.block().as_bytes());
        let _ = self.files.rows.write_all(hitch.row().as_bytes());
        if self.files.event_bytes < EVENT_BYTES {
            let events = hitch.events(from.max(self.written), to);
            self.files.event_bytes += events.len();
            let _ = self.files.events.write_all(events.as_bytes());
            self.written = self.written.max(to);
            if self.files.event_bytes >= EVENT_BYTES {
                (self.emit)("hitch-events.tsv is full; later hitches are only in hitches.txt and hitches.tsv");
            }
        }
        (self.emit)(&hitch.line());
    }

    fn machine(&self, record: &Record, per_ms: f64) -> super::text::Machine {
        let Frame { begin, end, .. } = record.frame;
        let around = |a: &Reading, b: &Reading| system::between(a, b, per_ms);
        let first = self.readings.iter().rev().find(|r| r.at <= begin);
        let last = self.readings.iter().find(|r| r.at >= end);
        let mut out = first.zip(last).map(|(a, b)| around(a, b)).unwrap_or_default();
        let before = self.frames.iter().find(|r| r.frame.frame + 1 == record.frame.frame).and_then(|r| r.memory);
        let mib = |bytes: u64| bytes as f64 / (1 << 20) as f64;
        out.page_faults = record.memory.zip(before).map(|(now, before)| now.0.wrapping_sub(before.0));
        out.resident = record.memory.zip(before).map(|(now, before)| (mib(now.1), mib(now.1) - mib(before.1)));
        let first = self.video.iter().rev().find(|v| v.0 <= begin);
        let last = self.video.iter().find(|v| v.0 >= end);
        out.video = first.zip(last).map(|((_, a), (_, b))| (mib(b[0]), mib(b[0]) - mib(a[0]), mib(b[1])));
        out
    }
}

fn keep<T>(held: &mut VecDeque<T>, new: T, most: usize) {
    if held.len() == most {
        held.pop_front();
    }
    held.push_back(new);
}
