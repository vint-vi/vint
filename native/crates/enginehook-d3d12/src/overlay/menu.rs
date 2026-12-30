//! The settings menu's picture (F10).
//!
//! The source draws it ([`Source::draw`]) on a worker thread of lower
//! priority, and only when its revision or the output changed; the present
//! draws the finished picture as one quad, as for the performance panel
//! ([`panel::show`](super::panel)). Closed, the present asks one number and
//! the worker sleeps. A picture carries the opening it was made for, so an
//! old one never shows when the menu opens again.
//!
//! A part the host refuses is one named warning and no menu; the title's
//! present is never refused for it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::panel::canvas::{Canvas, Ink};
use super::panel::show::{Front, Shelf};
use crate::present::lane;

/// What draws the menu.
#[derive(Clone, Copy)]
pub struct Source {
    /// Which opening shows, 0 while closed (two atomic loads at most).
    pub opening: fn() -> u32,
    /// Changes with what the picture shows (one atomic load).
    pub revision: fn() -> u64,
    /// Draws the picture for an output of this size on a monitor at this
    /// Windows scaling (1.0 = 100 %) and answers its place; `None`: closed
    /// meanwhile. Called on the worker only.
    pub draw: fn(&mut Canvas, &mut Ink, (u32, u32), f32) -> Option<(u32, u32)>,
}

pub(super) static FRONT: Front = Front::new();
/// The output's width and height, as the last present drew it.
static OUTPUT: AtomicU64 = AtomicU64::new(0);
/// The revision and output of the last finished picture.
static DRAWN: [AtomicU64; 2] = [const { AtomicU64::new(u64::MAX) }; 2];
/// The worker, started the first time the menu opens (`None`: refused).
static WORKER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();

/// One present while the menu is open: wakes the worker when the picture is
/// old and answers the last one of this opening, for back buffer `image`.
pub(super) fn present(
    source: &Source,
    opening: u32,
    (device, format): (&ID3D12Device, DXGI_FORMAT),
    image: u32,
    output: (u32, u32),
) -> Option<usize> {
    let output = u64::from(output.0) | u64::from(output.1) << 32;
    OUTPUT.store(output, Ordering::Relaxed);
    let worker = WORKER.get_or_init(|| {
        let (source, device) = (*source, device.clone());
        let spawned = std::thread::Builder::new().name("enginehook-menu".into()).spawn(move || {
            if let Err(why) = work(source, &device, format) {
                FRONT.hide();
                tracing::warn!(why, "settings menu not shown for this run; its keys still work");
            }
        });
        spawned.inspect_err(|error| tracing::warn!(%error, "settings menu: thread not started")).ok().map(|t| t.thread().clone())
    });
    // Repeated by every present until the picture is new: no wake is lost.
    let new = (source.revision)() == DRAWN[0].load(Ordering::Acquire) && output == DRAWN[1].load(Ordering::Acquire);
    if !new && let Some(worker) = worker {
        worker.unpark();
    }
    FRONT.take(image).filter(|slot| FRONT.tag(*slot) == opening)
}

fn work(source: Source, device: &ID3D12Device, format: DXGI_FORMAT) -> Result<(), &'static str> {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the pseudo handle of this thread. Refused: the menu is then
    // drawn at the usual priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let mut shelf = Shelf::open(&FRONT, device, format).map_err(super::shape_of)?;
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new()?);
    loop {
        // Read before the drawing: a change during it asks for another.
        let (opening, revision, output) = ((source.opening)(), (source.revision)(), OUTPUT.load(Ordering::Relaxed));
        if opening == 0 {
            // Leave the last immutable picture available for the closing animation.
            std::thread::park();
            continue;
        }
        if [revision, output] == [0, 1].map(|i| DRAWN[i].load(Ordering::Relaxed)) {
            std::thread::park();
            continue;
        }
        let windows = lane::window_dpi().map_or(1.0, |dpi| dpi as f32 / 96.0);
        let Some(at) = (source.draw)(&mut canvas, &mut ink, (output as u32, (output >> 32) as u32), windows) else { continue };
        // Every buffer still read by a list: one is free within a few frames.
        while !shelf.show(&canvas, at, opening).map_err(super::shape_of)? {
            if (source.opening)() != opening {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        DRAWN[0].store(revision, Ordering::Release);
        DRAWN[1].store(output, Ordering::Release);
    }
}
