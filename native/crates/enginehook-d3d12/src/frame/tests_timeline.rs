//! The owned timeline on a real direct queue: allocation, work and signal are
//! one critical section (review C5), and neither the reads of the clock nor a
//! CPU wait takes the order's lock (review C6).

use std::sync::Arc;
use std::thread;

use windows::Win32::Graphics::Direct3D12::{ID3D12Device};

use super::*;
use enginehook_core::timeline::ROOM;

/// A host device; a machine with none fails the test, never skips it.
fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

fn host() -> FrameHost {
    let device = device();
    let queue = Arc::new(DirectQueue::create(&device).expect("a direct queue"));
    FrameHost::new(&device, &queue).expect("the frame host's fence")
}

#[test]
fn the_clock_is_read_inside_a_submission_without_deadlocking() {
    let host = host();
    let timeline = host.timeline();
    // `booked` runs under the order; the completed read never takes that lock.
    let value = host.submit(&Submit::Signal, &mut |value| assert!(timeline.completed().unwrap() < value)).expect("one submission");
    assert_eq!(value, ROOM);
    timeline.wait_for(value, 5_000).expect("the empty submission completes");
}

#[test]
fn concurrent_submitters_get_distinct_increasing_values() {
    let host = Arc::new(host());
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let host = Arc::clone(&host);
            thread::spawn(move || {
                let mut values = Vec::with_capacity(64);
                for _ in 0..64 {
                    values.push(host.signal_next().expect("ordered submission"));
                }
                values
            })
        })
        .collect();
    let mut all = Vec::new();
    for thread in threads {
        let values = thread.join().expect("a submitter");
        assert!(values.windows(2).all(|pair| pair[0] < pair[1]), "each thread's values rise");
        all.extend(values);
    }
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 4 * 64, "no value was handed out twice");
    assert_eq!(*all.last().unwrap(), 4 * 64 * ROOM);
    host.timeline().wait_for(4 * 64 * ROOM, 5_000).expect("every submission completes");
}

#[test]
fn a_cpu_wait_does_not_hold_the_order() {
    let host = Arc::new(host());
    let first = host.signal_next().unwrap();
    let waiter = {
        let host = Arc::clone(&host);
        thread::spawn(move || host.timeline().wait_for(first, 5_000))
    };
    // A submission while the other thread waits is never blocked behind it.
    let second = host.signal_next().unwrap();
    assert!(second > first);
    waiter.join().unwrap().expect("the first value completes");
    host.timeline().wait_for(second, 5_000).unwrap();
}
