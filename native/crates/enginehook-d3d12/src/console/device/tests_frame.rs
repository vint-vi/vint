//! The console device's frame-event and pacing slot tests.

use super::*;
use super::tests::*;

#[test]
fn the_frame_event_shapes_are_the_documented_ones() {
    // Event 2 is the display flip; event 0 is the origin, whose host pacing is
    // a no-op; any other id is unmapped.
    assert!(schedule_shape(2, 0, 0, 0).is_ok());
    assert!(schedule_shape(0, 0, 0, 0).is_ok());
    assert!(schedule_shape(0, 16667, 0, 0).is_ok(), "the computed pacing value");
    assert_eq!(shape_of(&schedule_shape(2, 1, 0, 0).unwrap_err()), "frame-event-args");
    assert_eq!(shape_of(&schedule_shape(3, 0, 0, 0).unwrap_err()), "frame-event-kind");

    assert!(wait_shape(0, 0, 0, 2, 0).is_ok());
    assert!(wait_shape(0, u32::MAX, 0, 0, 0).is_ok());
    assert_eq!(
        shape_of(&wait_shape(0, 0, 0, 2, 0x1234).unwrap_err()),
        "frame-event-origin-token"
    );
    // The back-buffer reuse wait: event 2, INFINITE, flags 0, a history token.
    assert!(wait_shape(2, u32::MAX, 0, 0, 0x1234).is_ok());
    assert_eq!(shape_of(&wait_shape(2, u32::MAX, 0, 0, 0).unwrap_err()), "frame-event-token");
    assert_eq!(shape_of(&wait_shape(2, 1, 0, 0, 0x1234).unwrap_err()), "frame-event-timeout");
    assert_eq!(shape_of(&wait_shape(0, 5, 0, 2, 0).unwrap_err()), "frame-event-timeout");
    assert_eq!(shape_of(&wait_shape(2, u32::MAX, 0, 1, 0x1234).unwrap_err()), "frame-event-flags");
    assert_eq!(shape_of(&wait_shape(2, u32::MAX, 1, 0, 0x1234).unwrap_err()), "frame-event-args");
    assert_eq!(shape_of(&wait_shape(3, u32::MAX, 0, 0, 0x1234).unwrap_err()), "frame-event-kind");

    assert!(statistics_shape(0x1234, 0x11100).is_ok());
    assert_eq!(shape_of(&statistics_shape(0, 0x11100).unwrap_err()), "frame-statistics-args");
    assert_eq!(shape_of(&statistics_shape(0x1234, 0).unwrap_err()), "frame-statistics-args");
}

/// The test binary's frame clock: records the tokens opened, refuses none.
struct OpenedTokens(std::sync::Mutex<Vec<(u32, u64)>>);

impl FrameClock for OpenedTokens {
    fn token_opened(&self, depth: u32, token: u64) -> std::result::Result<(), &'static str> {
        self.0.lock().unwrap().push((depth, token));
        Ok(())
    }
}

static OPENED: std::sync::OnceLock<Arc<OpenedTokens>> = std::sync::OnceLock::new();

/// Installs the test clock once per test binary and answers it.
fn test_clock() -> &'static Arc<OpenedTokens> {
    OPENED.get_or_init(|| {
        let clock = Arc::new(OpenedTokens(std::sync::Mutex::new(Vec::new())));
        install_frame_clock(clock.clone()).expect("the only clock of the test binary");
        clock
    })
}

#[test]
fn the_token_read_opens_the_frame_on_the_clock_before_answering() {
    let clock = test_clock();
    let mut token = 0u64;
    assert_eq!(wait_frame_body(0, 0, 0, 2, &mut token), object::S_OK);
    assert!(
        clock.0.lock().unwrap().contains(&(FRAME_HISTORY, token)),
        "the answered token was opened at the engine history depth"
    );
    assert_eq!(FRAME_HISTORY, 16);
}

#[test]
fn the_token_read_produces_a_fresh_nonzero_token_without_blocking() {
    test_clock();
    let mut first = 0u64;
    assert_eq!(wait_frame_body(0, 0, 0, 2, &mut first), object::S_OK);
    let mut second = 0u64;
    assert_eq!(wait_frame_body(0, 0, 0, 2, &mut second), object::S_OK);
    assert_ne!(first, 0);
    assert_ne!(second, 0);
    assert_ne!(first, second, "every frame gets its own token");
    // A null token pointer is named.
    let text = stopped(|| {
        wait_frame_body(0, 0, 0, 2, std::ptr::null_mut());
    });
    assert!(text.contains("frame-event-token"), "got {text}");
}

#[test]
fn the_display_wait_without_a_present_lane_is_named() {
    // The d3d12 test binary never registers a lane.
    if crate::present::lane::installed().is_some() {
        return;
    }
    let text = stopped(|| {
        let mut token = 0x77u64;
        wait_frame_body(2, u32::MAX, 0, 0, &mut token);
    });
    assert!(text.contains("present-lane-missing"), "got {text}");
}

#[test]
fn the_pacing_slots_are_no_ops_answered_s_ok() {
    assert!(frame_interval_shape(0, 16667, 3, 0).is_ok());
    assert_eq!(frame_interval(std::ptr::null(), 0, 16667, 3, 0), object::S_OK);
    assert_eq!(schedule_frame_event(std::ptr::null(), 2, 0, 0, 0), object::S_OK);
    assert_eq!(schedule_frame_event(std::ptr::null(), 0, 8333, 0, 0), object::S_OK);
    assert_eq!(
        shape_of(&frame_interval_shape(1, 16667, 3, 0).unwrap_err()),
        "frame-interval-output"
    );
    assert_eq!(
        shape_of(&frame_interval_shape(0, 16667, 3, 1).unwrap_err()),
        "frame-interval-flags"
    );
    assert_eq!(
        shape_of(&frame_interval_shape(0, 0, 3, 0).unwrap_err()),
        "frame-interval-period"
    );
    assert_eq!(
        shape_of(&frame_interval_shape(0, 16667, 1, 0).unwrap_err()),
        "frame-interval-period"
    );
}

struct CountingBoundary(std::sync::atomic::AtomicU64);

static BOUNDARY_FRAMES: CountingBoundary = CountingBoundary(std::sync::atomic::AtomicU64::new(0));

struct SharedBoundary;

impl FrameBoundary for SharedBoundary {
    fn frame_presented(&self) {
        BOUNDARY_FRAMES.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn the_frame_boundary_runs_once_per_present_and_never_for_a_wait() {
    use std::sync::atomic::Ordering::SeqCst;

    let first = install_frame_boundary(Arc::new(SharedBoundary));
    if first.is_ok() {
        assert_eq!(
            install_frame_boundary(Arc::new(SharedBoundary)),
            Err("frame-boundary-second")
        );
    } else {
        assert_eq!(first, Err("frame-boundary-second"));
        return;
    }
    let before = BOUNDARY_FRAMES.0.load(SeqCst);
    frame_presented();
    assert_eq!(BOUNDARY_FRAMES.0.load(SeqCst), before + 1, "one present, one boundary");
    test_clock();
    let mut produced = 0u64;
    assert_eq!(wait_frame_body(0, 0, 0, 2, &mut produced), object::S_OK);
    assert_eq!(BOUNDARY_FRAMES.0.load(SeqCst), before + 1, "the token read is not a boundary");
}
