//! Where the CPU side of each frame goes (measuring build): one
//! `frame-cpu.tsv` row per presented frame, beside `frame-times.tsv` and
//! joined to it by the frame index.
//!
//! - the submit phases: frame begin to the first execute, last execute to the
//!   present call, executes and lists of the frame;
//! - waits and costs by the role of the thread they ran on ([`Kind`], timed
//!   with [`by_role!`](crate::by_role)): `ms`, `n` and a cell
//!   `render=4.10/2 submit=0.01/1` (ms / events);
//! - the same for the calls the title makes into our system layer, one kind
//!   per [`Area`] ([`entry`](crate::entry));
//! - per-frame differences of counters the app names in [`start`]
//!   (`<name>_ms`, `<name>_n`);
//! - CPU time of the title's frame threads ([`follow`]: `cpu_<slot>_ms`), from
//!   `QueryThreadCycleTime` at the present. A thread that spins in `mwaitx`
//!   counts as running.
//!
//! `tsc` is the raw time stamp counter at the present and `ticks_per_ms` its
//! rate: other recorders (the sampler) join on it.
//!
//! Cost: a role timer is two TSC reads and two uncontended atomic adds; the
//! present reads the totals and one cycle count per followed thread (up to
//! about 3 us each while the thread runs). `probe_us` is that cost, measured.
//! Formatting is on the writer thread; a full channel drops the row.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::clock;
use crate::counter::Counter;
use crate::entry::{AREAS, Area};
use crate::roles::{ROLES, Role, current};

/// What a role timer measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// The title's CPU wait on a queue fence value.
    FenceWait,
    /// Waiting for a stored read or its decode.
    ReadWait,
    /// One block of the DirectStorage page drain.
    StreamBlock,
    /// The native `Close` of a command list.
    ListClose,
    /// The title's `Sleep`. The main thread sleeps only while it polls for the
    /// end of the render stage: a frame's wall time less this is its update
    /// and the exchange after it, also in frames the GPU holds.
    Sleep,
    /// One whole create of the resource book (`book/create`), by the thread
    /// that asked: the per-frame `create_ms` counts every thread together,
    /// also the pool thread that makes textures ahead.
    Create,
}

/// The kinds of [`Kind`]; the areas of [`Area`] follow them.
const WAITS: usize = 6;
/// Number of kinds.
pub const KINDS: usize = WAITS + AREAS;
const KIND_NAMES: [&str; KINDS] = {
    let mut names = ["fence_wait", "read_wait", "stream_block", "list_close", "sleep", "book_create", "", "", "", "", "", "", ""];
    let mut i = 0;
    while i < AREAS {
        names[WAITS + i] = Area::ALL[i].name();
        i += 1;
    }
    names
};

/// Counters a row can follow.
pub const WATCHED: usize = 12;

/// The followed threads, in column order; the recording workers in the order
/// they were found.
const SLOTS: [(&str, Role); 9] = [
    ("main", Role::Main),
    ("render", Role::Render),
    ("submit", Role::Submit),
    ("placement", Role::Placement),
    ("rec0", Role::Record),
    ("rec1", Role::Record),
    ("rec2", Role::Record),
    ("rec3", Role::Record),
    ("rec4", Role::Record),
];

/// Ticks and events of one kind on one role's threads.
#[repr(align(64))]
struct Cell {
    ticks: AtomicU64,
    events: AtomicU64,
}

static CELLS: [[Cell; ROLES]; KINDS] =
    [const { [const { Cell { ticks: AtomicU64::new(0), events: AtomicU64::new(0) } }; ROLES] }; KINDS];

/// Times to its drop, on the calling thread's role. Made by
/// [`by_role!`](crate::by_role).
pub struct RoleTimer {
    kind: Kind,
    start: u64,
}

impl RoleTimer {
    #[inline]
    pub fn start(kind: Kind) -> Self {
        Self { kind, start: clock::ticks() }
    }
}

impl Drop for RoleTimer {
    #[inline]
    fn drop(&mut self) {
        book(self.kind as usize, KIND_NAMES[self.kind as usize], self.start);
    }
}

#[inline]
fn book(kind: usize, name: &'static str, start: u64) {
    let end = clock::ticks();
    crate::hitch::span(name, start, end);
    let ticks = clock::elapsed(start, end);
    let cell = &CELLS[kind][current() as usize];
    cell.ticks.fetch_add(ticks, Relaxed);
    cell.events.fetch_add(1, Relaxed);
}

/// A `Sleep` of the title from `start` to `end`.
#[inline]
pub(crate) fn slept(start: u64, end: u64) {
    let cell = &CELLS[Kind::Sleep as usize][current() as usize];
    cell.ticks.fetch_add(clock::elapsed(start, end), Relaxed);
    cell.events.fetch_add(1, Relaxed);
}

/// One call into `area`, of the function `name`, that started at TSC `start`
/// ends now.
#[inline]
pub(crate) fn area_call(area: Area, name: &'static str, start: u64) {
    book(WAITS + area as usize, name, start);
}

/// Calls booked to `area` so far.
#[cfg(test)]
pub(crate) fn area_calls(area: Area) -> u64 {
    CELLS[WAITS + area as usize].iter().map(|cell| cell.events.load(Relaxed)).sum()
}

// The submit phases; TSC ticks, 0: none.
static FIRST_EXECUTE: AtomicU64 = AtomicU64::new(0);
static LAST_EXECUTE: AtomicU64 = AtomicU64::new(0);
static LAST_BEFORE_PRESENT: AtomicU64 = AtomicU64::new(0);
static PRESENT_BEGIN: AtomicU64 = AtomicU64::new(0);
static EXECUTES: AtomicU64 = AtomicU64::new(0);
static LISTS: AtomicU64 = AtomicU64::new(0);

/// The engine opened a frame.
#[inline]
pub(crate) fn began() {
    FIRST_EXECUTE.store(0, Relaxed);
}

/// The present call starts at `now`.
#[inline]
pub(crate) fn presenting(now: u64) {
    LAST_BEFORE_PRESENT.store(LAST_EXECUTE.load(Relaxed), Relaxed);
    PRESENT_BEGIN.store(now, Relaxed);
}

/// One `ExecuteCommandLists` of `lists` lists starts, on any queue. The
/// phases take only the present thread's executes (the title's batches), the
/// counts all of them.
#[inline]
pub fn executed(lists: usize) {
    EXECUTES.fetch_add(1, Relaxed);
    LISTS.fetch_add(lists as u64, Relaxed);
    if crate::perf::thread_id() == crate::perf::heartbeat().present_thread {
        let now = clock::ticks();
        if FIRST_EXECUTE.load(Relaxed) == 0 {
            FIRST_EXECUTE.store(now, Relaxed);
        }
        LAST_EXECUTE.store(now, Relaxed);
    }
}

/// A followed thread: its id and an open handle (never closed: the present
/// may be reading it).
struct Followed {
    tid: AtomicU32,
    handle: AtomicUsize,
}

static FOLLOWED: [Followed; SLOTS.len()] =
    [const { Followed { tid: AtomicU32::new(0), handle: AtomicUsize::new(0) } }; SLOTS.len()];

/// Follows thread `tid`'s CPU time per frame when its role has a free column.
/// Called by the role scanner.
#[cfg(windows)]
pub(crate) fn follow(tid: u32, role: Role) {
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    let free = SLOTS.iter().zip(&FOLLOWED).find(|((_, of), f)| *of == role && f.tid.load(Relaxed) == 0);
    let Some((_, slot)) = free else { return };
    // SAFETY: plain open of a thread of this process.
    let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid) };
    if !handle.is_null() {
        slot.tid.store(tid, Relaxed);
        slot.handle.store(handle as usize, Release);
    }
}

/// Stops following a thread that ended.
#[cfg(windows)]
pub(crate) fn unfollow(tid: u32) {
    if let Some(slot) = FOLLOWED.iter().find(|f| f.tid.load(Relaxed) == tid) {
        slot.handle.store(0, Release);
        slot.tid.store(0, Relaxed);
    }
}

#[cfg(windows)]
fn cycles(slot: &Followed) -> Option<(u32, u64)> {
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let handle = slot.handle.load(Acquire);
    if handle == 0 {
        return None;
    }
    let mut cycles = 0u64;
    // SAFETY: a thread handle that is never closed and a live out pointer.
    (unsafe { QueryThreadCycleTime(handle as _, &mut cycles) } != 0).then(|| (slot.tid.load(Relaxed), cycles))
}

#[cfg(not(windows))]
fn cycles(_slot: &Followed) -> Option<(u32, u64)> {
    None
}

/// Ticks and events.
type Pair = (u64, u64);

/// One frame's record; times in TSC ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Frame {
    frame: u64,
    at: u64,
    begin: u64,
    begin_to_execute: Option<u64>,
    execute_to_present: Option<u64>,
    executes: u64,
    lists: u64,
    kinds: [[Pair; ROLES]; KINDS],
    watched: [Pair; WATCHED],
    cpu: [Option<u64>; SLOTS.len()],
    probe: u64,
}

/// The running totals at the previous present.
#[derive(Default)]
struct Before {
    executes: u64,
    lists: u64,
    kinds: [[Pair; ROLES]; KINDS],
    watched: [Pair; WATCHED],
    cpu: [Option<(u32, u64)>; SLOTS.len()],
}

struct Recorder {
    tx: SyncSender<Frame>,
    watched: Vec<&'static Counter>,
    before: Mutex<Before>,
    dropped: AtomicU64,
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

fn since(now: Pair, before: &mut Pair) -> Pair {
    let old = std::mem::replace(before, now);
    (now.0.wrapping_sub(old.0), now.1.wrapping_sub(old.1))
}

/// The threads that lead a frame, of those followed: main, render, submit.
#[cfg(windows)]
pub(crate) fn frame_threads() -> impl Iterator<Item = u32> {
    FOLLOWED[..3].iter().map(|f| f.tid.load(Relaxed)).filter(|tid| *tid != 0)
}

/// One frame was presented at TSC `at`, `cpu` ticks after its begin. Answers
/// the followed threads' ids and CPU cycles (0: none).
pub(crate) fn presented(frame: u64, at: u64, cpu: Option<u64>) -> [(u32, u64); SLOTS.len()] {
    let none = [(0, 0); SLOTS.len()];
    let Some(recorder) = RECORDER.get() else { return none };
    let start = clock::ticks();
    // One thread presents; a second one at the same time loses its row.
    let Ok(mut before) = recorder.before.try_lock() else { return none };
    let before = &mut *before;
    let begin = cpu.map_or(0, |cpu| at - cpu);
    let first = FIRST_EXECUTE.load(Relaxed);
    let last = LAST_BEFORE_PRESENT.swap(0, Relaxed);
    let presenting = PRESENT_BEGIN.load(Relaxed);
    let mut row = Frame {
        frame,
        at,
        begin,
        begin_to_execute: (begin != 0 && first >= begin && first <= at).then(|| first - begin),
        execute_to_present: (last != 0 && begin != 0 && last >= begin && presenting >= last).then(|| presenting - last),
        ..Frame::default()
    };
    let executes = since((EXECUTES.load(Relaxed), LISTS.load(Relaxed)), &mut (before.executes, before.lists));
    (row.executes, row.lists) = executes;
    before.executes = before.executes.wrapping_add(executes.0);
    before.lists = before.lists.wrapping_add(executes.1);
    for (kind, cells) in CELLS.iter().enumerate() {
        for (role, cell) in cells.iter().enumerate() {
            let now = (cell.ticks.load(Relaxed), cell.events.load(Relaxed));
            row.kinds[kind][role] = since(now, &mut before.kinds[kind][role]);
        }
    }
    for (i, counter) in recorder.watched.iter().enumerate() {
        let totals = counter.totals();
        row.watched[i] = since((totals.ticks, totals.events), &mut before.watched[i]);
    }
    for (i, slot) in FOLLOWED.iter().enumerate() {
        let now = cycles(slot);
        row.cpu[i] = match (before.cpu[i], now) {
            (Some((old_tid, old)), Some((tid, new))) if old_tid == tid && new >= old => Some(new - old),
            _ => None,
        };
        before.cpu[i] = now;
    }
    row.probe = clock::elapsed(start, clock::ticks());
    if recorder.tx.try_send(row).is_err() {
        recorder.dropped.fetch_add(1, Relaxed);
    }
    before.cpu.map(Option::unwrap_or_default)
}

fn header(watched: &[&str]) -> String {
    let mut out = String::from("frame\ttsc\tticks_per_ms\tbegin_tsc\tbegin_to_exec_ms\texec_to_present_ms\texecutes\tlists");
    for name in KIND_NAMES {
        let _ = write!(out, "\t{name}_ms\t{name}_n\t{name}_by");
    }
    for name in watched {
        let _ = write!(out, "\t{name}_ms\t{name}_n");
    }
    for (name, _) in SLOTS {
        let _ = write!(out, "\tcpu_{name}_ms");
    }
    out.push_str("\tprobe_us\tdropped\n");
    out
}

fn line(row: &Frame, watched: usize, ticks_per_ms: f64, dropped: u64) -> String {
    let ms = |ticks: u64| ticks as f64 / ticks_per_ms;
    let cell = |ticks: Option<u64>| ticks.map(|t| format!("{:.3}", ms(t))).unwrap_or_default();
    let mut out = format!(
        "{}\t{}\t{ticks_per_ms:.1}\t{}\t{}\t{}\t{}\t{}",
        row.frame,
        row.at,
        row.begin,
        cell(row.begin_to_execute),
        cell(row.execute_to_present),
        row.executes,
        row.lists
    );
    for roles in &row.kinds {
        let (ticks, events) = roles.iter().fold((0, 0), |sum, r| (sum.0 + r.0, sum.1 + r.1));
        let _ = write!(out, "\t{:.3}\t{events}\t", ms(ticks));
        let mut first = true;
        for (role, (ticks, events)) in Role::ALL.iter().zip(roles).filter(|(_, (_, events))| *events != 0) {
            let space = if std::mem::take(&mut first) { "" } else { " " };
            let _ = write!(out, "{space}{}={:.3}/{events}", role.name(), ms(*ticks));
        }
    }
    for (ticks, events) in &row.watched[..watched] {
        let _ = write!(out, "\t{:.3}\t{events}", ms(*ticks));
    }
    for cpu in row.cpu {
        let _ = write!(out, "\t{}", cell(cpu));
    }
    let _ = writeln!(out, "\t{:.1}\t{dropped}", ms(row.probe) * 1e3);
    out
}

/// Starts the writer into `path` (truncated). `watched`: column name and
/// counter, at most [`WATCHED`]. Once; a later call is ignored.
pub fn start(path: &Path, watched: &[(&'static str, &'static Counter)]) -> std::io::Result<()> {
    if RECORDER.get().is_some() {
        return Ok(());
    }
    let watched = &watched[..watched.len().min(WATCHED)];
    let names: Vec<&str> = watched.iter().map(|(name, _)| *name).collect();
    let mut out = BufWriter::with_capacity(64 << 10, File::create(path)?);
    out.write_all(header(&names).as_bytes())?;
    out.flush()?;
    let (tx, rx) = sync_channel::<Frame>(256);
    let columns = watched.len();
    std::thread::Builder::new().name("enginehook-frame-cpu".into()).spawn(move || write_loop(&rx, &mut out, columns))?;
    let _ = RECORDER.set(Recorder {
        tx,
        watched: watched.iter().map(|(_, counter)| *counter).collect(),
        before: Mutex::default(),
        dropped: AtomicU64::new(0),
    });
    Ok(())
}

fn write_loop(rx: &Receiver<Frame>, out: &mut BufWriter<File>, watched: usize) {
    let start = (Instant::now(), clock::ticks());
    let mut flushed = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(row) => {
                let ticks_per_ms = clock::rate(start, (Instant::now(), clock::ticks())) * 1e6;
                let dropped = RECORDER.get().map_or(0, |r| r.dropped.load(Relaxed));
                // A failed write loses a measurement, not the frame.
                let _ = out.write_all(line(&row, watched, ticks_per_ms, dropped).as_bytes());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if flushed.elapsed() >= Duration::from_secs(1) {
            let _ = out.flush();
            flushed = Instant::now();
        }
    }
    let _ = out.flush();
}

#[cfg(test)]
#[path = "frame_cpu/tests.rs"]
mod tests;
