//! The frame log: a file with one row for each presented frame, started and
//! ended by a key in play. For developers and testers.
//!
//! The present does nothing for it. Every build already notes each frame in
//! the late frames' ring ([`super::late`]); a recording is one more reader of
//! that ring ([`Cursor`]), a thread of its own that comes by every [`EVERY`],
//! turns the frames into rows and hands them to the system. So a frame costs
//! the same with the log on or off, but for that one question, and what was recorded up to the last visit
//! is in the file when the program is stopped. What the present thread does
//! do is the sign on the screen: [`shows`], one relaxed load a frame. While a
//! sign is up the counter's worker asks what it says ([`sign`]): a clock read,
//! no lock, and the words are the caller's.
//!
//! What a row holds is said in the file's head ([`COLUMNS_SAID`]). Only what
//! Windows says of the pictures shown is asked for the log, after each present
//! while one runs ([`super::record`]); nothing else is measured for it: a figure the normal build does not have (the card's
//! own time for a frame) is not in it.
//!
//! The words of the head and of the figures at the end are the caller's
//! ([`Start`]): they are the benchmark's, and this crate does not know the
//! settings.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::late::{Cursor, PresentedFrame};
use super::record;

/// Between two visits of the writer. The ring keeps 2048 frames for a late
/// reader: twenty thousand frames a second would be needed to lose one.
const EVERY: Duration = Duration::from_millis(100);
/// How long the sign of an ended recording stays.
const SHOWN_MS: u64 = 10_000;

/// The most a recording holds; reached, it ends by itself and says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub frames: usize,
    pub us: u64,
}

/// Half an hour, or as many frames as half an hour at 200 a second: a file of
/// about 35 MB and 20 MB of memory.
pub const LIMITS: Limits = Limits { frames: 360_000, us: 30 * 60 * 1_000_000 };

/// The rows' names.
pub const COLUMNS: &str = "time_s,frame_ms,gpu_wait_ms,gpu_busy,in_play,over_vram_budget,driver_compile,vram_mib,vram_budget_mib,pipelines_compiling,disk_waits,disk_wait_ms,input_to_present_ms,held_ms,present_call_ms,present_no,shown_no,shown_refresh";

/// What each column is, for the file's head.
pub const COLUMNS_SAID: &str = "\
time_s               when the frame was presented, seconds from the present before the first row
frame_ms             from the present before to this one
gpu_wait_ms          the game's threads stood blocked waiting for the graphics card during the frame;
                     two threads blocked at once count twice; in steps of 0.064 ms, 4194 at most
gpu_busy             1: at this present the card had not finished the frame before
in_play              0: a loading screen, the start, or the held frame of a minimised window
over_vram_budget     1: the game held more video memory than Windows gives it, by the last reading
driver_compile       1: the driver compiled a pipeline during the frame, or ended one
The next five are not read for each frame but when its row was written, at most 0.1 s after it:
vram_mib             video memory of the card the game holds, read once a second
vram_budget_mib      what Windows gives the game of it, same reading
pipelines_compiling  pipelines in the driver at that moment
disk_waits           waits of 50 ms or more of a thread for a file, ended since the recording began
disk_wait_ms         their sum
The last six are of the frame again; empty: not known.
input_to_present_ms  from the moment the game read the input for this frame to its present; empty for a
                     frame the game's render thread made alone (loading screens); a second at most
held_ms              the frame cap held the frame this long before it read its input, or Anti-Lag 2 did
present_call_ms      the call that hands the picture to Windows
present_no           the number of this present, as Windows counts them
shown_no             the last present Windows had shown by then
shown_refresh        the refresh of the monitor it was shown in. With V-sync: the same picture for two
                     refreshes is one repeated, a number passed over is one never shown. Without V-sync
                     and with a variable rate these three say little, or are empty
Not here: the card's own time for a frame. A telemetry build measures it.";

/// What a recording is started with.
pub struct Start {
    /// The file, which must not be there yet.
    pub file: PathBuf,
    /// The build, the PC and the settings, in lines; asked on the writer's
    /// thread (the driver may be asked for them).
    pub head: fn() -> String,
    /// The figures of all the frames, in lines, at the end.
    pub summary: fn(&[PresentedFrame], &mut String),
}

/// What is read once for the rows of one visit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sampled {
    /// Bytes.
    pub vram: u64,
    pub budget: u64,
    pub compiling: u64,
    pub disk_waits: u64,
    pub disk_wait_ms: u64,
}

impl Sampled {
    fn now() -> Sampled {
        let (vram, budget) = crate::machine::memory::memory_watch::video_last();
        let counts = crate::pipeline::prepare::compile_progress::snapshot();
        let (disk_waits, disk_wait_ms) = crate::machine::disk_waits::so_far();
        Sampled { vram, budget, compiling: counts.in_flight + counts.walk_in_flight, disk_waits, disk_wait_ms }
    }

    /// With the disk waits counted from `start` on.
    fn since(self, start: &Sampled) -> Sampled {
        Sampled {
            disk_waits: self.disk_waits.saturating_sub(start.disk_waits),
            disk_wait_ms: self.disk_wait_ms.saturating_sub(start.disk_wait_ms),
            ..self
        }
    }
}

/// Why a recording ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Key,
    /// The game ended.
    Closed,
    Frames,
    Time,
    /// The file took no more.
    File,
}

/// The frames of a recording and the rows not yet written.
pub struct Recording {
    limits: Limits,
    frames: Vec<PresentedFrame>,
    us: u64,
    lost: u64,
    rows: String,
}

impl Recording {
    pub fn new(limits: Limits) -> Recording {
        Recording { limits, frames: Vec::with_capacity(limits.frames), us: 0, lost: 0, rows: String::with_capacity(1 << 16) }
    }

    /// The limit reached, if one is.
    pub fn full(&self) -> Option<End> {
        if self.frames.len() >= self.limits.frames {
            return Some(End::Frames);
        }
        (self.us >= self.limits.us).then_some(End::Time)
    }

    /// One more frame as a row; past a limit it is not taken.
    pub fn frame(&mut self, frame: PresentedFrame, sampled: &Sampled) {
        if self.full().is_some() {
            return;
        }
        self.us += u64::from(frame.us);
        let _ = write!(
            self.rows,
            "{:.6},{:.3},{:.3},{},{},{},{},{},{},{},{},{}",
            self.us as f64 / 1e6,
            f64::from(frame.us) / 1e3,
            f64::from(frame.gpu_wait_us) / 1e3,
            u8::from(frame.gpu_behind),
            u8::from(frame.in_play),
            u8::from(frame.over_budget),
            u8::from(frame.compiling),
            sampled.vram >> 20,
            sampled.budget >> 20,
            sampled.compiling,
            sampled.disk_waits,
            sampled.disk_wait_ms
        );
        let known = &frame.known;
        let began = known.input_to_present_us != 0;
        for (us, said) in [(known.input_to_present_us, began), (known.held_us, began), (known.call_us, known.call_us != 0)] {
            self.rows.push(',');
            if said {
                let _ = write!(self.rows, "{:.3}", f64::from(us) / 1e3);
            }
        }
        let _ = match known.shown {
            Some(shown) => writeln!(self.rows, ",{},{},{}", shown.present, shown.shown, shown.refresh),
            None => writeln!(self.rows, ",,,"),
        };
        self.frames.push(frame);
    }

    /// Frames the ring no longer held when the writer came: a line in their
    /// place, and the times after it are that much early.
    pub fn lost(&mut self, frames: u64) {
        if frames != 0 {
            self.lost += frames;
            let _ = writeln!(self.rows, "# {frames} frames are missing here: the writer came too late for them");
        }
    }

    /// The rows since the last call.
    pub fn rows(&mut self) -> &mut String {
        &mut self.rows
    }

    /// The file's last lines: why it ended and the figures.
    pub fn end(&self, end: End, summary: fn(&[PresentedFrame], &mut String)) -> String {
        let why = match end {
            End::Key => "the key was pressed again".to_owned(),
            End::Closed => "the game was closed".to_owned(),
            End::Frames => format!("the limit of {} frames was reached; start another recording to go on", self.limits.frames),
            End::Time => format!("the limit of {} minutes was reached; start another recording to go on", self.limits.us / 60_000_000),
            End::File => "the file took no more".to_owned(),
        };
        let mut said = format!("Ended: {why}\n");
        if self.lost != 0 {
            let _ = writeln!(said, "{} frames are missing: the writer came too late for them", self.lost);
        }
        summary(&self.frames, &mut said);
        commented(&said)
    }
}

/// `text` with every line as a comment of the file.
fn commented(text: &str) -> String {
    text.lines().fold(String::with_capacity(text.len() + 64), |mut out, line| {
        out.push_str(if line.is_empty() { "#" } else { "# " });
        out.push_str(line);
        out.push('\n');
        out
    })
}

/// The file's lines before the first row.
pub fn head_text(head: &str, limits: Limits) -> String {
    let mut said = format!("EngineHook frame log, format 2\n{}\n\n", head.trim_end());
    let _ = writeln!(
        said,
        "A recording ends by itself after {} minutes or {} frames. One that ends with rows and no last lines\nwas cut off by a stop or a crash: its rows are whole up to there.\n",
        limits.us / 60_000_000,
        limits.frames
    );
    said.push_str(COLUMNS_SAID);
    let mut out = commented(&said);
    out.push_str(COLUMNS);
    out.push('\n');
    out
}

const IDLE: u8 = 0;
const RECORDING: u8 = 1;
/// Asked to end by the key, and by the game's end.
const ENDING: u8 = 2;
const CLOSING: u8 = 3;

static STATE: AtomicU8 = AtomicU8::new(IDLE);
/// The writer of the recording that runs, or of the last one.
static WRITER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn writer() -> std::sync::MutexGuard<'static, Option<JoinHandle<()>>> {
    WRITER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The key: starts a recording, made by `start`, or ends the one that runs.
/// On the thread of the key, never on one of the frame.
pub fn toggle(start: impl FnOnce() -> Start) {
    if STATE.compare_exchange(IDLE, RECORDING, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return ask_to_end(ENDING);
    }
    // From here on: what the key was pressed before is not in the file.
    let cursor = Cursor::here();
    let start = start();
    let mut writer = writer();
    // The one before ended before it gave the state back.
    if let Some(before) = writer.take() {
        let _ = before.join();
    }
    match std::thread::Builder::new().name("enginehook-frame-log".into()).spawn(move || write(start, cursor)) {
        Ok(thread) => *writer = Some(thread),
        Err(error) => {
            tracing::warn!(%error, "frame log: thread not started, nothing is recorded");
            ended(SIGN_REFUSED);
        }
    }
}

fn ask_to_end(how: u8) {
    if STATE.compare_exchange(RECORDING, how, Ordering::AcqRel, Ordering::Acquire).is_ok()
        && let Some(thread) = writer().as_ref()
    {
        thread.thread().unpark();
    }
}

/// The game's end: a recording that runs is ended and its last lines are
/// written before this returns.
pub fn finish() {
    ask_to_end(CLOSING);
    let thread = writer().take();
    if let Some(thread) = thread {
        let _ = thread.join();
    }
}

fn ended(sign: u64) {
    show(sign);
    STATE.store(IDLE, Ordering::Release);
}

/// The writer's thread: the whole recording.
fn write(start: Start, mut cursor: Cursor) {
    let name = start.file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let made = start.file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| File::create_new(&start.file));
    let head = head_text(&enginehook_contract::privacy::scrub(&(start.head)()), LIMITS);
    let mut file = match made.and_then(|mut file| file.write_all(head.as_bytes()).map(|()| file)) {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!(%error, file = %start.file.display(), "frame log: file not made, nothing is recorded");
            return ended(SIGN_REFUSED);
        }
    };
    NAME.set(&name);
    show(SIGN_RECORDING);
    tracing::info!(file = %start.file.display(), "frame log: recording");
    let mut recording = Recording::new(LIMITS);
    record::watch(true);
    let first = Sampled::now();
    let (end, refused) = loop {
        // Read before the frames: those up to the key are all taken.
        let state = STATE.load(Ordering::Acquire);
        let sampled = Sampled::now().since(&first);
        let lost = cursor.take(|frame| recording.frame(frame, &sampled));
        recording.lost(lost);
        let rows = recording.rows();
        let written = file.write_all(rows.as_bytes());
        rows.clear();
        if let Err(error) = written {
            break (End::File, Some(error));
        }
        if let Some(end) = recording.full() {
            break (end, None);
        }
        match state {
            ENDING => break (End::Key, None),
            CLOSING => break (End::Closed, None),
            _ => std::thread::park_timeout(EVERY),
        }
    };
    record::watch(false);
    let last = file.write_all(recording.end(end, start.summary).as_bytes()).and_then(|()| file.flush());
    match refused.or(last.err()) {
        None => {
            tracing::info!(file = %start.file.display(), frames = recording.frames.len(), end = ?end, "frame log: written");
            ended(SIGN_SAVED);
        }
        Some(error) => {
            tracing::warn!(%error, file = %start.file.display(), frames = recording.frames.len(), "frame log: not written whole");
            ended(SIGN_REFUSED);
        }
    }
}

const SIGN_RECORDING: u64 = 1;
const SIGN_SAVED: u64 = 2;
const SIGN_REFUSED: u64 = 3;

/// What the screen says: 0 nothing, else one of the signs in the low two bits
/// under the milliseconds of [`now_ms`] at which it went up.
static SIGN: AtomicU64 = AtomicU64::new(0);
static NAME: Name = Name::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn show(sign: u64) {
    SIGN.store(now_ms() << 2 | sign, Ordering::Release);
}

/// Whether there is a sign for the screen: the present's check, every frame.
#[inline]
pub fn shows() -> bool {
    SIGN.load(Ordering::Relaxed) != 0
}

/// What the screen says about the frame log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sign {
    /// A recording runs, for this many seconds.
    Recording(u64),
    /// The last one was written under this name.
    Saved(String),
    /// The last one was not written whole.
    Refused,
}

/// The sign as what it says, in no words: they are the caller's. `None`:
/// there is none. Only while [`shows`]; a clock read and no lock.
pub fn sign() -> Option<Sign> {
    let sign = SIGN.load(Ordering::Acquire);
    if sign == 0 {
        return None;
    }
    let age = now_ms().saturating_sub(sign >> 2);
    if sign & 3 != SIGN_RECORDING && age >= SHOWN_MS {
        // Another sign that went up meanwhile stays.
        let _ = SIGN.compare_exchange(sign, 0, Ordering::Relaxed, Ordering::Relaxed);
        return None;
    }
    Some(said(sign & 3, age, &NAME))
}

fn said(sign: u64, age_ms: u64, name: &Name) -> Sign {
    match sign {
        SIGN_RECORDING => Sign::Recording(age_ms / 1000),
        SIGN_SAVED => {
            let mut text = String::new();
            name.write(&mut text);
            Sign::Saved(text)
        }
        _ => Sign::Refused,
    }
}

/// A file's name the present thread reads without a lock.
struct Name([AtomicU64; Name::WORDS]);

impl Name {
    const WORDS: usize = 8;

    const fn new() -> Name {
        Name([const { AtomicU64::new(0) }; Name::WORDS])
    }

    /// Keeps `name`, as far as it fits.
    fn set(&self, name: &str) {
        let mut bytes = [0u8; Name::WORDS * 8];
        let fits = (0..=name.len().min(bytes.len())).rev().find(|&at| name.is_char_boundary(at)).unwrap_or(0);
        bytes[..fits].copy_from_slice(&name.as_bytes()[..fits]);
        for (word, chunk) in self.0.iter().zip(bytes.chunks_exact(8)) {
            word.store(u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8])), Ordering::Relaxed);
        }
    }

    /// Adds the name to `out`; nothing of one caught half changed.
    fn write(&self, out: &mut String) {
        let mut bytes = [0u8; Name::WORDS * 8];
        for (word, chunk) in self.0.iter().zip(bytes.chunks_exact_mut(8)) {
            chunk.copy_from_slice(&word.load(Ordering::Relaxed).to_le_bytes());
        }
        let len = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
        out.push_str(std::str::from_utf8(&bytes[..len]).unwrap_or(""));
    }
}

#[cfg(test)]
#[path = "frame_log_tests.rs"]
mod tests;
