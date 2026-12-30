//! One finger on a PlayStation pad's touchpad: where it is in a report, and
//! how far it went since somebody last asked.
//!
//! The pad's reader adds up the finger's way; whoever wants it takes the sum.
//! Nothing is asked of the pad and nothing is written to it. The report
//! bytes are those Linux's `hid-playstation.c` reads
//! (`dualsense_parse_report`, `dualshock4_parse_report`); facts only.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use super::Sony;

/// The touchpad's width in its own counts, both pads; and the height the
/// sums are kept in (a DualSense's; a DualShock 4 has 942).
const WIDE: i32 = 1920;
const HIGH: i32 = 1080;
/// The sums are in sixteenths of a count, so that the other pad's height
/// loses nothing.
const FINE: i32 = 16;

static MOVED: AtomicBool = AtomicBool::new(false);
static DX: AtomicI32 = AtomicI32::new(0);
static DY: AtomicI32 = AtomicI32::new(0);

/// A finger on the pad: which touch it is (a new touch has a new number)
/// and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Finger {
    touch: u8,
    x: i32,
    y: i32,
}

/// The first finger in a full input report: `Some(None)` when it is off the
/// pad, `None` when the report says nothing about it (the short Bluetooth
/// report, a DualShock 4 report without touch news).
pub(super) fn finger(pad: Sony, report: &[u8], bluetooth: bool) -> Option<Option<Finger>> {
    let (at, high) = match (pad, report.first()?, bluetooth) {
        (Sony::DualSense, 0x01, false) => (33, HIGH),
        (Sony::DualSense, 0x31, true) => (34, HIGH),
        (Sony::DualShock4, 0x01, false) => (35, 942),
        (Sony::DualShock4, 0x11, _) => (37, 942),
        _ => return None,
    };
    let point = report.get(at..at + 4)?;
    // A DualShock 4 counts its touch news two bytes before the first.
    if pad == Sony::DualShock4 && report[at - 2] == 0 {
        return None;
    }
    if point[0] & 0x80 != 0 {
        return Some(None);
    }
    let x = i32::from(point[2] & 0x0F) << 8 | i32::from(point[1]);
    let y = i32::from(point[3]) << 4 | i32::from(point[2] >> 4);
    Some(Some(Finger { touch: point[0] & 0x7F, x: x * FINE, y: y * FINE * HIGH / high }))
}

/// How far the finger went since the report before, for the pad's reader to
/// keep between reports. A finger put down, also right after another was
/// lifted, moves nothing.
#[derive(Default)]
pub(super) struct Trail(Option<Finger>);

impl Trail {
    pub(super) fn step(&mut self, now: Option<Finger>) -> (i32, i32) {
        let before = std::mem::replace(&mut self.0, now);
        match (before, now) {
            (Some(a), Some(b)) if a.touch == b.touch => (b.x - a.x, b.y - a.y),
            _ => (0, 0),
        }
    }
}

/// The reader's step, added to what the poll has not taken yet.
pub(super) fn went((dx, dy): (i32, i32)) {
    if dx != 0 || dy != 0 {
        DX.fetch_add(dx, Ordering::Relaxed);
        DY.fetch_add(dy, Ordering::Relaxed);
        MOVED.store(true, Ordering::Release);
    }
}

/// How far the fingers went since the last call, as shares of the pad's
/// width and height. One atomic load when no finger moved.
pub fn take() -> Option<(f32, f32)> {
    if !MOVED.swap(false, Ordering::AcqRel) {
        return None;
    }
    let share = |sum: &AtomicI32, whole: i32| sum.swap(0, Ordering::Relaxed) as f32 / (whole * FINE) as f32;
    Some((share(&DX, WIDE), share(&DY, HIGH)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u8, at: usize, point: [u8; 4]) -> Vec<u8> {
        let mut report = vec![0; 78];
        report[0] = id;
        report[at..at + 4].copy_from_slice(&point);
        report
    }

    /// Touch 5 at x 0x123, y 0x456.
    const POINT: [u8; 4] = [0x05, 0x23, 0x61, 0x45];

    #[test]
    fn a_finger_is_read_where_each_pad_and_link_puts_it() {
        let at = |x, y| Some(Some(Finger { touch: 5, x, y }));
        assert_eq!(finger(Sony::DualSense, &report(0x01, 33, POINT), false), at(0x123 * 16, 0x456 * 16));
        assert_eq!(finger(Sony::DualSense, &report(0x31, 34, POINT), true), at(0x123 * 16, 0x456 * 16));
        // Lifted: bit 7.
        assert_eq!(finger(Sony::DualSense, &report(0x01, 33, [0x85, 0x23, 0x61, 0x45]), false), Some(None));
        // The short Bluetooth report and a cut one say nothing.
        assert_eq!(finger(Sony::DualSense, &report(0x01, 33, POINT), true), None);
        assert_eq!(finger(Sony::DualSense, &report(0x01, 33, POINT)[..36], false), None);

        // A DualShock 4: its lower pad is stretched to the same height.
        let mut usb = report(0x01, 35, [0x05, 0x23, 0xE1, 0x3A]);
        assert_eq!(finger(Sony::DualShock4, &usb, false), None, "no touch news counted");
        usb[33] = 1;
        assert_eq!(finger(Sony::DualShock4, &usb, false), at(0x123 * 16, 942 * 16 * 1080 / 942));
        let mut far = report(0x11, 37, [0x05, 0x23, 0xE1, 0x3A]);
        far[35] = 1;
        assert_eq!(finger(Sony::DualShock4, &far, true), at(0x123 * 16, 942 * 16 * 1080 / 942));
    }

    #[test]
    fn only_a_finger_that_stays_down_moves_and_a_new_touch_does_not_jump() {
        let finger = |touch, x, y| Some(Finger { touch, x, y });
        let mut trail = Trail::default();
        assert_eq!(trail.step(finger(1, 100, 100)), (0, 0), "put down");
        assert_eq!(trail.step(finger(1, 130, 90)), (30, -10));
        assert_eq!(trail.step(None), (0, 0), "lifted");
        assert_eq!(trail.step(finger(2, 900, 900)), (0, 0), "put down elsewhere");
        assert_eq!(trail.step(finger(3, 100, 100)), (0, 0), "another touch without a lift between");
        assert_eq!(trail.step(finger(3, 101, 100)), (1, 0));
    }

    /// The one test that uses the sums: they are the process's.
    #[test]
    fn the_poll_takes_the_whole_way_once_as_shares_of_the_pad() {
        assert_eq!(take(), None);
        went((0, 0));
        assert_eq!(take(), None, "a finger that rests is no news");
        went((960 * 16, 0));
        went((0, -270 * 16));
        assert_eq!(take(), Some((0.5, -0.25)));
        assert_eq!(take(), None);
    }
}
