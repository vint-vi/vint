//! Seam `run/benchmark`: the official benchmark's part in the title. Installed
//! only by the `benchmark` command ([`install`]); Play never calls it. The
//! title starts straight into the city as a new game without a save, a camera
//! flies one route at fixed times, and the frames of the measured part go to
//! the function the command gave.

mod camera;
mod flight;
mod install;
mod route;
#[cfg(test)]
mod tests;
mod title;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::present::late::{Cursor, PresentedFrame};

pub use flight::{MEASURED, WARM_UP};
pub use install::{audit, install, install_table};

/// Seam of the benchmark.
pub const SEAM: &str = "run/benchmark";

const NOT_INSTALLED: Refusal = Refusal::new("benchmark-hook-without-install");

/// What a flight measured.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flown {
    /// The frames of the measured part, in their order.
    pub frames: Vec<PresentedFrame>,
    /// Why they are no result.
    pub spoiled: Option<&'static str>,
    /// Updates of the measured part in which the title waited for its files.
    pub file_waits: u32,
}

/// Takes the flight over and ends the process.
pub type Ended = fn(Flown) -> !;

static ENDED: OnceLock<Ended> = OnceLock::new();
static RUN: Mutex<Option<Run>> = Mutex::new(None);

// VINT, 2026-12-31. Only VINT's desktop flight stays connected after boot.
// Poll Stop on the title thread. Report on stage or whole-second changes
// without doing any pipe I/O in the frame loop.
type Progress = (&'static str, u64, u64);
static WATCH: OnceLock<fn(Option<Progress>)> = OnceLock::new();

/// Observe the flight before the title starts. Called with None for a tick
/// where only cancellation needs checking.
pub fn observe(observer: fn(Option<(&'static str, u64, u64)>)) {
    let _ = WATCH.set(observer);
}

struct Run {
    since: Instant,
    flight: flight::Flight,
    world: title::Title,
    cursor: Cursor,
    flown: Flown,
    last_progress: Option<Progress>,
}

impl Run {
    fn new(engine: title::Engine) -> Run {
        Run {
            since: Instant::now(),
            flight: new_flight(),
            world: title::Title::new(engine),
            cursor: Cursor::here(),
            flown: Flown { frames: Vec::with_capacity(1 << 16), ..Flown::default() },
            last_progress: None,
        }
    }

    /// One update of the scripts; the flight once it is over.
    fn update(&mut self) -> Result<Option<Flown>, Refusal> {
        let kept = self.flown.frames.len();
        let lost = self.cursor.take(|frame| self.flown.frames.push(frame));
        let presented = self.flown.frames.len() - kept + usize::try_from(lost).unwrap_or(usize::MAX - kept);
        let now = self.since.elapsed();
        let tick = self.flight.tick(now, presented, &mut self.world)?;
        if let Some(report) = WATCH.get() {
            let progress = self.flight.progress(now);
            report((self.last_progress != Some(progress)).then_some(progress));
            self.last_progress = Some(progress);
        }
        if !tick.measured {
            self.flown.frames.truncate(kept);
        }
        self.flown.file_waits += u32::from(tick.waits_for_files);
        self.flown.spoiled = self.flown.spoiled.or(tick.spoiled);
        if let Some(view) = tick.view {
            camera::show(view);
        }
        #[cfg(feature = "telemetry")]
        if tick.over {
            match enginehook_telemetry::ab::write() {
                Ok(Some(folder)) => tracing::info!(folder = %folder.display(), "benchmark: the A/B trial's files are written"),
                Ok(None) => {}
                Err(error) => tracing::error!(%error, "benchmark: the A/B trial's files were not written"),
            }
        }
        Ok(tick.over.then(|| std::mem::take(&mut self.flown)))
    }
}

/// The run's flight: the benchmark's, or in a measuring build with an A/B
/// trial the one that ends in a standing camera.
fn new_flight() -> flight::Flight {
    #[cfg(feature = "telemetry")]
    if let Some(trial) = enginehook_telemetry::ab::trial() {
        use enginehook_telemetry::ab;
        tracing::info!(name = %trial.name, same = trial.same, block = trial.block, skip = trial.skip, quartets = trial.quartets, held = ?trial.fixed, "benchmark: A/B trial");
        return flight::Flight::held(flight::Held { at: trial.hold, begin: ab::begin, over: ab::over });
    }
    flight::Flight::new()
}

/// The displaced entries, set by their detours.
static UPDATE: AtomicUsize = AtomicUsize::new(0);
static COMMIT: AtomicUsize = AtomicUsize::new(0);
static START: AtomicUsize = AtomicUsize::new(0);

fn original(of: &AtomicUsize) -> usize {
    match of.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        address => address,
    }
}

/// In place of `scrThread::UpdateAll(time)`, on the title's main thread: our
/// update first, between two of the scripts.
extern "system" fn script_update(time: u32) -> usize {
    let over = match RUN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        Some(run) => run.update(),
        None => stop(SEAM, NOT_INSTALLED),
    };
    match (over, ENDED.get()) {
        (Ok(None), _) => {}
        (Ok(Some(flown)), Some(ended)) => ended(flown),
        (Ok(Some(_)), None) => stop(SEAM, NOT_INSTALLED),
        (Err(refusal), _) => stop(SEAM, refusal),
    }
    // SAFETY: the function as the title wrote it, one argument and one result.
    let original: extern "system" fn(u32) -> usize = unsafe { std::mem::transmute(original(&UPDATE)) };
    original(time)
}

/// In place of `camManager::CommitRenderedFrame(manager's frame)`.
extern "system" fn camera_commit(frame: *mut camera::Frame) -> usize {
    // SAFETY: the title's own frame, which it lets nobody else write now.
    if let Some(frame) = unsafe { frame.as_mut() } {
        camera::place(frame);
    }
    // SAFETY: the function as the title wrote it, one argument and one result.
    let original: extern "system" fn(*mut camera::Frame) -> usize = unsafe { std::mem::transmute(original(&COMMIT)) };
    original(frame)
}

/// In place of the start of a script by its name: 0, the title's own "not
/// started", for those of the prologue.
extern "system" fn start_script(name: u32, arguments: usize) -> u32 {
    if title::of_the_prologue(name) {
        return 0;
    }
    // SAFETY: the function as the title wrote it, two arguments, a thread id.
    let original: extern "system" fn(u32, usize) -> u32 = unsafe { std::mem::transmute(original(&START)) };
    original(name, arguments)
}

/// In place of the fade-out, the front end's graph and the HUD.
extern "system" fn nothing() -> usize {
    0
}
