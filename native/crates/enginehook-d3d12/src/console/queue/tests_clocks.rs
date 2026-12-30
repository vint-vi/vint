//! The engine queues' clocks as the retirement and the readbacks read them.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};

use super::*;
use crate::fence::{FenceTimeline, Submit};
use crate::test_gpu_release::GpuWaitRelease;

struct StillTimeline;

impl FenceTimeline for StillTimeline {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        booked(1);
        Ok(1)
    }

    fn completed(&self) -> Result<u64> {
        Ok(0)
    }

    fn wait_for(&self, _value: u64, _timeout_ms: u32) -> Result<()> {
        Ok(())
    }
}

#[test]
fn the_engine_clocks_cover_the_direct_queue_and_idle_compute_slots() {
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(Arc::new(StillTimeline))));
    order.signal_next().unwrap();
    let issued = order.issued_all();
    assert_eq!(issued.0[0], 1 + ROOM, "the end of the direct queue's next submission after 1");
    assert!(issued.0[1..].iter().all(|v| *v == 0), "no compute queue issued anything");
    let done = order.completed_all();
    assert_eq!(done.0[0], 0);
    assert!(done.0[1..].iter().all(|v| *v == u64::MAX), "an unheld slot runs nothing");
    assert!(!issued.passed(&done), "the direct queue has not reached 1");
}

#[test]
fn the_uploader_binds_once_and_a_queue_waits_for_its_batch() {
    use crate::resource::tests::{bound_uploader, ring_test_device, wait_fence};

    let device = ring_test_device();
    let up = bound_uploader(&device);
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(Arc::new(StillTimeline))));
    order.bind_uploads(Arc::clone(up.timeline())).unwrap();
    let again = order.bind_uploads(Arc::clone(up.timeline())).unwrap_err();
    assert_eq!(again.name(), "unsupported-shape");

    // Nothing uploaded: nothing to wait for and nothing submitted.
    let born = up.signalled();
    assert_eq!(up.timeline().visible().unwrap(), Default::default());
    assert_eq!((up.signalled(), up.in_flight()), (born, 0));
    // Two uploads join one open batch: one value, unsignalled until an
    // engine queue needs it.
    let first = up.record(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    let second = up.record(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    assert_eq!(first, second, "one batch, one value");
    assert_eq!(up.signalled(), born, "not submitted before an engine queue needs it");
    let target = up.timeline().visible().unwrap().copy;
    assert_eq!(target, first, "the engine queue waits for the batch it submitted");
    assert_eq!(up.in_flight(), 1, "one list, one execute, one signal");
    wait_fence(&up, target);
    // The next upload opens a new batch at the next value.
    let third = up.record(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    assert_eq!(third, first + 1);
    assert_eq!(up.flush().unwrap(), third);
    wait_fence(&up, third);
}

/// A direct-queue timeline that gives the values the product's does and
/// completes what the test says.
struct CountingTimeline {
    next: std::sync::atomic::AtomicU64,
    done: std::sync::atomic::AtomicU64,
}

impl FenceTimeline for CountingTimeline {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        let value = self.next.fetch_add(ROOM, Ordering::SeqCst) + ROOM;
        booked(value);
        Ok(value)
    }

    fn completed(&self) -> Result<u64> {
        Ok(self.done.load(Ordering::SeqCst))
    }

    fn wait_for(&self, _value: u64, _timeout_ms: u32) -> Result<()> {
        Ok(())
    }
}

#[test]
fn a_release_covers_a_list_recorded_before_it_and_submitted_after_it() {
    // Review finding 1: the engine records a list that reads R, releases R,
    // and only then submits the list. The retirement value read at release
    // must not be passed before that submission completes.
    let timeline = Arc::new(CountingTimeline { next: Default::default(), done: Default::default() });
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(timeline.clone())));
    let first = order.signal_next().unwrap();
    timeline.done.store(first, Ordering::SeqCst);

    // Release of R while its list is recorded, not submitted.
    let booked = order.issued_all();
    assert!(!booked.passed(&order.completed_all()), "the recorded list has not run");
    // The recorded list is submitted after the release.
    let list = order.signal_next().unwrap();
    assert!(list <= booked.0[0], "the list runs at or below the booked value");
    assert!(!booked.passed(&order.completed_all()), "still running");
    timeline.done.store(list, Ordering::SeqCst);
    assert!(booked.passed(&order.completed_all()), "its completion frees R");
}

/// A compute queue whose submissions stay in its driver until [`Self::open`].
struct Gated {
    queue: Arc<ComputeQueue>,
    order: ComputeOrder,
    gate: ID3D12Fence,
    _release: GpuWaitRelease,
}

impl Gated {
    fn new(device: &ID3D12Device, clocks: &Arc<EngineClocks>) -> Self {
        let queue = Arc::new(ComputeQueue::create(device).unwrap());
        let order = ComputeOrder::create(&queue, device, Arc::clone(clocks)).unwrap();
        // SAFETY: a live device.
        let gate: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        // SAFETY: a live queue and fence; released at the end of the test.
        unsafe { queue.raw().Wait(&gate, 1) }.unwrap();
        let _release = GpuWaitRelease::new(device).wait(&gate, 1).queue(queue.raw());
        Self { queue, order, gate, _release }
    }

    fn open(&self) {
        // SAFETY: a live fence.
        unsafe { self.gate.Signal(1) }.unwrap();
    }
}

/// Review finding 7: a slot claimed again must neither free a resource the
/// old queue may still read nor strand one booked on the old queue's values.
#[test]
fn a_reused_compute_slot_goes_on_from_the_old_queues_values() {
    let device = crate::resource::tests::ring_test_device();
    // A compute list is open for the whole test: a held queue books its next
    // value.
    let lists: &'static OpenLists = Box::leak(Box::default());
    lists.opened(0x1000).unwrap();
    let order = QueueOrder::over(Arc::new(FrameHost::adopt(Arc::new(StillTimeline))), lists);
    let clocks = Arc::clone(order.clocks());
    let Gated { queue: _queue, order: old, gate, _release } = Gated::new(&device, &clocks);
    let (slot, clock) = (old.slot(), old.clock());
    for _ in 0..3 {
        old.submit(&Submit::Signal).unwrap();
    }
    let booked = order.issued_all();
    assert_eq!(booked.0[clock], 4 * ROOM, "a held slot books its next value");

    // The old order goes away while its queue still runs.
    drop(old);
    assert_eq!(order.issued_all().0[clock], 3 * ROOM, "no list reaches an unheld slot again");
    assert_eq!(clocks.compute[slot].completed(), 0, "not MAX: the old queue still runs");
    assert_eq!(clocks.passed()[clock], 0, "the native allocators see it too");

    // A new queue takes the slot once the old one has completed all.
    // SAFETY: a live fence.
    unsafe { gate.Signal(1) }.unwrap();
    let queue = Arc::new(ComputeQueue::create(&device).unwrap());
    let new = ComputeOrder::create(&queue, &device, Arc::clone(&clocks)).unwrap();
    assert_eq!(new.slot(), slot);
    assert_eq!(clocks.compute[slot].completed(), 3 * ROOM, "its fence is born at the old queue's last value");
    // Its first submission ends at the value booked under the old queue, so
    // that release is freed by it, not stranded.
    assert!(booked.0[clock] > order.completed_all().0[clock]);
    let value = new.submit(&Submit::Signal).unwrap();
    assert_eq!(value, booked.0[clock]);
    assert!(new.wait_for_test(value));
    assert_eq!(clocks.compute[slot].completed(), value);
    drop(new);
    assert_eq!(clocks.compute[slot].completed(), u64::MAX, "drained and unheld: nothing runs");
    assert_eq!(clocks.passed()[clock], value, "never past what was issued: a later queue continues from it");
}

#[test]
fn a_compute_clock_wait_names_a_clock_outside_the_compute_range() {
    let clocks = EngineClocks::new();
    let index = |clock| match clocks.wait_compute(clock, 1, 10) {
        Err(Error::Unsupported { shape, .. }) => shape,
        other => panic!("{other:?}"),
    };
    assert_eq!(index(0), "compute-clock-index", "clock 0 is the direct queue");
    assert_eq!(index(COMPUTE_CLOCKS + 1), "compute-clock-index");
    // A slot no queue holds and no earlier fence still runs: nothing is in
    // flight on it.
    assert!(clocks.wait_compute(1, 5, 10).is_ok());
}

#[test]
fn a_release_outlives_a_direct_list_submitted_several_submissions_after_it() {
    // Live shape (device hang, page fault in a texture destroyed two values
    // after its release): direct list A records a use of R, R is released,
    // other lists are submitted and complete, and only then A is submitted.
    // The booked value (the next submission) is passed before A runs.
    let lists: &'static OpenLists = Box::leak(Box::default());
    let timeline = Arc::new(CountingTimeline { next: Default::default(), done: Default::default() });
    let order = QueueOrder::over(Arc::new(FrameHost::adopt(timeline.clone())), lists);
    let first = order.signal_next().unwrap();
    timeline.done.store(first, Ordering::SeqCst);

    lists.direct().opened(0xA0).unwrap();
    let booked = order.issued_all();
    // Two other submissions complete.
    order.signal_next().unwrap();
    let other = order.signal_next().unwrap();
    timeline.done.store(other, Ordering::SeqCst);
    assert!(booked.passed(&order.completed_all()), "the queue's own clock passed the booked value");
    assert!(!booked.passed(&order.retired_all()), "A is open: R is not retired");
    // A is submitted.
    let list = order.signal_next().unwrap();
    lists.direct().submitted(0xA0, list);
    assert!(!booked.passed(&order.retired_all()), "A runs: R is not retired");
    timeline.done.store(list, Ordering::SeqCst);
    assert!(booked.passed(&order.retired_all()), "A completed: R is retired");
    assert_eq!(order.retired_all(), order.completed_all(), "nothing held any more");
}

/// The whole path of a native allocator, through the list's own calls: the
/// title resets its allocator before the submission, another list is recorded
/// meanwhile, and the submission comes last. The native one is reset only
/// behind the value of its last list.
#[test]
fn a_native_allocator_outlives_the_title_s_early_reset_and_a_late_submission() {
    use crate::console::allocator::{ConsoleAllocator, Natives, create, reset_body};
    use crate::console::list::{ConsoleList, ListHandle, ListKind};
    use crate::object::{self, This};
    use windows::core::Interface;

    let device = crate::texture::gpu_detile::tests::warp_device();
    let info = crate::device::DeviceInfo::from_device(&device).expect("the device facts");
    let memory = Arc::new(crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the memory"));
    let timeline = Arc::new(CountingTimeline { next: Default::default(), done: Default::default() });
    let clocks = Arc::new(EngineClocks::new());
    assert!(clocks.direct.set(timeline.clone()).is_ok());
    let natives = Natives::new(&device, &clocks);
    let title = create(&natives, &memory, &Arc::default(), 0).expect("a console allocator").cast_const();
    let make = || ConsoleList::new_pool(ListKind::Direct, ListHandle::create_closed(&device, ListKind::Direct).expect("a list"));
    // One recording of `list`; answers the native allocator it used.
    let record = |list: &mut ConsoleList, work: u32| {
        let lease = unsafe { &*title }.lease().expect("a native allocator");
        let native = lease.native().raw().expect("made").as_raw() as usize;
        list.reset_pool(&lease.native()).expect("no open list on it");
        list.hold_allocator(lease);
        list.set_draws_for_test(work);
        list.title_close().expect("the title's close");
        native
    };
    let full = crate::console::native_allocators::WORK;
    let (mut a, mut b) = (make(), make());

    // A fills its native allocator, is closed and not submitted.
    let first = record(&mut a, full);
    assert_eq!(reset_body(title as This), Ok(()), "the title's reset frees upload data only");
    timeline.done.store(100, Ordering::SeqCst);
    let second = record(&mut b, full);
    assert_ne!(second, first, "A can still be submitted");
    // A is submitted at 101 and recorded again while the card runs it.
    a.mark_submitted(101);
    a.stamp_clock(0, 101);
    b.mark_submitted(102);
    b.stamp_clock(0, 102);
    let third = record(&mut a, full);
    assert!(third != first && third != second, "the card still runs both");
    timeline.done.store(101, Ordering::SeqCst);
    assert_eq!(record(&mut b, 0), first, "A's first recording completed: reset and used again");
    // A's second recording is never submitted: recorded again, it gives its
    // native allocator up.
    timeline.done.store(102, Ordering::SeqCst);
    record(&mut a, full);
    for list in [&mut a, &mut b] {
        list.retire_after_fence();
    }
    drop((a, b));
    assert_eq!(object::release_boxed::<ConsoleAllocator>(title as This), 0, "no list keeps it past its close");
}

/// A write-end readback copy recorded on a compute list is ready only once
/// the compute queue's own fence passes that list's submission: a direct
/// submission of another list leaves it unsubmitted, the compute stamp is
/// the slot's clock value, and the gate's wait on that clock
/// gives up before the fence reaches it and passes once it does.
#[test]
fn a_compute_readback_copy_is_ready_only_after_its_compute_fence() {
    use crate::resource::tests::ring_test_device;
    use crate::texture::readback::{self, Child, Taken};

    let device = ring_test_device();
    let clocks = Arc::new(EngineClocks::new());
    let gated = Gated::new(&device, &clocks);
    let clock = gated.order.clock();

    let parent = 0x6A10_0000usize as *mut std::ffi::c_void;
    let child = Child {
        buffer: 0x6A20_0000usize as *mut _,
        format: 36,
        width: 128,
        height: 128,
        row_pitch: 512,
        at_write_end: true,
        slot_stride: 0,
        offset: 0,
        mapped: 0,
    };
    readback::register(parent, child).unwrap();
    let (at, _) = readback::at_write_end(parent).unwrap();
    let (compute_list, direct_list) = (0xCA00usize, 0xCB00usize);
    readback::recorded(at, compute_list, 1);
    let notes = readback::ListCopies::new();
    notes.note(at);
    // The direct queue's clock stamps only the lists it submitted.
    readback::stamp(at, direct_list, 1, 9);
    assert_eq!(readback::take(parent), Taken::NotSubmitted, "a direct submission of another list");

    let value = gated.order.submit(&Submit::Signal).unwrap();
    notes.submitted_on(compute_list, 1, clock, value);
    assert_eq!(readback::take(parent), Taken::Compute { clock, value });

    assert!(clocks.wait_compute(clock, value, 10).is_err(), "the compute fence has not passed the copy");
    assert!(clocks.compute[gated.order.slot()].completed() < value);
    gated.open();
    assert!(clocks.wait_compute(clock, value, 5_000).is_ok(), "ready once the compute fence passes it");
    assert!(readback::unregister(parent));
}
