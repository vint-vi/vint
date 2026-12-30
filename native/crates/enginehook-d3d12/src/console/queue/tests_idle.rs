//! Retirement against idle compute queues: a queue no open list can reach
//! does not hold a release; a queue that got (or may get) the list does.

use std::sync::Arc;

use super::*;
use crate::console::queue::{OPEN_LISTS, OPEN_LISTS_FULL};
use crate::fence::{FenceTimeline, Submit};
use crate::queue::ComputeQueue;
use crate::resource::tests::ring_test_device;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};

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

fn order_over(lists: &'static OpenLists) -> QueueOrder {
    QueueOrder::over(Arc::new(FrameHost::adopt(Arc::new(StillTimeline))), lists)
}

fn own_lists() -> &'static OpenLists {
    Box::leak(Box::default())
}

/// A queue of its own on a free slot.
fn compute_order(device: &ID3D12Device, clocks: &Arc<EngineClocks>) -> (Arc<ComputeQueue>, ComputeOrder) {
    let queue = Arc::new(ComputeQueue::create(device).unwrap());
    let order = ComputeOrder::create(&queue, device, Arc::clone(clocks)).unwrap();
    (queue, order)
}

/// Whether the compute queues passed `booked` (the direct queue is not the
/// subject here).
fn compute_passed(booked: &QueueUse, order: &QueueOrder) -> bool {
    let done = order.completed_all();
    booked.0[1..].iter().zip(&done.0[1..]).all(|(used, done)| used <= done)
}

#[test]
fn the_open_lists_answer_the_oldest_ticket_still_open() {
    let lists = OpenLists::new();
    assert!(!lists.any());
    assert_eq!(lists.oldest(), u64::MAX);
    lists.opened(0x10).unwrap();
    lists.opened(0x20).unwrap();
    assert_eq!((lists.tickets(), lists.oldest()), (2, 1));
    // A key that is not open (a direct list, a list never reset) is ignored.
    lists.ended(0x30);
    lists.ended(0);
    assert_eq!(lists.oldest(), 1);
    lists.ended(0x10);
    assert_eq!(lists.oldest(), 2);
    // Reset again with no submission: the earlier recording is discarded,
    // the list is open under a new ticket, still one entry.
    lists.opened(0x20).unwrap();
    assert_eq!((lists.tickets(), lists.oldest()), (3, 3));
    lists.ended(0x20);
    assert!(!lists.any());
    assert_eq!(lists.oldest(), u64::MAX);
}

#[test]
fn more_open_lists_than_entries_is_refused_by_name() {
    let lists = OpenLists::new();
    for key in 1..=OPEN_LISTS {
        lists.opened(key * 0x40).unwrap();
    }
    assert_eq!(lists.opened(0x7fff_0000), Err(OPEN_LISTS_FULL));
    // The refused open holds nothing.
    for key in 1..=OPEN_LISTS {
        lists.ended(key * 0x40);
    }
    assert!(!lists.any());
}

#[test]
fn an_idle_held_queue_does_not_hold_a_release_when_no_list_is_open() {
    // The reviewed defect: a held queue that never submits booked 1 and
    // completed 0, so nothing released was ever freed.
    let device = ring_test_device();
    let order = order_over(own_lists());
    let (_queue, held) = compute_order(&device, order.clocks());
    let booked = order.issued_all();
    assert_eq!(booked.0[held.clock()], 0, "no list open: nothing recorded can reach the queue");
    assert!(compute_passed(&booked, &order), "the idle queue does not hold the release");
}

#[test]
fn a_queue_that_executes_the_list_holds_the_release_until_it_completes() {
    let device = ring_test_device();
    let lists = own_lists();
    let order = order_over(lists);
    let (queue, held) = compute_order(&device, order.clocks());
    // SAFETY: a live device.
    let gate: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let _release = crate::test_gpu_release::GpuWaitRelease::new(&device).wait(&gate, 1).queue(queue.raw());
    // SAFETY: a live queue and fence; the CPU signals the fence below.
    unsafe { queue.raw().Wait(&gate, 1) }.unwrap();
    // The list is recorded, then submitted (not complete), and only then the
    // resource is released: no list is open any more.
    lists.opened(0x100).unwrap();
    let value = held.submit(&Submit::Signal).unwrap();
    lists.ended(0x100);
    let booked = order.issued_all();
    assert_eq!(booked.0[held.clock()], value, "the value the list runs at");
    assert!(!compute_passed(&booked, &order), "the list is still running");
    assert!(!compute_passed(&booked, &order), "the poll moves nothing by itself");
    // SAFETY: a live fence.
    unsafe { gate.Signal(1) }.unwrap();
    assert!(held.wait_for_test(value));
    assert!(compute_passed(&booked, &order), "its completion frees the resource");
}

#[test]
fn an_idle_queue_holds_a_release_only_while_an_earlier_list_is_open() {
    // Two held compute queues. The list recorded before the release goes to
    // the first; the second stays idle and must not hold the release once
    // the list is submitted, by a real signal on its own queue.
    let device = ring_test_device();
    let lists = own_lists();
    let order = order_over(lists);
    let clocks = Arc::clone(order.clocks());
    let (_, a) = compute_order(&device, &clocks);
    let (_, b) = compute_order(&device, &clocks);

    lists.opened(0x100).unwrap();
    let booked = order.issued_all();
    assert_eq!((booked.0[a.clock()], booked.0[b.clock()]), (ROOM, ROOM), "either queue may get the open list");
    // The poll, any number of times: the list is open, nothing moves.
    assert!(!compute_passed(&booked, &order));
    assert!(!compute_passed(&booked, &order));
    let idle = || clocks.engine().promised(b.queue());
    assert_eq!(idle(), 0, "no signal while the list may still reach the queue");

    // The list is submitted on the first queue.
    let value = a.submit(&Submit::Signal).unwrap();
    lists.ended(0x100);
    assert!(a.wait_for_test(value));
    // The poll lets the idle queue signal the booked value itself.
    let _ = order.completed_all();
    assert_eq!(idle(), ROOM);
    assert!(b.wait_for_test(ROOM));
    assert!(compute_passed(&booked, &order), "the idle queue no longer holds the release");

    // The idle queue's next real submission continues its clock.
    let next = b.submit(&Submit::Signal).unwrap();
    assert_eq!(next, 2 * ROOM);
    assert!(b.wait_for_test(next));
}

#[test]
fn a_later_list_does_not_hold_an_earlier_release_and_is_not_passed_by_it() {
    // Lists overlap (one is always open): the first release still gets past
    // the idle queue once *its* list is submitted, and the second release,
    // made while the second list is open, is not freed by that signal.
    let device = ring_test_device();
    let lists = own_lists();
    let order = order_over(lists);
    let clocks = Arc::clone(order.clocks());
    let (_, a) = compute_order(&device, &clocks);
    let (_, b) = compute_order(&device, &clocks);
    let on_b = b.clock();

    lists.opened(0x100).unwrap();
    let first = order.issued_all();
    // The poll fixes the idle queue's value for the releases so far.
    let _ = order.completed_all();
    lists.opened(0x200).unwrap();
    let second = order.issued_all();
    assert_eq!((first.0[on_b], second.0[on_b]), (ROOM, 2 * ROOM), "the later release books the value after");

    let value = a.submit(&Submit::Signal).unwrap();
    lists.ended(0x100);
    assert!(a.wait_for_test(value));
    let _ = order.completed_all();
    assert!(b.wait_for_test(ROOM));
    assert!(first.0[on_b] <= order.completed_all().0[on_b], "the first release is past the idle queue");
    assert!(second.0[on_b] > order.completed_all().0[on_b], "the second list is open: its release waits");

    // The second list goes to the idle queue itself: its value is the booked one.
    let value = b.submit(&Submit::Signal).unwrap();
    lists.ended(0x200);
    assert_eq!(value, 2 * ROOM);
    assert!(b.wait_for_test(value));
    assert!(second.0[on_b] <= order.completed_all().0[on_b]);
}

#[test]
fn a_value_fixed_on_an_idle_queue_is_given_back_when_its_order_goes() {
    let device = ring_test_device();
    let lists = own_lists();
    let order = order_over(lists);
    let clocks = Arc::clone(order.clocks());
    let queue = Arc::new(ComputeQueue::create(&device).unwrap());
    let old = ComputeOrder::create(&queue, &device, Arc::clone(&clocks)).unwrap();
    let slot = old.slot();
    lists.opened(0x100).unwrap();
    let booked = order.issued_all();
    let _ = order.completed_all();
    assert_eq!(clocks.compute[slot].issued.load(Ordering::SeqCst), ROOM, "fixed, not signalled");
    drop(old);
    assert_eq!(clocks.compute[slot].issued.load(Ordering::SeqCst), 0);
    // The next order on the slot issues the booked value at its first
    // submission: the open list, if it lands there, is covered.
    let new = ComputeOrder::create(&queue, &device, Arc::clone(&clocks)).unwrap();
    assert_eq!(new.slot(), slot);
    assert!(booked.0[slot + 1] > order.completed_all().0[slot + 1]);
    let value = new.submit(&Submit::Signal).unwrap();
    lists.ended(0x100);
    assert_eq!(value, ROOM);
    assert!(new.wait_for_test(value));
    assert!(compute_passed(&booked, &order));
}

/// The reviewed defect: two compute lists that both read R are open when R
/// is released. The release books the queue's next value; the first list
/// takes it, the second runs one value later. The queue's retirement clock
/// stays below the booked value until the second list completed.
#[test]
fn a_release_waits_for_every_compute_list_open_before_it() {
    let lists = OpenLists::new();
    let slot = 1;
    lists.issue(slot, 10);
    lists.opened(0xA0).unwrap();
    lists.opened(0xB0).unwrap();
    // The release: the queue's next value.
    let booked = 10 + 1;
    let held = |completed| lists.compute(slot).unwrap().held(completed);
    // The first list takes the booked value and completes.
    lists.issue(slot, 11);
    lists.submitted(0xA0, slot, 11);
    assert!(held(11) < booked, "the second list is open: the release is held although 11 completed");
    // The second list runs one value later.
    lists.issue(slot, 12);
    lists.submitted(0xB0, slot, 12);
    assert!(held(11) < booked, "the second list is in the queue, not complete");
    assert_eq!(held(12), 12, "both completed: the clock is the queue's own again");
    assert!(!lists.any());
}

#[test]
fn a_compute_list_holds_only_the_queue_that_got_it_once_submitted() {
    let lists = OpenLists::new();
    lists.issue(0, 4);
    lists.issue(2, 7);
    lists.opened(0xA0).unwrap();
    let held = |slot: usize, completed| lists.compute(slot).unwrap().held(completed);
    // Open: the queue is not chosen yet, every queue is held at its open value.
    assert_eq!((held(0, 9), held(2, 9), held(3, 9)), (4, 7, 0));
    lists.issue(2, 8);
    lists.submitted(0xA0, 2, 8);
    assert_eq!((held(0, 9), held(3, 9)), (9, 9), "the other queues never get the list");
    assert_eq!(held(2, 7), 7, "in the queue at 8, not complete");
    assert_eq!(held(2, 8), 8);
    // A list dropped while open holds nothing.
    lists.opened(0xC0).unwrap();
    lists.gone(0xC0);
    assert_eq!((held(0, 9), held(2, 9)), (9, 9));
    assert!(!lists.any());
}
