//! The engine queues' timeline as its callers use it, on the software adapter:
//! what is held on the CPU, what lets it go, and what is refused.

use enginehook_core::timeline::ROOM;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Device, ID3D12Fence};

use super::*;
use crate::console::labels::LabelSync;
use crate::console::queue::submission::{Submitted, Units};
use crate::console::queue::{ComputeOrder, FrameOrder, QueueOrder, RetireClocks};
use crate::device::{AdapterRequest, DeviceOpen, DeviceRequirements, open};
use crate::frame::FrameHost;
use crate::queue::{ComputeQueue, DirectQueue};
use crate::resource::upload::{Class, Uploader};

const UPDATE: u64 = 3;

/// A list of one part with labels and no host command.
struct Part(LabelSync);

impl Submitted for Part {
    fn faulted(&self) -> bool {
        false
    }
    fn sealed(&self) -> bool {
        false
    }
    fn handle(&self, _: usize) -> Result<ID3D12CommandList> {
        Err(named("console-list-native-missing"))
    }
    fn close_for_submission(&mut self) -> Result<()> {
        Ok(())
    }
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn submitted_value(&self) -> u64 {
        0
    }
    fn mark_submitted(&mut self, _: u64) {}
    fn read_labels(
        &self,
        _: usize,
        read: &mut dyn FnMut(&LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        read(&self.0)
    }
    fn has_commands(&self, _: usize) -> bool {
        false
    }
}

/// The direct queue and two compute queues of one device.
struct Engine {
    order: QueueOrder,
    compute: [ComputeOrder; 2],
    queue: Arc<DirectQueue>,
    device: DeviceOpen,
}

impl Engine {
    fn new() -> Self {
        let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).unwrap();
        let queue = Arc::new(DirectQueue::create(device.device()).unwrap());
        let order = QueueOrder::new(Arc::new(FrameHost::new(device.device(), &queue).unwrap()));
        let compute = [(); 2].map(|()| {
            let queue = Arc::new(ComputeQueue::create(device.device()).unwrap());
            ComputeOrder::create(&queue, device.device(), Arc::clone(order.clocks())).unwrap()
        });
        Self { order, compute, queue, device }
    }

    fn timeline(&self) -> &Arc<EngineTimeline> {
        self.order.clocks().engine()
    }

    /// Submits one list of labels on `queue`.
    fn labels(&self, queue: QueueId, waits: &[(u8, u64)], writes: &[(u8, u64)], update: u64) -> Result<u64> {
        let mut part = Part(LabelSync::EMPTY);
        for &(label, value) in waits {
            part.0.record_wait(label, value).unwrap();
        }
        for &(label, value) in writes {
            part.0.record_write(label, value).unwrap();
        }
        let lists: [&mut dyn Submitted; 1] = [&mut part];
        let batch = Batch { lists: &lists, units: Units { count: 1, empty: 1 }, handles: &[], update };
        self.timeline().submit_on(queue, &Submit::Batch(&batch), &mut |_| {})
    }

    fn done(&self, queue: QueueId) -> u64 {
        let state = self.timeline().lock();
        let clock = state.clocks[index(queue)].as_ref().unwrap();
        // SAFETY: a live fence.
        unsafe { clock.fence().GetCompletedValue() }
    }

    fn fence(device: &ID3D12Device) -> ID3D12Fence {
        // SAFETY: a live device.
        unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
    }
}

fn shape_of(error: &Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => other.name(),
    }
}

/// A submission whose label nobody wrote stays on the CPU, its value given;
/// the other queues go on, and the thread that hands the write hands it too.
#[test]
fn a_submission_held_for_a_label_goes_with_the_write_of_another_queue() {
    let engine = Engine::new();
    let timeline = engine.timeline();
    let [held, free] = &engine.compute;
    assert_eq!(engine.labels(held.queue(), &[(5, 1)], &[(6, 1)], 0).unwrap(), ROOM);
    assert_eq!(timeline.promised(held.queue()), ROOM, "a release books behind the held work");
    assert!(timeline.held_text().contains("compute0"), "{}", timeline.held_text());
    // Told once per wait, after the bound.
    assert!(!timeline.held_long(1_000, 5_000));
    assert!(timeline.held_long(6_000, 5_000));
    assert!(!timeline.held_long(12_000, 5_000));

    let other = free.submit(&Submit::Signal).unwrap();
    assert!(free.wait_for_test(other), "another queue goes on");
    assert_eq!(engine.done(held.queue()), 0);
    assert!(!timeline.reached(5, 1) && !timeline.reached(6, 1));

    let value = engine.labels(QueueId::Direct, &[], &[(5, 1)], 0).unwrap();
    assert_eq!(timeline.held_text(), "");
    assert!(held.wait_for_test(ROOM));
    timeline.wait_for(value, 5_000).unwrap();
    assert!(timeline.reached(5, 1) && timeline.reached(6, 1));
    assert!(!timeline.held_long(20_000, 5_000));
}

/// Two compute queues write one label in turn (the title hands each frame's
/// fork the next queue): a waiter of the later value goes with the later
/// writer only.
#[test]
fn a_waiter_goes_with_the_queue_that_writes_its_value() {
    let engine = Engine::new();
    let [first, second] = [engine.compute[0].queue(), engine.compute[1].queue()];
    engine.labels(QueueId::Direct, &[(7, 12)], &[], 0).unwrap();
    engine.labels(first, &[], &[(7, 11)], 0).unwrap();
    assert!(!engine.timeline().held_text().is_empty());
    engine.labels(second, &[], &[(7, 12)], 0).unwrap();
    assert_eq!(engine.timeline().held_text(), "");
    engine.timeline().wait_for(ROOM, 5_000).unwrap();
}

#[test]
fn a_submission_waits_for_the_cpus_update() {
    let engine = Engine::new();
    let timeline = engine.timeline();
    let value = engine.labels(QueueId::Direct, &[], &[], UPDATE).unwrap();
    assert_eq!(timeline.update(|| UPDATE - 1).unwrap(), UPDATE - 1);
    assert_eq!(engine.done(QueueId::Direct), 0);
    assert!(!timeline.held_text().is_empty());
    timeline.update(|| UPDATE).unwrap();
    timeline.wait_for(value, 5_000).unwrap();
    assert_eq!(shape_of(&timeline.update(|| UPDATE - 1).unwrap_err()), UPDATE_NOT_MONOTONIC);
}

/// The title's signal stays behind the work it was given after: what the title
/// frees on it, the held work can still read. The end it stands for is one the
/// clock has not been handed yet.
#[test]
fn the_end_of_a_queue_covers_the_work_it_holds() {
    let engine = Engine::new();
    let (timeline, compute) = (engine.timeline(), engine.compute[0].queue());
    let held = engine.labels(QueueId::Direct, &[(8, 1)], &[], 0).unwrap();
    let end = timeline.end_of(QueueId::Direct).unwrap();
    assert_eq!(end.value, held);
    // SAFETY: a live fence.
    assert!(unsafe { end.fence.GetCompletedValue() } < end.value);
    let writer = engine.labels(compute, &[], &[(8, 1)], 0).unwrap();
    wait_raw(&end.fence, end.value, end.value, 5_000).unwrap();
    // Another queue has a clock of its own.
    let other = timeline.end_of(compute).unwrap();
    assert_eq!(other.value, writer);
    assert_ne!(windows::core::Interface::as_raw(&other.fence), windows::core::Interface::as_raw(&end.fence));
    assert_eq!(shape_of(&timeline.end_of(QueueId::Compute(3)).err().unwrap()), super::super::timeline_host::NO_CLOCK);
}

/// A present behind held work is not made: its caller is told, waits for it
/// bounded, and gets its answer from the thread that made it.
#[test]
fn a_present_behind_held_work_is_made_when_the_label_is_written() {
    let engine = Engine::new();
    let timeline = engine.timeline();
    let window = crate::present::lane::tests::TestWindow::new();
    let chain = crate::present::swapchain::WindowChain::create(&engine.device, &engine.queue, window.0).unwrap();
    assert!(timeline.present(chain.call(0, false).unwrap()).unwrap().is_some(), "nothing is held: made at once");
    assert!(timeline.presented(0).unwrap().is_none(), "and answered once");

    engine.labels(QueueId::Direct, &[(9, 1)], &[], 0).unwrap();
    assert!(timeline.present(chain.call(0, false).unwrap()).unwrap().is_none());
    assert_eq!(shape_of(&timeline.presented(10).unwrap_err()), PRESENT_HELD_LONG);
    engine.labels(engine.compute[0].queue(), &[], &[(9, 1)], 0).unwrap();
    assert!(timeline.presented(5_000).unwrap().is_some());
    let last = FrameOrder::signal_next(&engine.order).unwrap();
    timeline.wait_for(last, 5_000).unwrap();
}

/// A present stays held while the direct queue still works: that wait goes on.
/// With the queue at rest nothing will make it, and the wait ends by its name.
/// (No swap chain: the count of the presents to make is set by hand.)
#[test]
fn a_held_present_is_waited_for_while_the_direct_queue_moves() {
    use crate::test_gpu_release::GpuWaitRelease;
    const STILL_MS: u32 = 500;
    // A step is a fifth of the wait, so that a busy machine may be late with
    // one, and all of them are longer than it.
    const SLOW_MS: u32 = 2_000;
    let engine = Engine::new();
    let timeline = engine.timeline();
    let gate = Engine::fence(engine.device.device());
    let _release = GpuWaitRelease::new(engine.device.device()).wait(&gate, 6).queue(engine.queue.raw());
    for step in 1..=6 {
        // SAFETY: a live queue and fence; the guard's drop is the last step.
        unsafe { engine.queue.raw().Wait(&gate, step) }.unwrap();
        FrameOrder::signal_next(&engine.order).unwrap();
    }
    timeline.lock().presents = 1;
    assert_eq!(shape_of(&timeline.presented(STILL_MS).unwrap_err()), PRESENT_HELD_LONG);
    let made = Arc::clone(timeline);
    let steps = std::thread::spawn(move || {
        for step in 1..=6 {
            std::thread::sleep(Duration::from_millis(400));
            // SAFETY: a live fence, raised from the CPU.
            unsafe { gate.Signal(step) }.unwrap();
        }
        made.lock().presents = 0;
        made.made.notify_all();
    });
    assert!(timeline.presented(SLOW_MS).unwrap().is_none());
    steps.join().unwrap();
}

/// A held present on a removed device: no wait of the whole bound.
#[test]
fn a_device_removed_under_a_held_present_is_device_lost_at_once() {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    // A device of the test's own: the others stay alive.
    let device = crate::texture::gpu_detile::tests::create_warp_device();
    let queue = Arc::new(DirectQueue::create(&device).unwrap());
    let frame = FrameHost::new(&device, &queue).unwrap();
    frame.engine().lock().presents = 1;
    let removal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        // SAFETY: a live device.
        unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    });
    let begun = std::time::Instant::now();
    let ended = frame.engine().presented(fence::STALL_MS).unwrap_err();
    assert!(ended.is_device_lost(), "{ended:?}");
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    removal.join().unwrap();
}

#[test]
fn an_idle_queue_signals_only_when_told_to() {
    let engine = Engine::new();
    let timeline = engine.timeline();
    let queue = engine.compute[1].queue();
    assert!(!timeline.signal_idle(QueueId::Compute(3), |_| panic!("no queue is on this slot")).unwrap());
    assert!(!timeline.signal_idle(queue, |next| next != ROOM).unwrap());
    assert_eq!(timeline.promised(queue), 0);
    assert!(timeline.signal_idle(queue, |next| next == ROOM).unwrap());
    assert!(engine.compute[1].wait_for_test(ROOM));
}

#[test]
fn a_queue_takes_no_slot_whose_work_is_still_held() {
    let engine = Engine::new();
    let queue = engine.compute[0].queue();
    engine.labels(queue, &[(4, 1)], &[], 0).unwrap();
    let refused = engine.timeline().attach(queue, |_| panic!("no clock is made")).err().unwrap();
    assert_eq!(shape_of(&refused), QUEUE_HOLDS);
}

/// A batch runs after the uploads recorded before it, on the GPU: the queue
/// waits for an upload that still runs, and for none that completed.
#[test]
fn a_batch_waits_for_the_uploads_still_running() {
    let engine = Engine::new();
    let timeline = engine.timeline();
    let up = Uploader::new(engine.device.device(), &engine.queue).unwrap();
    engine.order.bind_uploads(Arc::clone(up.timeline())).unwrap();
    assert_eq!(shape_of(&timeline.bind_uploads(Arc::clone(up.timeline())).unwrap_err()), UPLOADS_BOUND);

    let done = up.record(up.lease(Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    up.flush().unwrap();
    crate::resource::tests::wait_fence(&up, done);
    let value = engine.labels(QueueId::Direct, &[], &[], 0).unwrap();
    timeline.wait_for(value, 5_000).unwrap();
    assert_eq!(timeline.waited_uploads(QueueId::Direct), 0, "it had completed");

    let gate = Engine::fence(engine.device.device());
    let _release = crate::test_gpu_release::GpuWaitRelease::new(engine.device.device())
        .wait(&gate, 1)
        .queue(up.timeline().queue_for_test(crate::resource::upload::Engine::Copy))
        .queue(engine.queue.raw());
    up.timeline().hold_for_test(crate::resource::upload::Engine::Copy, &gate, 1);
    let running = up.record(up.lease(Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    let value = engine.labels(QueueId::Direct, &[], &[], 0).unwrap();
    assert!(up.signalled() >= running, "the batch sent it");
    assert_eq!(timeline.held_text(), "", "a wait of the queue, not of the CPU");
    assert_eq!(timeline.waited_uploads(QueueId::Direct), running);
    assert!(timeline.wait_for(value, 50).is_err());
    // SAFETY: a live fence.
    unsafe { gate.Signal(1) }.unwrap();
    timeline.wait_for(value, 5_000).unwrap();
}

/// A device's timeline is its own: another's is alive beside it with the same
/// labels, and it goes with its device, uploader bound and all.
#[test]
fn a_timeline_goes_with_its_device() {
    let (first, second) = (Engine::new(), Engine::new());
    let up = Uploader::new(first.device.device(), &first.queue).unwrap();
    first.order.bind_uploads(Arc::clone(up.timeline())).unwrap();
    let value = first.labels(QueueId::Direct, &[], &[(5, 7)], 0).unwrap();
    first.timeline().wait_for(value, 5_000).unwrap();
    assert!(first.timeline().reached(5, 7));
    assert!(!second.timeline().reached(5, 7));

    let gone = Arc::downgrade(first.timeline());
    drop(up);
    drop(first);
    assert_eq!(gone.strong_count(), 0);
    let value = second.labels(QueueId::Direct, &[], &[(5, 1)], 0).unwrap();
    second.timeline().wait_for(value, 5_000).unwrap();
}
