//! Who an upload is for, on the software adapter: the point an engine queue waits for,
//! and that nothing is sent for nobody.

use super::tests::{bound_uploader, ring_test_device, wait_fence};
use super::upload::{Class, Uploader};

fn uploader() -> Uploader {
    bound_uploader(&ring_test_device())
}

fn record(up: &Uploader, class: Class) -> u64 {
    up.record(up.lease(class).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap()
}

#[test]
fn a_streamed_copy_neither_moves_the_engines_wait_nor_is_sent_for_it() {
    let up = uploader();
    let born = up.signalled();
    let copy = record(&up, Class::Streamed);
    assert_eq!(up.timeline().visible().map(|v| v.copy), Ok(0), "no engine queue has anything to wait for");
    assert_eq!((up.signalled(), up.in_flight()), (born, 0), "and nothing was sent");
    assert_eq!(up.open_value(), copy);
    // Whoever asks for its proof sends it.
    up.wait_executed(copy, 5_000).unwrap();
    assert!(up.executed(copy) >= copy);
    assert_eq!(up.timeline().visible().map(|v| v.copy), Ok(0));
}

#[test]
fn a_visible_copy_is_the_engines_wait_and_takes_everything_recorded_with_it() {
    let up = uploader();
    let streamed = record(&up, Class::Streamed);
    let visible = record(&up, Class::Visible);
    assert_eq!(up.timeline().visible().map(|v| v.copy), Ok(visible));
    assert!(up.signalled() >= visible.max(streamed));
    assert_eq!(up.in_flight(), 1, "one submit");
    // A later streamed copy, sent by its reader, leaves the engine's wait
    // where it was: the queue has it already.
    let later = record(&up, Class::Streamed);
    wait_fence(&up, later);
    assert_eq!(up.timeline().visible().map(|v| v.copy), Ok(visible));
}

#[test]
fn content_written_in_place_has_a_completed_value_before_any_record() {
    let up = uploader();
    let marker = up.marker();
    assert_ne!(marker, 0, "a value the book can keep");
    assert!(up.reached(marker));
    assert_eq!(up.in_flight(), 0, "nothing was submitted for it");
    let first = record(&up, Class::Visible);
    assert!(first > marker);
}

/// Every record that returned before the engine asks is covered by the answer.
#[test]
fn the_engines_wait_covers_every_visible_record_that_returned() {
    let up = uploader();
    let (up, seen) = (&up, &std::sync::atomic::AtomicU64::new(0));
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || {
                for turn in 0..200 {
                    let class = if (thread + turn) % 3 == 0 { Class::Visible } else { Class::Streamed };
                    let value = record(up, class);
                    if class == Class::Visible {
                        seen.fetch_max(value, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            });
        }
        scope.spawn(move || {
            for _ in 0..200 {
                let returned = seen.load(std::sync::atomic::Ordering::SeqCst);
                let target = up.timeline().visible().unwrap().copy;
                assert!(target >= returned, "{target} < {returned}");
                assert!(up.signalled() >= target, "the answer is in the queue");
            }
        });
    });
}
