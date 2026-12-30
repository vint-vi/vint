//! Seam `measure/record-phases` (measuring build only): where the title's
//! render phase goes, list by list. Seven calls of the title are timed and
//! passed on as they are: in a recording worker its wait for the next batch,
//! its wait for a list's own event, the recording of a list and the signal
//! that its batch is over; in the render thread the start of a batch and its
//! waits for the lists and for the recorders.
//!
//! Cost: two clock reads around each timed call, sums with one writer each
//! (`sums`), no lock, no allocation, no system call. A row a second in
//! `record-phases.tsv`, from a thread of its own. Two frames in 64 are also
//! written list by list (`trace`, `record-trace.tsv`): there a list costs one
//! more system call at each end, for its time on the processor.

mod install;
mod sums;
mod trace;
#[cfg(test)]
mod tests;

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use enginehook_telemetry::{counters, stamp};

pub use install::{audit, install, install_table};
use sums::{Before, Book, HEADER, Own};

/// Seam of the calls.
pub const SEAM: &str = "measure/record-phases";

counters! {
    // The recording of one list, on any recorder: the time is wall time, so
    // a frame's sum less the recorders' processor time of that frame is the
    // time they were in a list and not running (`frame-cpu.tsv`).
    pub LIST = "record-phases/list";
    // One batch, from the render thread's start to its last recorder's done.
    pub BATCH = "record-phases/batch";
}

/// A call of the title with at most four register arguments, none of them a
/// float, and its answer in `rax`: every one of the seven.
type Call = extern "system" fn(usize, usize, usize, usize) -> usize;

/// The seven calls, in the order of [`install::FORMS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    RecorderStartWait,
    RecorderOwnWait,
    RecorderList,
    RecorderDone,
    RenderStart,
    RenderListWait,
    RenderRecorderWait,
    RenderSerialList,
    RenderSerialClose,
}

/// The title's function behind each call, set by `install` before the call
/// is redirected.
static TITLE: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];
/// Where a list record holds its kind (the row's `kind_offset`).
static KIND_AT: AtomicUsize = AtomicUsize::new(0);
/// Where a ring's entry holds its list's word of parts (the row's `budget_offset`).
static BUDGET_AT: AtomicUsize = AtomicUsize::new(0);

static BOOK: Book = Book::new();

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    fn GetCurrentThread() -> *mut core::ffi::c_void;
    fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
}

/// The calling thread's cycles on the processor.
fn on_cpu() -> u64 {
    let mut cycles = 0u64;
    // SAFETY: the pseudo handle of the calling thread and a live out pointer.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

/// The system's clock in microseconds: the clock of `gpu-executes.tsv`.
fn clock_us() -> f64 {
    let (mut now, mut frequency) = (0i64, 0i64);
    // SAFETY: live out pointers; neither call fails on a supported Windows.
    unsafe {
        QueryPerformanceCounter(&mut now);
        QueryPerformanceFrequency(&mut frequency);
    }
    now as f64 * 1e6 / frequency.max(1) as f64
}

/// The render thread handed a list on (`early_submit`): the entries the title
/// had put aside before and after, and the hand-on's two moments ([`stamp`]).
pub fn handed(before: u64, after: u64, from: u64, now: u64, on_cpu: u64) {
    BOOK.handed(before, after, from, now, on_cpu);
}

/// The render thread's cycles on the processor, in a traced batch; else 0
/// and no call. For the two ends of a hand-on.
pub fn render_on_cpu() -> u64 {
    if BOOK.render_traced() { on_cpu() } else { 0 }
}

thread_local! {
    static OWN: Own = const { Own::new() };
}

#[inline(always)]
fn title(form: Form) -> Call {
    // SAFETY: the title's function, set before the call was redirected.
    unsafe { std::mem::transmute::<usize, Call>(TITLE[form as usize].load(Relaxed)) }
}

extern "system" fn recorder_start_wait(a: usize, b: usize, c: usize, d: usize) -> usize {
    let from = stamp();
    let answer = title(Form::RecorderStartWait)(a, b, c, d);
    OWN.with(|own| BOOK.began(own, from, stamp()));
    answer
}

extern "system" fn recorder_own_wait(a: usize, b: usize, c: usize, d: usize) -> usize {
    let from = stamp();
    let answer = title(Form::RecorderOwnWait)(a, b, c, d);
    OWN.with(|own| BOOK.waited(own, from, stamp()));
    answer
}

/// `entry` is the ring's entry: its first word is the list record.
extern "system" fn recorder_list(entry: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: the worker calls with an entry it checked and whose list record
    // the title reads at the same offset in the function called.
    let kind = unsafe { ((*(entry as *const usize) + KIND_AT.load(Relaxed)) as *const u32).read_unaligned() };
    let traced = OWN.with(Own::traced);
    crate::first_list::list_begins(entry, kind);
    let before = if traced { on_cpu() } else { 0 };
    let from = stamp();
    let answer = title(Form::RecorderList)(entry, b, c, d);
    let now = stamp();
    let ran = if traced { on_cpu().saturating_sub(before) } else { 0 };
    // The list's parts as its recording left them: granted, used, from the pool.
    // SAFETY: the entry is the title's until the batch is over; an aligned word.
    let parts = unsafe { ((entry + BUDGET_AT.load(Relaxed)) as *const u32).read_volatile() };
    crate::first_list::list_ended(kind, parts);
    OWN.with(|own| BOOK.listed(own, kind, from, now, entry as u64, ran, parts));
    LIST.add_since(from);
    answer
}

extern "system" fn recorder_done(a: usize, b: usize, c: usize, d: usize) -> usize {
    // Before the signal: the render thread reads the batch after it.
    OWN.with(|own| BOOK.ended(own, stamp()));
    title(Form::RecorderDone)(a, b, c, d)
}

extern "system" fn render_start(a: usize, b: usize, c: usize, d: usize) -> usize {
    BOOK.asked(stamp(), enginehook_telemetry::frame_times::frame_index());
    title(Form::RenderStart)(a, b, c, d)
}

extern "system" fn render_list_wait(a: usize, b: usize, c: usize, d: usize) -> usize {
    let from = stamp();
    let answer = title(Form::RenderListWait)(a, b, c, d);
    BOOK.list_waited(from, stamp());
    crate::first_list::handed_on(a);
    answer
}

extern "system" fn render_recorder_wait(a: usize, b: usize, c: usize, d: usize) -> usize {
    let from = stamp();
    let answer = title(Form::RenderRecorderWait)(a, b, c, d);
    if let Some(began) = BOOK.recorder_waited(from, stamp()) {
        BATCH.add_since(began);
    }
    answer
}

/// A list the title records on the render thread itself: `record` is the
/// list record.
extern "system" fn render_serial_list(record: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: the walk calls with the record whose kind it has just read at
    // the same offset to tell that the list is not the workers'.
    let kind = unsafe { ((record + KIND_AT.load(Relaxed)) as *const u32).read_unaligned() };
    crate::first_list::serial_begins(kind);
    let from = stamp();
    let answer = title(Form::RenderSerialList)(record, b, c, d);
    BOOK.serial(kind, from, stamp());
    crate::first_list::serial_ended();
    answer
}

/// The close and hand-on of the list just recorded on the render thread.
extern "system" fn render_serial_close(a: usize, b: usize, c: usize, d: usize) -> usize {
    let from = stamp();
    let answer = title(Form::RenderSerialClose)(a, b, c, d);
    BOOK.serial_closed(from, stamp());
    answer
}

/// Starts the writer of `path`: every second the rows of what that second
/// added, and beside it `record-trace.tsv` with the traced frames' lines.
pub fn start(path: PathBuf) {
    let spawned = std::thread::Builder::new().name("record-phases".into()).spawn(move || {
        let Ok(mut file) = std::fs::File::create(&path) else { return };
        let _ = file.write_all(HEADER.as_bytes());
        let mut lines = std::fs::File::create(path.with_file_name("record-trace.tsv")).ok();
        if let Some(lines) = &mut lines {
            let _ = lines.write_all(trace::HEADER.as_bytes());
        }
        let mut read = [0u64; trace::LANES];
        let (start, first) = (Instant::now(), stamp());
        let (mut before, mut out) = (Before::default(), String::new());
        for second in 1.. {
            std::thread::sleep(Duration::from_secs(1));
            let ns = start.elapsed().as_nanos() as f64;
            let ticks_per_us = stamp().saturating_sub(first) as f64 * 1000.0 / ns;
            out.clear();
            BOOK.rows(second, enginehook_telemetry::perf::presents(), ticks_per_us.max(f64::MIN_POSITIVE), &mut before, &mut out);
            if file.write_all(out.as_bytes()).is_err() {
                return;
            }
            // A tick's moment on the system's clock, from this second's pair of the two.
            let (ticks_now, us_now) = (stamp(), clock_us());
            out.clear();
            BOOK.trace.rows(&mut read, |ticks| us_now - ticks_now.saturating_sub(ticks) as f64 / ticks_per_us, |ticks| ticks as f64 / ticks_per_us, &mut out);
            if let Some(lines) = &mut lines {
                let _ = lines.write_all(out.as_bytes());
            }
        }
    });
    if let Err(error) = spawned {
        enginehook_contract::elog!(perf, warn, "record phases not started: {error}");
    }
}
