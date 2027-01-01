//! Preparation progress for the launcher link, standalone prewarm and Play.
//! Play has a passive desktop splash. Stop and Skip remain with the owner
//! of the preparation. A linked prewarm child never opens a second view.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use enginehook_contract::boot_step;

pub(crate) mod link;
pub(crate) mod wire;

/// One stage of the conversion and the names of its progress lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stage {
    /// The stage's name between the launcher and its child.
    pub(crate) id: &'static str,
    /// The stage (`Archive pieces`, `Textures`).
    pub(crate) name: &'static str,
    /// One group of work (`Archive`, `Source`) and its plural.
    pub(crate) group: &'static str,
    pub(crate) groups: &'static str,
    /// The unit counted in a group (`Pieces`, `Pages`).
    pub(crate) unit: &'static str,
    /// The player may skip the rest.
    pub(crate) skip: bool,
}

pub(crate) const PIECES: Stage = Stage { id: "pieces", name: "Archive pieces", group: "Archive", groups: "Archives", unit: "Pieces", skip: false };
pub(crate) const TEXTURES: Stage = Stage { id: "textures", name: "Textures", group: "Source", groups: "Sources", unit: "Items", skip: false };
pub(crate) const SHADERS: Stage = Stage { id: "shaders", name: "Shaders", group: "Pass", groups: "Passes", unit: "Shaders", skip: false };
pub(crate) const PIPELINES: Stage = Stage { id: "pipelines", name: "Pipelines", group: "List", groups: "Lists", unit: "Pipelines", skip: true };
/// A store's compaction after its stage (shown under that stage's step).
pub(crate) const COMPACT: Stage = Stage { id: "compact", name: "Reclaiming disk space", group: "Store", groups: "Stores", unit: "MiB moved", skip: false };
/// What there is to convert is looked for, nothing is written (shown under the
/// step of the archive pieces). Only the check after an interrupted conversion
/// counts something, in MiB.
pub(crate) const CHECK: Stage = Stage { id: "check", name: "Checking the archive pieces", group: "Archive", groups: "Archives", unit: "MiB read", skip: false };
pub(crate) const FLIGHT: Stage = Stage { id: "flight", name: "City benchmark", group: "", groups: "", unit: "Seconds", skip: false };
pub(crate) const REPORT: Stage = Stage { id: "report", name: "Benchmark report", ..FLIGHT };
/// The steps, in order.
pub(crate) const STEPS: [Stage; 4] = [PIECES, TEXTURES, SHADERS, PIPELINES];

/// The preparation at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) stage: Stage,
    /// The step of [`STEPS`] it belongs to.
    pub(crate) step: usize,
    /// The group in work, its place and the number of groups.
    pub(crate) name: String,
    pub(crate) index: usize,
    pub(crate) count: usize,
    /// The units of this group; no total yet: 0.
    pub(crate) done: u64,
    pub(crate) total: u64,
    /// Since the view was opened.
    pub(crate) seconds: u64,
}

static STAGE: Mutex<Option<(Stage, usize)>> = Mutex::new(None);
static NAME: Mutex<String> = Mutex::new(String::new());
static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);
static INDEX: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
static CANCEL: AtomicBool = AtomicBool::new(false);
static SKIP: AtomicBool = AtomicBool::new(false);
static BEGUN: Mutex<Option<Instant>> = Mutex::new(None);

fn stage_now() -> Option<(Stage, usize)> {
    *STAGE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What to show; `None` before the first stage with work.
pub(crate) fn snapshot() -> Option<Snapshot> {
    if let Some(flight) = crate::benchmark::desktop::snapshot() {
        return Some(flight);
    }
    let (stage, step) = stage_now()?;
    let begun = *BEGUN.lock().unwrap_or_else(PoisonError::into_inner);
    Some(Snapshot {
        stage,
        step,
        name: NAME.lock().unwrap_or_else(PoisonError::into_inner).clone(),
        index: INDEX.load(Relaxed),
        count: COUNT.load(Relaxed),
        done: DONE.load(Relaxed),
        total: TOTAL.load(Relaxed),
        seconds: begun.map_or(0, |t| t.elapsed().as_secs()),
    })
}

/// The player stopped the preparation, or nobody is left to watch it: the
/// item in hand is finished and the process ends.
pub(crate) fn ask_stop() {
    CANCEL.store(true, Relaxed);
}

pub(crate) fn cancelled() -> bool {
    CANCEL.load(Relaxed)
}

/// The player skips the rest of the stage; nothing in one that must end.
pub(crate) fn ask_skip() {
    if stage_now().is_some_and(|(stage, _)| stage.skip) {
        SKIP.store(true, Relaxed);
    }
}

/// Ends the process when a stop was asked where no stage looks at the flag:
/// before the first one and after the last.
pub(crate) fn stop_if_asked() {
    if CANCEL.load(Relaxed) {
        println!("preparation    stopped; the next launch resumes where it left off");
        std::process::exit(0);
    }
}

/// The preparation from the start of the boot to its end; dropping it takes
/// its own window away.
pub(crate) struct Progress {
    window: Option<crate::launcher::progress_window::Shown>,
    splash: Option<crate::launcher::splash::Feed>,
}

fn show_splash(flight: bool, linked: bool, vint: bool) -> bool {
    !flight && (!linked || vint)
}

#[test]
fn splash_follows_play_but_never_a_flight_or_the_native_launchers_own_page() {
    assert!(show_splash(false, true, true));   // VINT Play
    assert!(show_splash(false, false, true));  // Relaunch
    assert!(show_splash(false, false, false)); // Standalone Play
    assert!(!show_splash(false, true, false));
    for linked in [false, true] {
        for vint in [false, true] {
            assert!(!show_splash(true, linked, vint));
        }
    }
}

impl Progress {
    pub(crate) fn open() -> Self {
        *BEGUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        // VINT, 2026-12-30. A title relaunch inherits supervision, but the
        // first process's private progress handles must never be reused.
        let native_window = !link::connected() && !enginehook_hle::modules::xgame::vint_launcher(std::env::args_os().skip(1));
        Self { window: native_window.then(crate::launcher::progress_window::open), splash: None }
    }

    /// VINT Play and title restarts carry the launcher flag. The old native
    /// front end owns its linked progress page. Benchmarks stay unattended.
    pub(crate) fn boot(flight: bool) -> Self {
        *BEGUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        let vint = enginehook_hle::modules::xgame::vint_launcher(std::env::args_os().skip(1));
        let visible = show_splash(flight, link::connected(), vint);
        let splash = visible.then(crate::launcher::splash::Feed::new);
        Self { window: splash.clone().map(crate::launcher::progress_window::splash), splash }
    }

    /// Visual transitions only. Do not change watchdog or launcher events.
    pub(crate) fn waiting(&self, label: &'static str) {
        if let Some(feed) = &self.splash {
            feed.waiting(label);
        }
    }

    /// The stage now running (`step` among [`STEPS`]): its progress starts
    /// at zero.
    pub(crate) fn stage(&self, stage: Stage, step: usize) {
        if let Some(feed) = &self.splash {
            feed.stage(stage);
        }
        boot_step::begin(stage.name);
        *STAGE.lock().unwrap_or_else(PoisonError::into_inner) = Some((stage, step));
        DONE.store(0, Relaxed);
        TOTAL.store(0, Relaxed);
        INDEX.store(0, Relaxed);
        COUNT.store(0, Relaxed);
        NAME.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// The conversion's callback. Never wait for painting or device work.
    pub(crate) fn progress(&self, name: &str, index: usize, count: usize, done: u64, total: u64) {
        if let Some(feed) = &self.splash {
            feed.progress(index, count, done, total);
        }
        boot_step::at(name, done, total);
        DONE.store(done, Relaxed);
        TOTAL.store(total, Relaxed);
        INDEX.store(index, Relaxed);
        COUNT.store(count, Relaxed);
        if let Ok(mut have) = NAME.try_lock()
            && *have != name
        {
            name.clone_into(&mut have);
        }
    }

    /// Set when the player stopped the preparation.
    pub(crate) fn cancel_flag(&self) -> &'static AtomicBool {
        &CANCEL
    }

    /// Set when the player skipped the rest of a stage that allows it.
    pub(crate) fn skip_flag(&self) -> &'static AtomicBool {
        &SKIP
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        boot_step::end();
        drop(self.window.take());
    }
}
