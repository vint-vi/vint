//! The release thread: hand-off order across batches, drain, a burst that never waits, shutdown, and a
//! placed buffer's range coming back only once the thread dropped it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::ThreadId;
use std::time::Duration;

use super::release::Releaser;

/// Records every drop: the item and the thread it ran on.
fn recorder() -> (Arc<Mutex<Vec<(u32, ThreadId)>>>, impl Fn(u32) + Send + 'static) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    (seen, move |i| sink.lock().unwrap().push((i, std::thread::current().id())))
}

#[test]
fn objects_are_dropped_in_hand_off_order_on_the_release_thread() {
    let (seen, release) = recorder();
    let r = Releaser::spawn("test-release", release).unwrap();
    // Batches of mixed sizes, an empty one among them.
    let mut next = 0;
    for size in [1, 0, 7, 64, 128] {
        r.queue((next..next + size).collect());
        next += size;
    }
    r.drain();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().map(|(i, _)| *i).collect::<Vec<_>>(), (0..200).collect::<Vec<_>>());
    let me = std::thread::current().id();
    assert!(seen.iter().all(|(_, t)| *t != me), "never dropped on the queuing thread");
    assert!(seen.windows(2).all(|w| w[0].1 == w[1].1), "one release thread");
}

#[test]
fn a_burst_is_handed_off_without_waiting_and_loses_nothing() {
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let gate = Mutex::new(gate_rx);
    let done = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&done);
    let r = Releaser::spawn("test-release-burst", move |_: u32| {
        gate.lock().unwrap().recv().unwrap();
        count.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    // The thread is held on the first object: every hand-off must still return.
    const BURST: u32 = 60_000;
    for i in 0..BURST / 100 {
        r.queue((i * 100..(i + 1) * 100).collect());
    }
    assert_eq!(done.load(Ordering::SeqCst), 0, "nothing dropped while the gate is shut");
    assert_eq!(r.backlog(), BURST as usize);
    for _ in 0..BURST {
        gate_tx.send(()).unwrap();
    }
    r.drain();
    assert_eq!(done.load(Ordering::SeqCst), BURST as usize);
    assert_eq!(r.backlog(), 0);
}

#[test]
fn dropping_the_releaser_drains_the_queue() {
    let (seen, release) = recorder();
    let r = Releaser::spawn("test-release-drop", move |i| {
        std::thread::sleep(Duration::from_millis(1));
        release(i);
    })
    .unwrap();
    r.queue((0..10).collect());
    drop(r);
    assert_eq!(seen.lock().unwrap().len(), 10);
}

#[test]
fn a_placed_range_returns_to_its_pool_only_when_the_thread_drops_it() {
    use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};

    use super::buffer::HostBuffer;

    let used = |a: &super::alloc::Allocator| a.stats().0.iter().map(|row| row.used_bytes).sum::<u64>();
    let allocator = super::alloc::tests::allocator();
    let before = used(&allocator);
    let plan = BufferPlan { size: 4096, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go = Mutex::new(go_rx);
    let r = Releaser::spawn("test-release-placed", move |b: HostBuffer| {
        go.lock().unwrap().recv().unwrap();
        drop(b);
    })
    .unwrap();
    r.queue(vec![HostBuffer::create(&allocator, &plan).unwrap()]);
    assert!(used(&allocator) > before, "handed over, not yet freed: the range is still held");
    go_tx.send(()).unwrap();
    r.drain();
    assert_eq!(used(&allocator), before, "the thread's drop returned the range");
}
