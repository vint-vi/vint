//! `SuspendX` / `ResumeX`: the suspend completes the queue's submitted work
//! through its own order, a submission while suspended is refused by name,
//! and resume accepts submissions again. Device-free.

use super::suspend::Suspension;
use super::*;
use crate::fence::{FenceTimeline, Submit};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

fn shape_of(error: &Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => other.name(),
    }
}

/// A timeline whose values complete only when the CPU waits for them: the
/// wait records the value it was asked for and then completes it, or fails.
struct WaitedTimeline {
    last: Mutex<u64>,
    completed: AtomicU64,
    waited: AtomicU64,
    fail_wait: AtomicBool,
}

impl WaitedTimeline {
    fn new() -> Arc<Self> {
        Arc::new(WaitedTimeline {
            last: Mutex::new(0),
            completed: AtomicU64::new(0),
            waited: AtomicU64::new(0),
            fail_wait: AtomicBool::new(false),
        })
    }
}

impl FenceTimeline for WaitedTimeline {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        let mut last = self.last.lock().unwrap();
        let value = *last + 1;
        *last = value;
        booked(value);
        Ok(value)
    }

    fn completed(&self) -> Result<u64> {
        Ok(self.completed.load(Ordering::SeqCst))
    }

    fn wait_for(&self, value: u64, timeout_ms: u32) -> Result<()> {
        assert_eq!(timeout_ms, SUSPEND_DRAIN_MS);
        self.waited.store(value, Ordering::SeqCst);
        if self.fail_wait.load(Ordering::SeqCst) {
            return Err(Error::WaitUnsatisfied { step: Step::FenceWait, value });
        }
        self.completed.fetch_max(value, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn suspend_drains_once_then_refuses_submissions_until_resume() {
    let suspension = Suspension::default();
    suspension.admit().unwrap();
    let drains = AtomicUsize::new(0);
    suspension
        .suspend(SUSPEND_FLAGS, || {
            drains.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    assert_eq!(drains.load(Ordering::SeqCst), 1);
    let error = suspension.admit().unwrap_err();
    assert_eq!(shape_of(&error), "submit-while-suspended");
    suspension.resume().unwrap();
    suspension.admit().unwrap();
}

#[test]
fn an_undocumented_flags_word_nested_suspend_or_lone_resume_is_refused() {
    let suspension = Suspension::default();
    let error = suspension.suspend(1, || panic!("no drain for refused flags")).unwrap_err();
    assert_eq!(shape_of(&error), "suspend-flags");
    suspension.admit().unwrap();

    let error = suspension.resume().unwrap_err();
    assert_eq!(shape_of(&error), "resume-not-suspended");

    suspension.suspend(SUSPEND_FLAGS, || Ok(())).unwrap();
    let error = suspension.suspend(SUSPEND_FLAGS, || panic!("no second drain")).unwrap_err();
    assert_eq!(shape_of(&error), "suspend-nested");
    for shape in ["suspend-flags", "suspend-nested", "resume-not-suspended", "submit-while-suspended"] {
        assert!(SUSPEND_REFUSALS.contains(&shape), "{shape}");
    }
}

#[test]
fn the_frame_host_drain_waits_past_every_submitted_value() {
    let timeline = WaitedTimeline::new();
    let host = FrameHost::adopt(timeline.clone());
    let order: &dyn FrameOrder = &host;
    let submitted = order.signal_next().unwrap();
    assert_eq!(timeline.completed().unwrap(), 0, "submitted is not completed");

    let suspension = Suspension::default();
    suspension.suspend(SUSPEND_FLAGS, || order.drain()).unwrap();
    let waited = timeline.waited.load(Ordering::SeqCst);
    assert!(waited > submitted, "the drain's own value follows the work");
    assert!(timeline.completed().unwrap() >= submitted, "the work completed");
}

#[test]
fn the_queue_order_drain_records_its_value_and_waits_for_it() {
    let timeline = WaitedTimeline::new();
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(timeline.clone())));
    let submitted = order.signal_next().unwrap();
    FrameOrder::drain(&order).unwrap();
    let waited = timeline.waited.load(Ordering::SeqCst);
    assert_eq!(waited, submitted + 1);
    assert_eq!(order.last_issued(), waited);
    assert_eq!(RetireClocks::completed(&order), waited);
}

#[test]
fn a_drain_whose_wait_fails_answers_the_wait_never_suspended_success() {
    let timeline = WaitedTimeline::new();
    timeline.fail_wait.store(true, Ordering::SeqCst);
    let host = FrameHost::adopt(timeline.clone());
    let suspension = Suspension::default();
    let error = suspension.suspend(SUSPEND_FLAGS, || FrameOrder::drain(&host)).unwrap_err();
    assert!(matches!(error, Error::WaitUnsatisfied { .. }), "{error}");
}

/// An order with no fence to wait on: the trait's default drain.
struct NoFence;

impl FrameOrder for NoFence {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        booked(1);
        Ok(1)
    }

    fn submitted(&self, _token: u64, _value: u64) -> Result<()> {
        Ok(())
    }

    fn presented(&self, _token: u64, _value: u64) -> Result<()> {
        Ok(())
    }
}

#[test]
fn an_order_without_a_fence_refuses_the_drain_by_name() {
    let error = NoFence.drain().unwrap_err();
    assert_eq!(shape_of(&error), "queue-drain-unported");
}
