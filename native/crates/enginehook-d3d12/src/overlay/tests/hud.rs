//! The worker and the present together, on a software device: a picture
//! reaches the present, the worker sleeps when nothing shows and wakes for a
//! loading frame. The process's one counter is this test's.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

use super::*;

static SHOWN: AtomicBool = AtomicBool::new(false);
static STAMP: AtomicU32 = AtomicU32::new(1);
/// Pictures drawn, looks that found nothing new, and the longest silence a
/// look was told.
static DRAWN: AtomicU32 = AtomicU32::new(0);
static SAME: AtomicU32 = AtomicU32::new(0);
static SILENCE: AtomicU32 = AtomicU32::new(0);
/// The frames a second the last look had, in thousandths.
static RATE: AtomicU32 = AtomicU32::new(0);

fn draw(canvas: &mut Canvas, _: &mut Ink, look: &Look<'_>) -> Drawn {
    SILENCE.fetch_max(look.stalled_ms, Ordering::Relaxed);
    if let Some(ms) = look.frames.mean {
        RATE.store((1_000_000.0 / ms) as u32, Ordering::Relaxed);
    }
    let stamp = STAMP.load(Ordering::Relaxed);
    if !look.again && DRAWN.load(Ordering::Relaxed) == stamp {
        SAME.fetch_add(1, Ordering::Relaxed);
        return Drawn::Same;
    }
    canvas.start(8, 4);
    canvas.pixels.fill(0xFF00_0000 | stamp);
    DRAWN.store(stamp, Ordering::Relaxed);
    Drawn::New((look.output.0 - 10, 3))
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let since = Instant::now();
    while !done() {
        assert!(since.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn the_worker_draws_while_something_shows_and_sleeps_otherwise() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let source = Source { shown: || SHOWN.load(Ordering::Relaxed), stamp: || STAMP.load(Ordering::Relaxed), draw };
    let present = |ms: Option<f32>, stalled: u32| present(&source, (&device, DXGI_FORMAT_R8G8B8A8_UNORM), 0, (64, 48), ms, stalled);

    // The counter is on: a few presents later its picture is there.
    SHOWN.store(true, Ordering::Relaxed);
    let mut slot = None;
    until("the first picture", || {
        slot = present(Some(8.0), 0);
        slot.is_some()
    });
    until("a look with the frames' times", || {
        present(Some(8.0), 0);
        RATE.load(Ordering::Relaxed) == 125_000
    });
    until("a look that drew nothing", || SAME.load(Ordering::Relaxed) > 0);

    // The player changed it: the next looks draw the new one.
    STAMP.store(2, Ordering::Relaxed);
    until("the changed picture", || {
        present(Some(8.0), 0);
        DRAWN.load(Ordering::Relaxed) == 2 && LOOKED.load(Ordering::Relaxed) == 2
    });

    // Off: the picture goes and the worker sleeps.
    SHOWN.store(false, Ordering::Relaxed);
    until("asleep", || ASLEEP.load(Ordering::Relaxed));
    assert_eq!(FRONT.take(0), None);

    // A loading frame wakes it with the silence, and only while it lasts.
    until("the loading frame's picture", || {
        let told = SILENCE.load(Ordering::Relaxed);
        present(None, 300 + told).is_some() || told >= 300
    });
    assert!(SILENCE.load(Ordering::Relaxed) >= 300);
    until("asleep after the last loading frame", || ASLEEP.load(Ordering::Relaxed));
    assert_eq!(FRONT.take(0), None);
}
