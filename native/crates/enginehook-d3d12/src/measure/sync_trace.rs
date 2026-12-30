//! Telemetry builds only: what the engine queues and the uploader hand to
//! D3D12, for the open questions of the submit design (B0). A measuring
//! instrument: nothing reads it to decide anything.
//!
//! - **Three-frame log**: asked once a run by creating the file [`ASK`] beside
//!   the executable while the game plays (looked for every [`LOOK_EVERY`]
//!   presented frames, then removed). The next [`FRAMES`] frames are written
//!   to [`OUT`] in the same directory: one `seg` line per segment of a batch
//!   when it is submitted (queue, lists, label waits, label writes) and one
//!   `call` line per `Signal`, `Wait` or execute when it is handed to D3D12.
//!   `#n` is the order among all of them.
//! - **Per label**: writes handed in against the waits lists named,
//!   logged every [`TABLE_EVERY`] frames (`submit labels ..`, run totals) and
//!   at the end of [`OUT`].

use std::fmt::{Arguments, Write as _};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
use windows::core::Interface as _;

use enginehook_core::point::QueueId;

use crate::console::labels::LABELS;

/// The file whose creation asks for the log.
pub const ASK: &str = "submit-trace.ask";
/// The file the log is written to.
pub const OUT: &str = "submit-trace.txt";
/// Presented frames logged.
pub const FRAMES: u32 = 3;
/// Presented frames between two looks for [`ASK`].
const LOOK_EVERY: u64 = 60;
/// Presented frames between two per-label lines.
const TABLE_EVERY: u64 = 1800;

static ON: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
static LEFT: AtomicU32 = AtomicU32::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(0);
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static NAMED: [AtomicU64; LABELS] = [const { AtomicU64::new(0) }; LABELS];
static SIGNALS: [AtomicU64; LABELS] = [const { AtomicU64::new(0) }; LABELS];

fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

fn name(queue: &ID3D12CommandQueue) -> String {
    let lane = crate::measure::gpu_time::lane_name(queue);
    format!("{}@{:05x}", if lane.is_empty() { "queue" } else { lane }, queue.as_raw() as usize & 0xfffff)
}

fn push(line: String) {
    LINES.lock().unwrap_or_else(|p| p.into_inner()).push(line);
}

/// One call handed to D3D12 (`queue`: `None` for a DirectStorage enqueue).
pub(crate) fn call(queue: Option<&ID3D12CommandQueue>, what: Arguments<'_>) {
    if on() {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let queue = queue.map_or_else(|| "cpu".to_owned(), name);
        push(format!("#{number} frame={} call queue={queue} {what}", FRAME.load(Ordering::Relaxed)));
    }
}

/// One segment of a batch of `lists` native lists, as it goes on the
/// timeline: its calls follow, now or when its labels are written.
pub(crate) fn segment(queue: QueueId, lists: usize, units: &std::ops::Range<usize>, waits: &[(u8, u64)], writes: &[(u8, u64)]) {
    for &(label, _) in waits {
        enginehook_telemetry::count!(crate::queue::LABEL_WAITS_NAMED);
        label_named(label);
    }
    if on() {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        push(format!(
            "#{number} frame={} seg queue={queue} batch-lists={lists} units={}..{} label-waits={waits:?} label-writes={writes:?}",
            FRAME.load(Ordering::Relaxed),
            units.start,
            units.end,
        ));
    }
}

/// A list named a wait on `label`.
fn label_named(label: u8) {
    NAMED[usize::from(label) % LABELS].fetch_add(1, Ordering::Relaxed);
}

/// A write of `label` handed in; 1 when no list has named a wait on it.
pub(crate) fn label_signalled(label: u8) -> u64 {
    let index = usize::from(label) % LABELS;
    SIGNALS[index].fetch_add(1, Ordering::Relaxed);
    u64::from(NAMED[index].load(Ordering::Relaxed) == 0)
}

/// `label=signals/waits-named` of every label with either.
fn table() -> String {
    let mut out = String::new();
    for (label, (signals, named)) in SIGNALS.iter().zip(&NAMED).enumerate() {
        let (signals, named) = (signals.load(Ordering::Relaxed), named.load(Ordering::Relaxed));
        if signals != 0 || named != 0 {
            let _ = write!(out, " {label}={signals}/{named}");
        }
    }
    out
}

fn beside_the_executable(file: &str) -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().map(|exe| exe.with_file_name(file))
}

/// The frame boundary (after each shown present).
pub(crate) fn frame_presented() {
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    if frame % TABLE_EVERY == 0 {
        enginehook_contract::elog!(perf, info, "submit labels (signals/waits-named) frame={frame}{}", table());
    }
    match LEFT.load(Ordering::Relaxed) {
        0 => {
            if frame % LOOK_EVERY != 0 || ASKED.load(Ordering::Relaxed) {
                return;
            }
            // Removed when seen: the file asks once.
            if beside_the_executable(ASK).is_some_and(|ask| std::fs::remove_file(ask).is_ok()) {
                ASKED.store(true, Ordering::Relaxed);
                LEFT.store(FRAMES, Ordering::Relaxed);
                ON.store(true, Ordering::Relaxed);
                enginehook_contract::elog!(perf, info, "submit trace: logging {FRAMES} frames");
            }
        }
        1 => {
            LEFT.store(0, Ordering::Relaxed);
            ON.store(false, Ordering::Relaxed);
            let mut text = std::mem::take(&mut *LINES.lock().unwrap_or_else(|p| p.into_inner())).join("\n");
            let _ = write!(text, "\nlabels (signals/waits-named, run totals){}\n", table());
            match beside_the_executable(OUT).map(|out| std::fs::write(&out, text).map(|()| out)) {
                Some(Ok(out)) => enginehook_contract::elog!(perf, info, "submit trace written: {}", out.display()),
                _ => enginehook_contract::elog!(perf, warn, "submit trace not written"),
            }
        }
        left => LEFT.store(left - 1, Ordering::Relaxed),
    }
}
