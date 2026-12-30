//! The title's fence on a queue's clock: which clock value stands for which
//! title value, and the waits, on the software adapter.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;

use super::*;
use crate::error::Error;

#[test]
fn a_value_stands_for_the_first_signal_that_covers_it() {
    let mut points = Points::default();
    assert_eq!((points.at(1), points.reached(u64::MAX - 1)), (None, None));
    // Two signals behind one execute share its end.
    for (value, at) in [(1, 256), (2, 256), (5, 768)] {
        assert!(points.signal(value, at));
    }
    assert_eq!([1, 2, 3, 5, 6].map(|value| points.at(value)), [Some(256), Some(256), Some(768), Some(768), None]);
    assert_eq!([0, 255, 256, 767, 768].map(|done| points.reached(done)), [None, None, Some(2), Some(2), Some(5)]);
}

#[test]
fn a_value_that_does_not_rise_or_fit_is_refused() {
    let mut points = Points::default();
    assert!(!points.signal(0, 256), "a fence starts at 0");
    assert!(points.signal(4, 512));
    assert!(!points.signal(4, 768) && !points.signal(3, 768));
    assert!(!points.signal(5, 511), "the queue's clock went back");
    assert!(!points.signal(1 << VALUE_BITS, 768));
    assert!(points.signal((1 << VALUE_BITS) - 1, 512));
}

/// Past the room the oldest values stand for a later end: a wait gets longer,
/// an answer stays behind, neither is ever early.
#[test]
fn a_forgotten_value_is_never_early() {
    let mut points = Points::default();
    let count = 3 * KEPT as u64;
    for value in 1..=count {
        assert!(points.signal(value, value * 256));
        for asked in [1, value.div_ceil(2), value] {
            assert!(points.at(asked).unwrap() >= asked * 256);
        }
        for done in [256, value * 128, value * 256] {
            assert!(points.reached(done).unwrap_or(0) * 256 <= done);
        }
    }
    assert_eq!(points.kept.len(), KEPT);
    assert_eq!(points.at(count), Some(count * 256));
}

struct Clock {
    device: ID3D12Device,
    fence: ID3D12Fence,
}

impl Clock {
    fn new() -> Self {
        let device = crate::texture::gpu_detile::tests::warp_device();
        // SAFETY: a live device.
        let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        Self { device, fence }
    }

    fn end(&self, value: u64) -> ClockEnd {
        ClockEnd { fence: self.fence.clone(), value }
    }

    fn reach(&self, value: u64) {
        // SAFETY: a live fence.
        unsafe { self.fence.Signal(value) }.unwrap();
    }
}

fn shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_answers_follow_the_clock() {
    let (clock, other) = (Clock::new(), Clock::new());
    let title = Clocked::new(&clock.device);
    assert_eq!(title.completed(), 0);
    assert_eq!(title.wait(0), Ok(Waited::Complete));
    title.signal(1, clock.end(256)).unwrap();
    title.signal(2, clock.end(512)).unwrap();
    assert_eq!(title.completed(), 0);
    clock.reach(256);
    assert_eq!((title.completed(), title.wait(1)), (1, Ok(Waited::Complete)));
    clock.reach(600);
    assert_eq!((title.wait(2), title.completed()), (Ok(Waited::Complete), 2));
    assert_eq!(shape(title.signal(2, clock.end(1024)).unwrap_err()), VALUE);
    assert_eq!(shape(title.signal(3, other.end(1024)).unwrap_err()), QUEUE);
}

/// A thread that asks for a value the title has not signalled yet waits for
/// the signal, and then for the clock.
#[test]
fn a_wait_before_the_title_s_signal_ends_with_the_clock() {
    let clock = Clock::new();
    let title = Arc::new(Clocked::new(&clock.device));
    let ended = Arc::new(AtomicBool::new(false));
    let waiter = std::thread::spawn({
        let (title, ended) = (Arc::clone(&title), Arc::clone(&ended));
        move || {
            let answer = title.wait(3);
            ended.store(true, Ordering::Release);
            answer
        }
    });
    let sees = |what: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
    };
    sees(&|| title.lock().waiting == 1);
    // Every value up to 2 is reached: not what it asked for.
    title.signal(2, clock.end(256)).unwrap();
    clock.reach(256);
    sees(&|| title.lock().waiting == 1);
    title.signal(3, clock.end(512)).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    assert!(!ended.load(Ordering::Acquire), "signalled, not reached");
    clock.reach(512);
    assert_eq!(waiter.join().unwrap(), Ok(Waited::Blocked));
}

/// One thread signals, another moves the clock, others wait ahead of both:
/// nobody comes back before the clock was there, and everybody comes back.
#[test]
fn waits_race_the_signals_and_the_clock_and_none_is_early_or_lost() {
    const VALUES: u64 = 4_000;
    let clock = Clock::new();
    let title = Clocked::new(&clock.device);
    let given = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for step in [1, 3, 7] {
            let (title, clock) = (&title, &clock);
            scope.spawn(move || {
                for value in (step..=VALUES).step_by(step as usize) {
                    title.wait(value).unwrap();
                    // SAFETY: a live fence.
                    assert!(unsafe { clock.fence.GetCompletedValue() } >= value * 256);
                    assert!(title.completed() >= value);
                }
            });
        }
        scope.spawn(|| {
            for value in 1..=VALUES {
                title.signal(value, clock.end(value * 256)).unwrap();
                given.store(value, Ordering::Release);
            }
        });
        scope.spawn(|| {
            let mut at = 0;
            while at < VALUES {
                let next = given.load(Ordering::Acquire);
                if next > at {
                    at = next;
                    clock.reach(at * 256);
                }
                std::thread::yield_now();
            }
        });
    });
    assert_eq!(title.completed(), VALUES);
}
