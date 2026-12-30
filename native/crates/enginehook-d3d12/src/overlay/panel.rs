// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The backed VINT performance panels (F9, compact and expanded).
//!
//! Hidden, it costs nothing of its own: the present's one load of the
//! overlay's visible flag answers for it. Shown, a present writes the
//! frame's time into a ring and draws the last finished picture (one quad);
//! a worker thread of lower priority reads the figures and draws the next
//! picture every [`PICTURE_EVERY`] ([`draw`]), asking the system once a
//! second ([`system`]). The present thread makes nothing, waits for no lock
//! and asks the system nothing.
//!
//! A part the host refuses (a drawing context, a buffer) is one named
//! warning and no panel; the title's present is never refused for it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12GraphicsCommandList};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::pipeline::prepare::compile_progress;
use crate::present::{lane, pacer};

pub mod canvas;
pub mod draw;
pub mod figures;
pub mod parts;
#[cfg(test)]
mod samples_tests;
pub(crate) mod show;
mod system;
#[cfg(test)]
mod tests;
pub mod times;

use figures::{About, Figures, Holds, Pipelines};

/// How often a picture is made.
const PICTURE_EVERY: Duration = Duration::from_millis(250);
/// Pictures between two readings of the system.
const SYSTEM_EVERY: u32 = 4;

/// What the panel takes from the settings' side.
#[derive(Clone, Copy)]
pub struct Source {
    /// Whether the panel shows (one atomic load).
    pub shown: fn() -> bool,
    /// Mode, corner, size and opacity, read without the menu lock.
    pub stamp: fn() -> u32,
    /// The settings' figures for an output of this size on a monitor at this
    /// Windows scaling (1.0 = 100 %); called on the worker once a second.
    pub about: fn((u32, u32), f32) -> About,
    /// The game's folder, without a NUL at its end.
    pub folder: fn() -> &'static [u16],
}

static FRONT: show::Front = show::Front::new();
static TIMES: times::Ring = times::Ring::new();
/// The output's width and height, as the last present drew it.
static OUTPUT: AtomicU64 = AtomicU64::new(0);
/// The worker sleeps until the panel shows.
static ASLEEP: AtomicBool = AtomicBool::new(false);
/// The worker, started the first time the panel shows (`None`: refused).
static WORKER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();

/// One present while the panel shows: notes the frame's time and answers
/// the picture to [`paint`] into back buffer `image`, if one is ready.
pub(super) fn present(
    source: &Source,
    (device, format): (&ID3D12Device, DXGI_FORMAT),
    image: u32,
    output: (u32, u32),
    frame_ms: Option<f32>,
) -> Option<usize> {
    if let Some(ms) = frame_ms {
        TIMES.push(ms);
    }
    OUTPUT.store(u64::from(output.0) | u64::from(output.1) << 32, Ordering::Relaxed);
    let worker = WORKER.get_or_init(|| {
        let (source, device) = (*source, device.clone());
        let spawned = std::thread::Builder::new()
            .name("enginehook-perf-panel".into())
            .spawn(move || Worker::open(source, &device, format).map_or_else(|why| tracing::warn!(why, "performance panel not shown"), Worker::run));
        spawned.inspect_err(|error| tracing::warn!(%error, "performance panel: thread not started")).ok().map(|t| t.thread().clone())
    });
    if ASLEEP.load(Ordering::Relaxed)
        && let Some(worker) = worker
    {
        worker.unpark();
    }
    FRONT.take(image).filter(|&slot| FRONT.tag(slot) == (source.stamp)())
}

/// Draws the picture [`present`] answered into the bound render target.
pub(super) fn paint(list: &ID3D12GraphicsCommandList, picture: usize, inv: [f32; 2]) {
    FRONT.draw(list, picture, inv);
}

/// The build as the panel's corner names it.
const VERSION: &str = crate::gpu_build::PANEL_VERSION;

/// Everything the worker keeps between two pictures.
/// Count successful extra DXGI presents over a full sample interval.
/// A hidden panel or a change of mode starts a new window.
#[derive(Default)]
struct Generated {
    sample: Option<(Instant, u64)>,
    rate: Option<f32>,
}

impl Generated {
    fn observe(&mut self, now: Instant, active: bool, count: u64) -> Option<f32> {
        if !active {
            *self = Self::default();
            return None;
        }
        let (before, previous) = *self.sample.get_or_insert((now, count));
        let elapsed = now.saturating_duration_since(before);
        if elapsed >= Duration::from_secs(1) {
            self.rate = count.checked_sub(previous).map(|n| n as f32 / elapsed.as_secs_f32());
            self.sample = Some((now, count));
        }
        self.rate
    }
}

struct Worker {
    generated: Generated,
    source: Source,
    shelf: show::Shelf,
    system: system::System,
    ink: canvas::Ink,
    canvas: canvas::Canvas,
    minute: times::Minute,
    figures: Figures,
    scale: f32,
    pictures: u32,
    stamp: u32,
}

impl Worker {
    fn open(source: Source, device: &ID3D12Device, format: DXGI_FORMAT) -> Result<Worker, &'static str> {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: the pseudo handle of this thread. Refused: the panel then
        // runs at the usual priority.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        let mut minute = times::Minute::default();
        minute.restart(&TIMES);
        let system = system::System::open(device);
        Ok(Worker {
            generated: Generated::default(),
            source,
            shelf: show::Shelf::open(&FRONT, device, format).map_err(super::shape_of)?,
            ink: canvas::Ink::new()?,
            canvas: canvas::Canvas::default(),
            minute,
            figures: Figures { parts: system.parts((source.folder)()), ..Figures::default() },
            system,
            scale: 0.0,
            pictures: 0,
            stamp: 0,
        })
    }

    fn run(mut self) {
        loop {
            let started = Instant::now();
            if !(self.source.shown)() {
                FRONT.hide();
                ASLEEP.store(true, Ordering::Relaxed);
                while !(self.source.shown)() {
                    std::thread::park();
                }
                ASLEEP.store(false, Ordering::Relaxed);
                // Nothing was noted while hidden.
                self.generated = Generated::default();
                self.minute.restart(&TIMES);
                self.system.forget();
                self.figures = Figures { parts: std::mem::take(&mut self.figures.parts), ..Figures::default() };
                self.pictures = 0;
            }
            if let Err(why) = self.picture() {
                FRONT.hide();
                tracing::warn!(why = super::shape_of(why), "performance panel hidden for this run");
                return;
            }
            std::thread::sleep(PICTURE_EVERY.saturating_sub(started.elapsed()));
        }
    }

    fn picture(&mut self) -> crate::error::Result<()> {
        let f = &mut self.figures;
        self.minute.take(&TIMES);
        let stamp = (self.source.stamp)();
        let refresh = self.pictures % SYSTEM_EVERY == 0;
        if refresh || stamp != self.stamp {
            self.stamp = stamp;
            let windows = lane::window_dpi().map_or(1.0, |dpi| dpi as f32 / 96.0);
            let output = OUTPUT.load(Ordering::Relaxed);
            f.about = (self.source.about)((output as u32, (output >> 32) as u32), windows);
        }
        if refresh {
            f.load = self.system.load();
            f.memory = self.system.memory();
            f.holds = holds(f.about.vsync);
            // One atomic load a slot; the input poll keeps it.
            f.pad = enginehook_pads::battery::first();
            self.minute.lows(&mut f.frames);
        }
        self.pictures = self.pictures.wrapping_add(1);
        let counts = compile_progress::snapshot();
        f.pipelines = Pipelines { ready: compile_progress::ready(), compiling: counts.in_flight + counts.walk_in_flight };
        let output = OUTPUT.load(Ordering::Relaxed);
        let output = (output as u32, (output >> 32) as u32);
        let scale = draw::scale(output, f.about.wanted);
        if scale != self.scale {
            self.scale = scale;
            self.ink.clear();
        }
        self.minute.now(&mut f.frames, draw::graph_slices(scale));
        f.frames.generated = self.generated.observe(Instant::now(), crate::framegen::active(), crate::framegen::generated_count());
        draw::draw(&mut self.canvas, &mut self.ink, f, VERSION, scale);
        // In the corner the settings name; a picture larger than the output
        // starts at its edge.
        let along = |whole: u32, own: usize, far: bool, margin: u32| {
            let own = own as u32;
            if far { whole.saturating_sub(margin + own) } else { margin.min(whole.saturating_sub(own)) }
        };
        let (margin, (right, bottom)) = (f.about.margin, f.about.far);
        let at = (along(output.0, self.canvas.width, right, margin), along(output.1, self.canvas.height, bottom, margin));
        self.shelf.show(&self.canvas, at, stamp).map(|_| ())
    }
}

/// What holds the frame rate by choice: the cap, a loading
/// screen, the monitor under V-sync.
fn holds(vsync: bool) -> Holds {
    Holds {
        cap: pacer::cap_period_ns().map(|ns| 1e9 / ns as f32),
        loading: pacer::loading_screens(),
        vsync: if vsync { enginehook_contract::monitor::rate().map(|rate| rate.hz() as f32) } else { None },
    }
}
