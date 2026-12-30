//! The lane's waits on the software adapter: a queue that is slow is waited
//! for, one that stands still ends the wait by its name, a removed device ends
//! it at once. No window and no swap chain: an event stands for the chain's
//! latency object.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Device5, ID3D12Fence};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::Interface;

use super::super::*;
use crate::fence::Submit;
use crate::frame::FrameHost;
use crate::test_gpu_release::GpuWaitRelease;

/// For a queue that stands.
const STILL_MS: u32 = 500;
/// For a queue that is slow.
const SLOW_MS: u32 = 2_000;
/// The steps of the slow queue: one is a fifth of [`SLOW_MS`], so that a busy
/// machine may be late with it, and all of them are longer than it.
const STEPS: u64 = 6;
const STEP: Duration = Duration::from_millis(400);

fn shape(error: &Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => other.name(),
    }
}

/// A direct queue whose fence moves by one value per step of `gate`.
struct Slow {
    // Released before the queue goes.
    _release: GpuWaitRelease,
    timeline: Arc<dyn FenceTimeline>,
    gate: ID3D12Fence,
    last: u64,
    allocator: ID3D12CommandAllocator,
    device: ID3D12Device,
}

impl Slow {
    fn new() -> Self {
        // A device of the test's own: one test removes it.
        let device = crate::texture::gpu_detile::tests::create_warp_device();
        let queue = Arc::new(DirectQueue::create(&device).unwrap());
        let timeline = FrameHost::new(&device, &queue).unwrap().timeline();
        // SAFETY: a live device.
        let (gate, allocator) = unsafe {
            let gate: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (gate, device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap())
        };
        let _release = GpuWaitRelease::new(&device).wait(&gate, STEPS).queue(queue.raw());
        let mut last = 0;
        for step in 1..=STEPS {
            // SAFETY: a live queue and fence; the guard's drop is the last step.
            unsafe { queue.raw().Wait(&gate, step) }.unwrap();
            last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
        }
        Self { _release, timeline, gate, last, allocator, device }
    }

    /// Goes through the steps on another thread, then does `then`.
    fn go(&self, then: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
        let gate = self.gate.clone();
        std::thread::spawn(move || {
            for step in 1..=STEPS {
                std::thread::sleep(STEP);
                // SAFETY: a live fence, raised from the CPU.
                unsafe { gate.Signal(step) }.unwrap();
            }
            then();
        })
    }

    /// Removes the device a moment later, on another thread.
    fn remove(&self) -> std::thread::JoinHandle<()> {
        let device = self.device.cast::<ID3D12Device5>().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(STEP);
            // SAFETY: a live device.
            unsafe { device.RemoveDevice() };
        })
    }

    fn copied(&self, still_ms: u32) -> Result<()> {
        wait_copied(&*self.timeline, &self.allocator, self.last, still_ms)
    }

    fn shown(&self, latency: &Latency, still_ms: u32) -> Result<()> {
        wait_shown(latency.0, &*self.timeline, still_ms)
    }
}

/// An event in the place of the chain's latency object: not signalled, as
/// after a present nobody made. The process's end closes it.
#[derive(Clone, Copy)]
struct Latency(HANDLE);

// SAFETY: an event handle is used from any thread.
unsafe impl Send for Latency {}

impl Latency {
    fn new() -> Self {
        // SAFETY: a plain event, no name and no attributes.
        Self(unsafe { CreateEventW(None, false, false, None) }.unwrap())
    }

    fn show(self) {
        // SAFETY: a live event.
        unsafe { SetEvent(self.0) }.unwrap();
    }
}

#[test]
fn a_copy_is_waited_for_while_the_queue_moves_and_not_when_it_stands() {
    let slow = Slow::new();
    assert_eq!(shape(&slow.copied(STILL_MS).unwrap_err()), WAIT_STALLED);
    let steps = slow.go(|| {});
    slow.copied(SLOW_MS).unwrap();
    steps.join().unwrap();
}

#[test]
fn a_frame_is_waited_for_while_the_queue_moves() {
    let slow = Slow::new();
    let latency = Latency::new();
    let begun = Instant::now();
    let steps = slow.go(move || latency.show());
    slow.shown(&latency, SLOW_MS).unwrap();
    assert!(begun.elapsed() > Duration::from_millis(u64::from(SLOW_MS)));
    steps.join().unwrap();
}

/// A present that was skipped leaves the object unsignalled for good: once the
/// work before it is done the fence stands, and the wait ends.
#[test]
fn a_frame_nobody_presents_ends_the_wait_once_the_queue_stands() {
    let slow = Slow::new();
    let steps = slow.go(|| {});
    let ended = slow.shown(&Latency::new(), SLOW_MS).unwrap_err();
    assert!(ended.is_timeout(), "{ended:?}");
    assert!(slow.timeline.completed().unwrap() >= slow.last, "not before the work was done");
    steps.join().unwrap();
}

/// The long limit does not hold a lost device back.
#[test]
fn a_removed_device_ends_both_waits_at_once() {
    let slow = Slow::new();
    let begun = Instant::now();
    let removal = slow.remove();
    let ended = slow.shown(&Latency::new(), STALL_MS).unwrap_err();
    assert!(ended.is_device_lost(), "{ended:?}");
    assert_eq!(shape(&slow.copied(STALL_MS).unwrap_err()), WAIT_DEVICE_REMOVED);
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    removal.join().unwrap();
}
