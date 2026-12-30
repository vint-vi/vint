//! Reading lifetime and the lock-free read side under a polling thread.

use std::sync::atomic::AtomicBool;

use super::*;

fn refs(reading: *const Reading) -> u32 {
    super::super::reading(reading).refs.load(Ordering::Acquire)
}

/// Poll `n` gives the pad `left_x = (n + 1) / 10000`: never the rest state,
/// which a pad must leave once before it shows, and its reading's sequence is
/// `n + 1`.
fn set_pad(host: &Mutex<FakeHost>, n: usize) {
    host.lock().unwrap().pads[1] = Some(PadState {
        left_x: (n + 1) as f32 / 10000.0,
        ..Default::default()
    });
}

#[test]
fn a_reading_is_freed_by_the_last_release_after_eviction() {
    let (hub, host) = fake();
    set_pad(&host, 0);
    hub.poll();
    let held = current(hub, GAMEPAD_KIND, 1).unwrap();
    assert_eq!(refs(held), 2, "the history and the title each hold one");
    for i in 1..=HISTORY {
        set_pad(&host, i);
        hub.poll();
    }
    assert!(
        hub.slots()[1]
            .history
            .iter()
            .all(|r| r.sequence > reading(held).sequence),
        "the held reading left the history"
    );
    assert_eq!(refs(held), 1, "eviction dropped the hub's reference");
    assert_eq!(
        reading_release(held),
        0,
        "the title's release is the last one"
    );
    assert!(
        hub.slots()[1]
            .history
            .iter()
            .all(|r| r.refs.load(Ordering::Acquire) == 1)
    );
}

#[test]
fn readers_on_other_threads_never_see_a_freed_or_torn_reading() {
    let (hub, host) = fake();
    set_pad(&host, 0);
    hub.poll();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let mut reads = 0u32;
                while !stop.load(Ordering::Acquire) || reads < 100 {
                    assert!(hub.is_connected(1));
                    let r = current(hub, GAMEPAD_KIND, 1).unwrap();
                    let state = pad(r);
                    assert!((0.0..=1.0).contains(&state.left_x));
                    let expected = reading(r).sequence as f32 / 10000.0;
                    assert!(
                        (state.left_x - expected).abs() < 1e-6,
                        "a reading's value matches its sequence"
                    );
                    if let Ok(previous) = walk(hub, 0x30, r) {
                        assert!(reading(previous).sequence < reading(r).sequence);
                        release(previous);
                    }
                    release(r);
                    reads += 1;
                }
            });
        }
        // Several full turns of the history while the readers hold and
        // release readings: evictions race with their AddRef/Release.
        for i in 1..=(16 * HISTORY) {
            set_pad(&host, i);
            hub.poll();
        }
        stop.store(true, Ordering::Release);
    });
    let slots = hub.slots();
    assert_eq!(slots[1].history.len(), HISTORY);
    assert!(
        slots[1]
            .history
            .iter()
            .all(|r| r.refs.load(Ordering::Acquire) == 1)
    );
}

#[test]
fn rumble_from_the_title_is_sent_by_the_poll_and_only_the_latest_counts() {
    let (hub, host) = fake();
    set_pad(&host, 0);
    hub.poll();
    let device = &hub.devices[1] as *const Device as usize;
    std::thread::spawn(move || {
        for step in 0..=1000u16 {
            let level = f32::from(step) / 1000.0;
            set_rumble(device as *const Device, &[level, 1.0 - level, 0.0, 0.0]);
        }
    })
    .join()
    .unwrap();
    assert!(
        host.lock().unwrap().rumble.is_empty(),
        "the title thread wrote nothing"
    );
    hub.poll();
    hub.poll();
    assert_eq!(host.lock().unwrap().rumble, [(1, u16::MAX, 0)]);
}
