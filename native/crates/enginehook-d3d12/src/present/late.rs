//! The late frames of every build: one log line a minute, only for a minute
//! that had some, and the run's totals at its end and in every stop.
//!
//! What is late: [`enginehook_contract::late`], from [`SEEN_US`] on. Left out
//! are the boot, loading screens and the frame that spans one
//! ([`crate::pipeline::in_play`]); the title's menus are not told apart.
//!
//! The present notes each frame in a ring ([`presented`]): a clock read and a
//! few relaxed atomics, no lock, no allocation. The heap reserve thread takes
//! them out once a second ([`Reader`], from
//! [`crate::machine::memory::memory_watch`]), judges them and writes the line.
//!
//! Beside them go what [`super::record`] knows of the present and of the
//! frame's input, for the readers with a [`Cursor`].
//!
//! The benchmark reads the same ring with a [`Cursor`] of its own, and so does
//! the frame log ([`super::frame_log`]).
//!
//! What a late frame is counted under; one frame can stand under several:
//!
//! - **waited for the GPU**: the title's threads stood blocked on the GPU's
//!   fence ([`waited_for_gpu`]) for at least half of the time the frame took
//!   over the usual. Measured, so it tells a frame the GPU held from one the
//!   CPU held; it does not tell why the GPU took long (its own work, or
//!   another program's);
//! - **over the VRAM budget**: by the last reading, a second old at most;
//! - **compiling**: a driver compile ran or ended during it.
//!
//! "The GPU the limit" is of all frames, not of the late ones: the share
//! whose present found the GPU still on the frame before. Near 100 the GPU
//! sets the frame rate and that mark says nothing about one late frame.
//!
//! A frame the pacer holds for a minimised window is no frame in play: its
//! 33 ms are wanted, and the first thirty would all be late.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError, TryLockError};
use std::time::Instant;

use super::record::{self, Known};
use enginehook_contract::late::{BEFORE, is_late, usual};
use enginehook_contract::progress::now_ms;

/// Frames the ring holds between two readings a second apart.
const RING: usize = 4096;
/// A frame this short is not late to anybody, whatever the ones before took
/// (menus at hundreds of frames a second).
const SEEN_US: u64 = 10_000;

const PLAY: u64 = 1 << 32;
const GPU: u64 = 1 << 33;
const VRAM: u64 = 1 << 34;
const COMPILE: u64 = 1 << 35;
/// The GPU wait: [`WAIT_UNIT_US`] each, 16 bits (4 s at most).
const WAIT_SHIFT: u32 = 40;
const WAIT_MOST: u64 = 0xFFFF;
const WAIT_UNIT_US: u64 = 64;

/// Presented frames: microseconds in the low half, the marks and the GPU
/// wait above.
struct Ring {
    frames: [AtomicU64; RING],
    /// The two words of [`Known`].
    known: [[AtomicU64; 2]; RING],
    written: AtomicU64,
}

impl Ring {
    const fn new() -> Self {
        Self { frames: [const { AtomicU64::new(0) }; RING], known: [const { [const { AtomicU64::new(0) }; 2] }; RING], written: AtomicU64::new(0) }
    }

    #[inline]
    fn push(&self, us: u64, marks: u64, known: &Known) {
        let n = self.written.load(Relaxed);
        let [times, shown] = &self.known[n as usize % RING];
        times.store(known.word(), Relaxed);
        shown.store(known.shown.map_or(0, record::Shown::word), Relaxed);
        self.frames[n as usize % RING].store(us.min(u64::from(u32::MAX)) | marks, Relaxed);
        self.written.store(n + 1, std::sync::atomic::Ordering::Release);
    }
}

static FRAMES: Ring = Ring::new();
/// The last present, microseconds from the first (from 1; 0: none yet).
static LAST_US: AtomicU64 = AtomicU64::new(0);
static GPU_BEHIND: AtomicBool = AtomicBool::new(false);
/// Compiles done at the last present.
static COMPILED: AtomicU64 = AtomicU64::new(0);
/// Time the title's threads stood blocked on the GPU since the last present.
static GPU_WAIT_US: AtomicU64 = AtomicU64::new(0);

/// A thread of the title was blocked this long on the GPU's fence. Only a
/// wait that blocked tells; two threads blocked at once count twice.
#[inline]
pub(crate) fn waited_for_gpu(us: u64) {
    GPU_WAIT_US.fetch_add(us, Relaxed);
}

/// Whether the card still had the frame before when this one was prepared.
/// The lane knows it from the fence value it reads anyway.
#[inline]
pub(super) fn gpu_behind(behind: bool) {
    GPU_BEHIND.store(behind, Relaxed);
}

/// Notes one presented frame of the title. The title presents from one thread.
#[inline]
pub(super) fn presented() {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1;
    let last = LAST_US.swap(now, Relaxed);
    let compiled = crate::pipeline::compiles_done();
    let ended = COMPILED.swap(compiled, Relaxed) != compiled;
    let waited = GPU_WAIT_US.swap(0, Relaxed);
    let known = record::take();
    if last == 0 {
        return;
    }
    let mark = |holds: bool, bit: u64| if holds { bit } else { 0 };
    FRAMES.push(
        now.saturating_sub(last),
        mark(crate::pipeline::in_play() && !super::pacer::held_minimised(), PLAY)
            | (waited.div_ceil(WAIT_UNIT_US).min(WAIT_MOST) << WAIT_SHIFT)
            | mark(GPU_BEHIND.load(Relaxed), GPU)
            | mark(crate::machine::memory::memory_watch::over_budget(), VRAM)
            | mark(ended || crate::pipeline::compiling_now(), COMPILE),
        &known,
    );
}

/// One presented frame, as noted at its present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentedFrame {
    /// Since the present before.
    pub us: u32,
    /// The card had not finished the frame before.
    pub gpu_behind: bool,
    /// The title's threads stood blocked on the GPU this long in it.
    pub gpu_wait_us: u32,
    pub over_budget: bool,
    pub compiling: bool,
    /// Not a loading screen, the boot or a minimised window's held frame.
    pub in_play: bool,
    /// Its input, its hold, its present.
    pub known: Known,
}

/// A second reader of the frames, from where it was made.
pub struct Cursor {
    read: u64,
}

impl Cursor {
    pub fn here() -> Self {
        Self::on(&FRAMES)
    }

    fn on(ring: &Ring) -> Self {
        Self { read: ring.written.load(std::sync::atomic::Ordering::Acquire) }
    }

    /// Hands out the frames since the last time; how many the ring no longer
    /// held.
    pub fn take(&mut self, each: impl FnMut(PresentedFrame)) -> u64 {
        self.take_from(&FRAMES, each)
    }

    fn take_from(&mut self, ring: &Ring, mut each: impl FnMut(PresentedFrame)) -> u64 {
        let written = ring.written.load(std::sync::atomic::Ordering::Acquire);
        let first = self.read.max(written.saturating_sub(RING as u64 / 2));
        let lost = first - self.read;
        for n in first..written {
            let noted = ring.frames[n as usize % RING].load(Relaxed);
            let [times, shown] = &ring.known[n as usize % RING];
            each(PresentedFrame {
                us: noted as u32,
                gpu_behind: noted & GPU != 0,
                gpu_wait_us: wait_us(noted) as u32,
                over_budget: noted & VRAM != 0,
                compiling: noted & COMPILE != 0,
                in_play: noted & PLAY != 0,
                known: Known::of_words(times.load(Relaxed), shown.load(Relaxed)),
            });
        }
        self.read = written;
        lost
    }
}

/// The GPU wait noted with a frame, microseconds.
fn wait_us(noted: u64) -> u64 {
    (noted >> WAIT_SHIFT & WAIT_MOST) * WAIT_UNIT_US
}

/// The card's and the PC's memory at one reading, bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Room {
    pub vram: u64,
    pub budget: u64,
    pub commit_left: u64,
}

/// What a minute, or the run, had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally {
    frames: u64,
    us: u64,
    /// Frames whose present found the GPU on the frame before, of all.
    behind: u64,
    late: u64,
    /// What the late frames took over the usual, together.
    over_us: u64,
    /// The longest late frame, its GPU wait and when it was read.
    worst_us: u64,
    worst_wait_us: u64,
    worst_ms: u64,
    /// Late frames that waited for the GPU half of their time over or more.
    gpu: u64,
    vram: u64,
    compile: u64,
    compiles: u64,
    longest_ms: u64,
    /// The tightest reading of the card, and the least commit left.
    room: Option<Room>,
}

impl Tally {
    /// One frame in play; `over`: what a late one took over the usual.
    fn frame(&mut self, us: u64, marks: u64, over: Option<u64>, now_ms: u64) {
        self.frames += 1;
        self.us += us;
        self.behind += u64::from(marks & GPU != 0);
        let Some(over) = over else { return };
        let waited = wait_us(marks);
        self.late += 1;
        self.over_us += over;
        if us > self.worst_us {
            (self.worst_us, self.worst_wait_us, self.worst_ms) = (us, waited, now_ms);
        }
        self.gpu += u64::from(waited * 2 >= over);
        self.vram += u64::from(marks & VRAM != 0);
        self.compile += u64::from(marks & COMPILE != 0);
    }

    /// One reading's compiles and memory.
    fn second(&mut self, compiles: u64, longest_ms: u64, room: Room) {
        self.compiles += compiles;
        self.longest_ms = self.longest_ms.max(longest_ms);
        let over = |r: &Room| r.vram as i128 - r.budget as i128;
        let held = self.room.get_or_insert(room);
        let commit_left = held.commit_left.min(room.commit_left);
        if over(&room) > over(held) {
            *held = room;
        }
        held.commit_left = commit_left;
    }

    fn text(&self, over: &str, now_ms: u64) -> String {
        let mut out = format!(
            "frames, {over}: {} in play, mean {:.1} ms, the GPU the limit in {} %; {} late",
            self.frames,
            self.us as f64 / self.frames.max(1) as f64 / 1e3,
            self.behind * 100 / self.frames.max(1),
            self.late
        );
        if self.late != 0 {
            let _ = write!(
                out,
                " (over 1.5 times the usual, {} ms over it together), worst {} ms with {} ms of waiting for the GPU, {} s before this line; of the late ones {} waited for the GPU, {} over the VRAM budget, {} while compiling",
                self.over_us / 1000,
                self.worst_us / 1000,
                self.worst_wait_us / 1000,
                now_ms.saturating_sub(self.worst_ms) / 1000,
                self.gpu,
                self.vram,
                self.compile
            );
        }
        let _ = write!(out, "; driver compiles {}", self.compiles);
        if self.compiles != 0 {
            let _ = write!(out, ", longest {} ms", self.longest_ms);
        }
        if let Some(room) = self.room {
            let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
            let _ = write!(
                out,
                "; at the tightest VRAM {:.1} of {:.1} GiB, commit left {:.1} GiB",
                gib(room.vram),
                gib(room.budget),
                gib(room.commit_left)
            );
        }
        out
    }
}

/// The run so far, as last read; a stop reads it on its own thread.
static RUN: Mutex<Option<Tally>> = Mutex::new(None);

/// Whether the last reading found a late frame in play.
static LATE: AtomicBool = AtomicBool::new(false);

/// Whether a frame in play was late in the second before the last reading,
/// which is a second old at most.
#[inline]
pub(crate) fn late_lately() -> bool {
    LATE.load(Relaxed)
}

/// The reading side, on the heap reserve thread.
pub(crate) struct Reader {
    read: u64,
    /// The newest frames in play, and how many were noted.
    before: [u64; BEFORE],
    noted: usize,
    playing: bool,
    compiled: u64,
    minute: Tally,
    run: Tally,
}

impl Reader {
    pub(crate) fn new() -> Self {
        Self {
            read: 0,
            before: [0; BEFORE],
            noted: 0,
            playing: false,
            compiled: 0,
            minute: Tally::default(),
            run: Tally::default(),
        }
    }

    /// One reading, once a second.
    pub(crate) fn read(&mut self, now_ms: u64, room: Room) {
        let (done, longest_ms) = (crate::pipeline::compiles_done(), crate::pipeline::take_longest_compile_ms());
        let late = self.run.late;
        self.take(&FRAMES, (done, longest_ms), now_ms, room);
        LATE.store(self.run.late != late, Relaxed);
        // Work that gave way to the frames is taken up again from here: it waits
        // for this reading, not in a loop.
        crate::pipeline::second_read();
        if self.run.frames != 0 {
            *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(self.run);
        }
    }

    fn take(&mut self, ring: &Ring, (done, longest_ms): (u64, u64), now_ms: u64, room: Room) {
        let written = ring.written.load(std::sync::atomic::Ordering::Acquire);
        // Frames the ring no longer holds are lost, never read as others.
        self.read = self.read.max(written.saturating_sub(RING as u64 / 2));
        let frames = self.run.frames;
        while self.read < written {
            self.frame(ring.frames[self.read as usize % RING].load(Relaxed), now_ms);
            self.read += 1;
        }
        let compiles = done - self.compiled;
        self.compiled = done;
        // The compiles of a load are not the play's.
        if self.run.frames != frames {
            for tally in [&mut self.minute, &mut self.run] {
                tally.second(compiles, longest_ms, room);
            }
        }
    }

    fn frame(&mut self, noted: u64, now_ms: u64) {
        let us = noted & u64::from(u32::MAX);
        let was = std::mem::replace(&mut self.playing, noted & PLAY != 0);
        if !self.playing || !was {
            // A load, or the frame that spans its end: the usual starts anew.
            self.noted = 0;
            return;
        }
        let mut before = self.before;
        let usual = usual(&mut before[..self.noted.min(BEFORE)]);
        let over = (us >= SEEN_US && is_late(us, usual)).then(|| us - usual);
        self.before[self.noted % BEFORE] = us;
        self.noted += 1;
        for tally in [&mut self.minute, &mut self.run] {
            tally.frame(us, noted, over, now_ms);
        }
    }

    /// The line of the interval that ends now, `ms` long; `None` for one
    /// without a late frame.
    pub(crate) fn line(&mut self, now_ms: u64, ms: u64) -> Option<String> {
        let minute = std::mem::take(&mut self.minute);
        (minute.late != 0).then(|| minute.text(&format!("last {} s", ms / 1000), now_ms))
    }
}

/// The run's totals; `None` before any frame in play, or while they are being
/// written (a stop never waits).
fn run_text() -> Option<String> {
    let run = match RUN.try_lock() {
        Ok(run) => *run,
        Err(TryLockError::Poisoned(run)) => *run.into_inner(),
        Err(TryLockError::WouldBlock) => None,
    }?;
    Some(run.text("whole run", now_ms()))
}

/// Adds the run's totals to a stop's lines.
#[cold]
pub(crate) fn report(out: &mut String) {
    if let Some(text) = run_text() {
        out.push_str(&text);
        out.push('\n');
    }
}

/// Writes the run's totals, at the title's end.
#[cold]
pub fn log_run() {
    if let Some(text) = run_text() {
        enginehook_contract::elog!(perf, info, "{text}");
    }
}

#[cfg(test)]
#[path = "late_tests.rs"]
mod tests;
