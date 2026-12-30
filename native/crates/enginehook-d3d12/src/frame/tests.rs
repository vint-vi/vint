//! Device-free: the count of opened frames and the value checks.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

/// A timeline that hands out 1, 2, 3 and completes nothing.
struct Counting(AtomicU64);

impl FenceTimeline for Counting {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> crate::Result<u64> {
        let value = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        booked(value);
        Ok(value)
    }

    fn completed(&self) -> crate::Result<u64> {
        Ok(0)
    }

    fn wait_for(&self, _value: u64, _timeout_ms: u32) -> crate::Result<()> {
        Ok(())
    }
}

fn host() -> FrameHost {
    FrameHost::adopt(Arc::new(Counting(AtomicU64::new(0))))
}

#[test]
fn an_opened_token_is_one_more_frame() {
    let host = host();
    assert_eq!(host.frames(), 0);
    assert_eq!(host.token_opened(0x99), Ok(1));
    assert_eq!(host.token_opened(0x9a), Ok(2));
    assert_eq!(host.frames(), 2);
}

#[test]
fn a_zero_or_unset_token_opens_nothing() {
    let host = host();
    assert_eq!(host.token_opened(0), Err(FrameRefusal::Stale));
    assert_eq!(host.token_opened(u64::MAX), Err(FrameRefusal::Stale));
    assert_eq!(host.frames(), 0);
}

#[test]
fn the_values_are_the_timelines_own() {
    let host = host();
    let mut seen = 0;
    assert_eq!(host.submit(&Submit::Signal, &mut |value| seen = value).unwrap(), 1);
    assert_eq!(seen, 1);
    assert_eq!(host.signal_next().unwrap(), 2);
    // Any number of frames may be opened and submitted without a present:
    // the host keeps nothing per frame.
    for token in 1..=1000u64 {
        host.token_opened(token).unwrap();
        let value = host.signal_next().unwrap();
        host.submitted_token(token, value).unwrap();
    }
    assert_eq!(host.frames(), 1000);
}

#[test]
fn a_value_that_is_no_fence_value_proves_nothing() {
    let host = host();
    assert_eq!(host.submitted_token(0x99, 0), Err(FrameRefusal::Stale));
    assert_eq!(host.submitted_token(0x99, u64::MAX), Err(FrameRefusal::Stale));
    assert_eq!(host.submitted_token(0, 5), Err(FrameRefusal::Stale));
    assert_eq!(host.submitted_token(0x99, 5), Ok(()));
    assert_eq!(host.presented(0x99, 0), Err(FrameRefusal::PresentUnproven));
    assert_eq!(host.presented(0x99, u64::MAX), Err(FrameRefusal::PresentUnproven));
    assert_eq!(host.presented(0, 5), Err(FrameRefusal::Stale));
    assert_eq!(host.presented(0x99, 5), Ok(()));
    assert_eq!(FrameRefusal::Stale.name(), "frame-stale");
    assert_eq!(FrameRefusal::PresentUnproven.to_string(), "frame-present-unproven");
}
