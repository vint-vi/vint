// VINT, 2026-12-30. Exercise mixed physical pads, drift and live reconnects.
use super::*;

use LastUsed::{Keyboard, Pad, Unknown};

const MS: u64 = 1000;

/// A player with both devices, polled every 8 ms.
struct Table {
    devices: Devices,
    last: LastUsed,
    now: u64,
    hands: Hands,
    pad: Option<PadState>,
}

impl Table {
    fn new(last: LastUsed) -> Table {
        let mut table = Table {
            devices: Devices::default(),
            last,
            now: 10_000 * MS,
            hands: Hands { here: true, ..Default::default() },
            pad: Some(PadState::default()),
        };
        table.poll();
        table.wait(1000);
        table
    }

    fn poll(&mut self) -> LastUsed {
        self.now += 8 * MS;
        self.last = self.devices.step(self.last, &self.hands, &[self.pad, None, None, None], self.now);
        (self.hands.moved, self.hands.notched) = ((0, 0), false);
        self.last
    }

    fn wait(&mut self, ms: u64) -> LastUsed {
        for _ in 0..ms / 8 {
            self.poll();
        }
        self.last
    }

    fn key(&mut self, vk: u8, down: bool) -> LastUsed {
        let bit = 1 << (vk & 63);
        let word = &mut self.hands.down[usize::from(vk >> 6)];
        *word = if down { *word | bit } else { *word & !bit };
        self.poll()
    }

    fn mouse(&mut self, dx: i32, dy: i32) -> LastUsed {
        self.hands.moved = (dx, dy);
        self.poll()
    }

    fn pad(&mut self, pad: PadState) -> LastUsed {
        self.pad = Some(pad);
        self.poll()
    }
}

fn stick(x: f32, y: f32) -> PadState {
    PadState { left_x: x, left_y: y, ..Default::default() }
}

fn press(buttons: u32) -> PadState {
    PadState { buttons, ..Default::default() }
}

#[test]
fn a_pad_that_is_there_is_the_first_device() {
    assert_eq!(Table::new(Unknown).last, Pad);
    let mut none = Table { pad: None, last: Unknown, ..Table::new(Unknown) };
    assert_eq!(none.wait(50), Unknown);
    assert_eq!(none.key(b'W', true), Keyboard);
}

#[test]
fn a_press_changes_the_device_in_the_same_poll() {
    let mut t = Table::new(Pad);
    assert_eq!(t.key(b'W', true), Keyboard);
    t.key(b'W', false);
    t.wait(1000);
    assert_eq!(t.pad(press(A)), Pad);
    t.pad(press(0));
    t.wait(1000);
    assert_eq!(t.key(1, true), Keyboard, "a mouse button");
    t.key(1, false);
    t.wait(1000);
    assert_eq!(t.pad(PadState { right_trigger: 0.5, ..Default::default() }), Pad);
    t.pad(press(0));
    t.wait(1000);
    t.hands.notched = true;
    assert_eq!(t.poll(), Keyboard, "the mouse wheel");
    t.wait(1000);
    assert_eq!(t.pad(stick(0.0, 0.9)), Pad);
    t.pad(stick(0.0, 0.0));
    t.wait(1000);
    assert_eq!(t.mouse(40, 3), Keyboard);
}

#[test]
fn drift_jitter_and_a_finger_that_rests_change_nothing() {
    let mut t = Table::new(Keyboard);
    for i in 0..200 {
        let shake = if i % 2 == 0 { 0.02 } else { -0.02 };
        assert_eq!(t.pad(stick(0.2 + shake, -0.1)), Keyboard);
        assert_eq!(t.pad(PadState { left_trigger: 0.1 + shake, ..stick(0.2, 0.0) }), Keyboard);
    }
    let mut t = Table::new(Pad);
    for i in 0..200 {
        assert_eq!(t.mouse(if i % 2 == 0 { 8 } else { -8 }, 2 - i % 5), Pad);
    }
    for _ in 0..50 {
        assert_eq!(t.mouse(6, 0), t.wait(160), "a table that shakes");
        assert_eq!(t.last, Pad);
    }
}

#[test]
fn a_device_plugged_in_with_something_held_is_not_used() {
    let mut t = Table::new(Keyboard);
    t.pad = None;
    t.poll();
    assert_eq!(t.pad(PadState { buttons: A, ..stick(1.0, 0.0) }), Keyboard);
    assert_eq!(t.wait(2000), Keyboard);
    assert_eq!(t.pad(PadState { buttons: A | B, ..stick(1.0, 0.0) }), Pad);
}

#[test]
fn keys_typed_in_another_window_are_not_the_titles() {
    let mut t = Table::new(Pad);
    t.hands.here = false;
    assert_eq!((t.key(b'W', true), t.mouse(500, 0)), (Pad, Pad));
    t.hands.here = true;
    assert_eq!(t.wait(1000), Pad, "still held as the window comes back");
    t.key(b'W', false);
    assert_eq!(t.key(b'W', true), Keyboard);
}

#[test]
fn a_movement_does_not_take_over_from_a_device_in_use() {
    let mut t = Table::new(Pad);
    t.pad(stick(0.0, 1.0));
    for _ in 0..200 {
        assert_eq!(t.mouse(50, 0), Pad, "the stick is held");
    }
    t.pad(stick(0.0, 0.0));
    let changed = (0..100).position(|_| t.mouse(50, 0) == Keyboard).unwrap();
    assert!((45..60).contains(&changed), "{changed} polls after it is let go");
}

#[test]
fn both_in_use_change_the_pictures_seldom_and_the_last_press_stays() {
    let mut t = Table::new(Pad);
    let (mut changes, mut before) = (0, t.last);
    for i in 0..250 {
        t.key(b'W', i % 2 == 0);
        t.pad(press(if i % 2 == 0 { 0 } else { A }));
        changes += u32::from(t.last != before);
        before = t.last;
    }
    // Four seconds, at least 0.4 s for each.
    assert!((1..=10).contains(&changes), "{changes}");
    let mut t = Table::new(Pad);
    assert_eq!(t.key(b'W', true), Keyboard);
    t.key(b'W', false);
    assert_eq!(t.pad(press(A)), Keyboard, "too soon");
    t.pad(press(0));
    assert_eq!(t.wait(450), Pad, "but it was the last press");
}

#[test]
fn prompts_follow_the_active_controller_slot_through_drift_and_reconnect() {
    let mut devices = Devices::default();
    let mut poll = |ms, first, second| {
        devices.step(Pad, &Hands::default(), &[first, second, None, None], ms * MS);
        devices.active_slot
    };
    let idle = Some(press(0));
    let held = Some(press(A));
    let drift = Some(stick(0.02, 0.03));
    assert_eq!(poll(0, idle, idle), Some(0));
    assert_eq!(poll(10, idle, held), Some(1));
    assert_eq!(poll(30, drift, idle), Some(1));
    assert_eq!(poll(100, held, idle), Some(1));
    assert_eq!(poll(410, held, idle), Some(0));
    assert_eq!(poll(420, None, idle), Some(1));
    assert_eq!(poll(430, held, idle), Some(1), "connecting is not a press");
    assert_eq!(poll(440, None, None), None);
    assert_eq!(poll(450, idle, None), Some(0));
}
