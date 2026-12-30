// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! Status and loading notices. A lower-priority worker redraws the overlay
//! on demand. The present thread only supplies the output size and stall
//! duration. The F9 panel alone samples game frame intervals.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::panel::canvas::{Canvas, Ink};
use super::panel::show::{Front, Shelf};
use crate::present::lane;

/// How often the picture is looked at again.
const EVERY: Duration = Duration::from_millis(250);
/// Looks between readings of the monitor's scaling.
const SLOW_EVERY: u32 = 4;

/// What the worker gives the source for one picture.
pub struct Look {
    pub output: (u32, u32),
    /// The monitor's Windows scaling (1.0 = 100 %).
    pub windows: f32,
    /// Milliseconds without a frame of the title while the lane draws loading
    /// frames; 0 otherwise.
    pub stalled_ms: u32,
    /// The last picture did not reach the screen: draw even what is the same.
    pub again: bool,
}

/// What the source made of a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// There is nothing to show.
    Nothing,
    /// What shows is still right: the canvas was not touched.
    Same,
    /// A new picture in the canvas, for this place of the output.
    New((u32, u32)),
}

/// What draws the notices.
#[derive(Clone, Copy)]
pub struct Source {
    /// Whether a notice shows (a few atomic loads), apart from a
    /// loading frame's, which the overlay knows itself; asked by a present
    /// only while the overlay is visible.
    pub shown: fn() -> bool,
    /// Changes when the player changed the counter (one atomic load).
    pub stamp: fn() -> u32,
    /// Draws the picture. Called on the worker only.
    pub draw: fn(&mut Canvas, &mut Ink, &Look) -> Drawn,
}

static FRONT: Front = Front::new();
/// The output's width and height, as the last present drew it.
static OUTPUT: AtomicU64 = AtomicU64::new(0);
/// The loading frame's silence, as the last present had it.
static STALLED_MS: AtomicU32 = AtomicU32::new(0);
/// The stamp of the last look.
static LOOKED: AtomicU32 = AtomicU32::new(u32::MAX);
/// The worker sleeps until something shows.
static ASLEEP: AtomicBool = AtomicBool::new(false);
/// The worker, started the first time something shows (`None`: refused).
static WORKER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();

/// Returns the notice for this back buffer, if one is ready.
pub(super) fn present(
    source: &Source,
    (device, format): (&ID3D12Device, DXGI_FORMAT),
    image: u32,
    output: (u32, u32),
    stalled_ms: u32,
) -> Option<usize> {
    OUTPUT.store(u64::from(output.0) | u64::from(output.1) << 32, Ordering::Relaxed);
    STALLED_MS.store(stalled_ms, Ordering::Relaxed);
    let worker = WORKER.get_or_init(|| {
        let (source, device) = (*source, device.clone());
        let spawned = std::thread::Builder::new().name("enginehook-counter".into()).spawn(move || {
            if let Err(why) = work(source, &device, format) {
                FRONT.hide();
                tracing::warn!(why, "notices not shown for this run");
            }
        });
        spawned.inspect_err(|error| tracing::warn!(%error, "notice thread not started")).ok().map(|t| t.thread().clone())
    });
    // Asleep, or the player changed the counter since the last look: repeated
    // by every present until the worker looked, so no wake is lost.
    if (ASLEEP.load(Ordering::Relaxed) || (source.stamp)() != LOOKED.load(Ordering::Relaxed))
        && let Some(worker) = worker
    {
        worker.unpark();
    }
    FRONT.take(image)
}

/// Draws the picture [`present`] answered into the bound render target.
pub(super) fn paint(list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList, picture: usize, inv: [f32; 2]) {
    FRONT.draw(list, picture, inv);
}

fn work(source: Source, device: &ID3D12Device, format: DXGI_FORMAT) -> Result<(), &'static str> {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the pseudo handle of this thread. Refused: the counter is then
    // drawn at the usual priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let mut shelf = Shelf::open(&FRONT, device, format).map_err(super::shape_of)?;
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new()?);
    let (mut looks, mut windows, mut again) = (0u32, 1.0f32, false);
    // The silence the last look saw: a loading frame is being shown only
    // while the lane goes on telling a longer one.
    let mut silence = 0;
    loop {
        let started = Instant::now();
        let told = STALLED_MS.load(Ordering::Relaxed);
        let mut stalled_ms = if told == silence { 0 } else { told };
        silence = told;
        if stalled_ms == 0 && !(source.shown)() {
            FRONT.hide();
            ASLEEP.store(true, Ordering::Relaxed);
            loop {
                let told = STALLED_MS.load(Ordering::Relaxed);
                if told != silence {
                    (silence, stalled_ms) = (told, told);
                }
                if stalled_ms != 0 || (source.shown)() {
                    break;
                }
                std::thread::park();
            }
            ASLEEP.store(false, Ordering::Relaxed);
            (looks, again) = (0, true);
        }
        // Read before the look: a change during it asks for another.
        LOOKED.store((source.stamp)(), Ordering::Relaxed);
        if looks % SLOW_EVERY == 0 {
            windows = lane::window_dpi().map_or(1.0, |dpi| dpi as f32 / 96.0);
        }
        looks = looks.wrapping_add(1);
        let output = OUTPUT.load(Ordering::Relaxed);
        let look = Look {
            output: (output as u32, (output >> 32) as u32),
            windows,
            stalled_ms,
            again,
        };
        match (source.draw)(&mut canvas, &mut ink, &look) {
            Drawn::Nothing => {
                FRONT.hide();
                again = true;
            }
            Drawn::Same => {}
            // Every buffer still read by a list: the next look draws it again.
            Drawn::New(at) => again = !shelf.show(&canvas, at, 0).map_err(super::shape_of)?,
        }
        std::thread::park_timeout(EVERY.saturating_sub(started.elapsed()));
    }
}

#[cfg(test)]
#[path = "tests/hud.rs"]
mod tests;
