// VINT, 2026-12-30. Track the physical pad used for automatic button pictures.
//! Which device the player used last: the button pictures, the arrow in the
//! menus and the map's cursor follow it. Pads, keyboard and mouse all work at
//! any time whatever it says.

use std::sync::atomic::AtomicU8;

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum LastUsed {
    /// Nothing was touched and no pad is connected yet.
    Unknown,
    Pad,
    Keyboard,
}

/// So long a device must rest before a mere movement of the other one counts,
/// and so long the choice stays at least.
const SETTLE_US: u64 = 400_000;
/// The mouse moved on purpose: so many counts one way, with no longer rest.
const MOUSE_USED: f32 = 30.0;
const MOUSE_REST_US: u64 = 100_000;
/// A worn stick rests within this, and jitters less than [`STICK_MOVED`].
const STICK_REST: f32 = 0.35;
const STICK_MOVED: f32 = 0.15;
const TRIGGER_PRESSED: f32 = 0.3;
const TRIGGER_FREE: f32 = 0.15;

static LAST: AtomicU8 = AtomicU8::new(LastUsed::Unknown as u8);
static SONY: AtomicBool = AtomicBool::new(false);

/// Called for every live icon on every frame. Device discovery belongs in
/// the existing controller poll, never in the title's class lookup.
pub fn playstation_pad_active() -> bool {
    SONY.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub(super) fn note_pad_family(sony: bool) {
    SONY.store(sony, Ordering::Relaxed);
}
static MOUSE_DX: AtomicI32 = AtomicI32::new(0);
static MOUSE_DY: AtomicI32 = AtomicI32::new(0);
static MOUSE_NOTCHED: AtomicBool = AtomicBool::new(false);
static MOUSE_MOVED_US: AtomicU64 = AtomicU64::new(0);

/// When the mouse last turned the camera (0: never), on [`monotonic_us`]'s
/// clock.
pub fn mouse_moved_us() -> u64 {
    MOUSE_MOVED_US.load(Ordering::Relaxed)
}

/// The mouse moved by so many counts or pixels.
pub(super) fn note_mouse_motion(dx: i32, dy: i32, turns_camera: bool) {
    if dx != 0 || dy != 0 {
        MOUSE_DX.fetch_add(dx, Ordering::Relaxed);
        MOUSE_DY.fetch_add(dy, Ordering::Relaxed);
        if turns_camera {
            MOUSE_MOVED_US.store(now(), Ordering::Relaxed);
        }
    }
}

/// The mouse wheel turned.
pub(super) fn note_mouse_notch() {
    MOUSE_NOTCHED.store(true, Ordering::Relaxed);
}

/// What the mouse did since the last call: its way, and whether its wheel
/// turned.
pub(super) fn take_mouse() -> ((i32, i32), bool) {
    let way = (MOUSE_DX.swap(0, Ordering::Relaxed), MOUSE_DY.swap(0, Ordering::Relaxed));
    (way, MOUSE_NOTCHED.swap(false, Ordering::Relaxed))
}

/// The keyboard and mouse of one poll.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Hands {
    /// The keys and mouse buttons down, a bit by virtual key.
    pub(super) down: [u64; 4],
    pub(super) moved: (i32, i32),
    pub(super) notched: bool,
    /// The title has the keyboard. What is down without it is no press.
    pub(super) here: bool,
}

/// How a pad was used in one poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Use {
    pressed: bool,
    moved: bool,
    /// Something is held: the device is in the player's hands.
    held: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct PadWatch {
    there: bool,
    buttons: u32,
    triggers: [bool; 2],
    /// Where each stick was when it last counted as moved, or at rest.
    sticks: [(f32, f32); 2],
}

impl PadWatch {
    fn step(&mut self, pad: Option<PadState>) -> Use {
        let Some(pad) = pad else {
            *self = PadWatch::default();
            return Use::default();
        };
        let mut new = PadWatch { there: true, buttons: pad.buttons, ..*self };
        let mut does = Use { pressed: pad.buttons & !self.buttons != 0, held: pad.buttons != 0, moved: false };
        for (pressed, value) in new.triggers.iter_mut().zip([pad.left_trigger, pad.right_trigger]) {
            let was = *pressed;
            *pressed = value > if was { TRIGGER_FREE } else { TRIGGER_PRESSED };
            does.pressed |= *pressed && !was;
            does.held |= *pressed;
        }
        for (counted, at) in new.sticks.iter_mut().zip([(pad.left_x, pad.left_y), (pad.right_x, pad.right_y)]) {
            if at.0.hypot(at.1) <= STICK_REST {
                *counted = at;
                continue;
            }
            does.held = true;
            if (at.0 - counted.0).hypot(at.1 - counted.1) > STICK_MOVED {
                *counted = at;
                does.moved = true;
            }
        }
        let known = self.there;
        *self = new;
        // What a pad already does as it is plugged in is no new use of it.
        if known { does } else { Use { held: does.held, ..Use::default() } }
    }
}

/// Which device the player uses (pure). A press counts at once. A movement
/// counts when the device in use rests, so a hand that leans on the other one
/// changes nothing. After a change the choice stays for [`SETTLE_US`], then
/// it is that of the last press: no flicker with both in use.
#[derive(Debug, Default)]
pub(super) struct Devices {
    down: [u64; 4],
    pads: [PadWatch; PADS],
    pub(super) active_slot: Option<usize>,
    wanted_slot: Option<usize>,
    slot_changed_at: Option<u64>,
    /// The way of the mouse since it last rested, and when it last moved.
    way: (f32, f32),
    way_at: u64,
    keyboard_at: Option<u64>,
    pad_at: Option<u64>,
    changed_at: Option<u64>,
    /// The device to show, when the one shown may change.
    wanted: Option<LastUsed>,
}

impl Devices {
    fn hands(&mut self, hands: &Hands, now: u64) -> Use {
        let new = hands.down.iter().zip(self.down).any(|(now, before)| now & !before != 0);
        self.down = hands.down;
        if !hands.here {
            self.way = (0.0, 0.0);
            return Use::default();
        }
        let mut moved = false;
        if hands.moved != (0, 0) {
            if now.saturating_sub(self.way_at) > MOUSE_REST_US {
                self.way = (0.0, 0.0);
            }
            self.way_at = now;
            self.way = (self.way.0 + hands.moved.0 as f32, self.way.1 + hands.moved.1 as f32);
            moved = self.way.0.hypot(self.way.1) >= MOUSE_USED;
            if moved {
                self.way = (0.0, 0.0);
            }
        }
        Use { pressed: new || hands.notched, moved, held: hands.down != [0; 4] }
    }

    /// The device to show after a poll at `now`, in microseconds.
    pub(super) fn step(&mut self, last: LastUsed, hands: &Hands, pads: &[Option<PadState>; PADS], now: u64) -> LastUsed {
        let hand = self.hands(hands, now);
        let mut pad = Use::default();
        for (slot, (watch, sample)) in self.pads.iter_mut().zip(pads).enumerate() {
            let action = watch.step(*sample);
            if action.pressed || action.moved && !pad.pressed {
                self.wanted_slot = Some(slot);
            }
            pad.pressed |= action.pressed;
            pad.moved |= action.moved;
            pad.held |= action.held;
        }
        // Never keep showing a disconnected controller. A held button or
        // resting stick on another slot must not steal the prompt back.
        if self.active_slot.is_none_or(|slot| pads[slot].is_none()) {
            self.active_slot = pads.iter().position(Option::is_some);
            self.slot_changed_at = None;
        }
        if let Some(slot) = self.wanted_slot {
            if pads[slot].is_none() || Some(slot) == self.active_slot {
                self.wanted_slot = None;
            } else if self.slot_changed_at.is_none_or(|at| now.saturating_sub(at) >= SETTLE_US) {
                self.active_slot = Some(slot);
                self.slot_changed_at = Some(now);
                self.wanted_slot = None;
            }
        }
        let rests = |at: Option<u64>, does: Use| {
            !does.held && !does.pressed && !does.moved && at.is_none_or(|at| now.saturating_sub(at) >= SETTLE_US)
        };
        let (keyboard_rests, pad_rests) = (rests(self.keyboard_at, hand), rests(self.pad_at, pad));
        for (at, does) in [(&mut self.keyboard_at, hand), (&mut self.pad_at, pad)] {
            if does != Use::default() {
                *at = Some(now);
            }
        }
        if hand.pressed || hand.moved && pad_rests {
            self.wanted = Some(LastUsed::Keyboard);
        } else if pad.pressed || pad.moved && keyboard_rests {
            self.wanted = Some(LastUsed::Pad);
        }
        let settled = self.changed_at.is_none_or(|at| now.saturating_sub(at) >= SETTLE_US);
        match self.wanted {
            Some(wanted) if wanted == last => {
                self.wanted = None;
                last
            }
            Some(wanted) if settled => {
                (self.wanted, self.changed_at) = (None, Some(now));
                wanted
            }
            None if last == LastUsed::Unknown && pads.iter().any(Option::is_some) => LastUsed::Pad,
            _ => last,
        }
    }
}

/// Takes a poll's answer; `true` when the device changed.
pub(super) fn note_used(next: LastUsed) -> bool {
    LAST.swap(next as u8, Ordering::Relaxed) != next as u8
}

pub(super) fn last_used() -> LastUsed {
    match LAST.load(Ordering::Relaxed) {
        1 => LastUsed::Pad,
        2 => LastUsed::Keyboard,
        _ => LastUsed::Unknown,
    }
}

/// The player plays with keyboard and mouse: a pad was not the last used.
pub fn keyboard_last() -> bool {
    typed_keys() && last_used() != LastUsed::Pad
}

/// The menus are played with a pad: no arrow over them.
pub fn pad_has_menus() -> bool {
    last_used() == LastUsed::Pad
}

/// The mouse button that also brought the window to the front: it must press
/// nothing in the title.
pub(super) struct FrontClick(AtomicBool);

pub(super) static FRONT_CLICK: FrontClick = FrontClick(AtomicBool::new(false));

const WM_MOUSEACTIVATE: u32 = 0x0021;
const WM_KILLFOCUS: u32 = 0x0008;
const HTCLIENT: isize = 1;

impl FrontClick {
    /// Reads every window message; `true` for the button's own.
    pub(super) fn sees(&self, message: u32, lparam: isize) -> bool {
        match message {
            // A click on the frame goes to the frame: the next one counts.
            WM_MOUSEACTIVATE => self.0.store(lparam & 0xFFFF == HTCLIENT, Ordering::Relaxed),
            WM_KILLFOCUS => self.0.store(false, Ordering::Relaxed),
            // Left, right, middle and side buttons going down.
            0x0201 | 0x0204 | 0x0207 | 0x020B => return self.0.swap(false, Ordering::Relaxed),
            _ => {}
        }
        false
    }

    #[cfg(test)]
    pub(super) const fn new() -> Self {
        FrontClick(AtomicBool::new(false))
    }
}

/// [`FrontClick::sees`] for the title's window.
pub fn brought_to_front(message: u32, lparam: isize) -> bool {
    FRONT_CLICK.sees(message, lparam)
}
