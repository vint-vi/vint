// VINT, 2026-12-30. Use the standard HUD and settings shortcuts on native pads.
//! The pads while the F10 menu is open: they steer the menu, and the title
//! sees them at rest. What is held as the menu closes stays hidden until it
//! is let go, so the press that closes it does nothing in the title.

use enginehook_settings::hub;
use enginehook_settings::input::{Pad, PadShortcuts};

use super::*;

/// How far a stick or a trigger must go to count as a press.
const PUSHED: f32 = 0.5;

/// Per pad, what must be let go before the title sees it again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MenuPads {
    held: [Held; PADS],
    shortcuts: [Shortcut; PADS],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shortcut {
    down: u32,
    muted: u32,
}

impl Shortcut {
    fn sample(&mut self, buttons: &mut u32, pressed: &mut PadShortcuts) {
        const COUNTER: u32 = VIEW | Y;
        const SETTINGS: u32 = VIEW | MENU;
        const BUMPERS: u32 = VIEW | LEFT_SHOULDER | RIGHT_SHOULDER;
        let down = *buttons & (COUNTER | SETTINGS | BUMPERS);
        let new = down & !self.down;
        self.down = down;
        self.muted &= down;
        // Menu has priority over Y. Releasing Menu while still holding View
        // and Y must not turn the same gesture into a second action.
        let chord = if down & SETTINGS == SETTINGS {
            SETTINGS
        } else if down & COUNTER == COUNTER {
            COUNTER
        } else if down & BUMPERS == BUMPERS {
            BUMPERS
        } else {
            0
        };
        if new & chord != 0 {
            self.muted |= chord;
            if chord == COUNTER {
                pressed.counter = true;
            } else {
                pressed.menu = true;
            }
        }
        *buttons &= !self.muted;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Held {
    buttons: u32,
    left_trigger: bool,
    right_trigger: bool,
}

impl MenuPads {
    fn shortcuts(&mut self, pads: &mut [Option<PadState>; PADS]) -> PadShortcuts {
        let mut pressed = PadShortcuts::default();
        for (shortcut, pad) in self.shortcuts.iter_mut().zip(pads) {
            match pad {
                Some(pad) => shortcut.sample(&mut pad.buttons, &mut pressed),
                None => *shortcut = Shortcut::default(),
            }
        }
        pressed
    }

    /// A toggle owns the closing poll too. Give the ordinary pad reader
    /// every poll so it can mute held navigation when the menu next opens.
    /// `held`: the title gets no input while pipelines are prepared
    /// ([`enginehook_contract::menu_hold`]).
    pub(super) fn step(&mut self, pads: &mut [Option<PadState>; PADS], held: bool) -> bool {
        let pressed = self.shortcuts(pads);
        hub::pad_shortcuts(pressed);
        let menu = hub::pad(|| read(pads), now() / 1000) || pressed.menu;
        let taken = menu || held;
        if taken {
            self.hide(pads);
            #[cfg(windows)]
            if menu && (pressed.menu || !hub::menu_open()) {
                notify_window_cursor(GAME_HWND.load(Ordering::Relaxed) as _);
            }
        } else if self.held != [Held::default(); PADS] {
            self.let_go(pads);
        }
        taken
    }

    /// The menu is open.
    fn hide(&mut self, pads: &mut [Option<PadState>; PADS]) {
        for (held, pad) in self.held.iter_mut().zip(pads) {
            let Some(pad) = pad else {
                *held = Held::default();
                continue;
            };
            *held = Held {
                buttons: pad.buttons,
                left_trigger: pad.left_trigger > 0.0,
                right_trigger: pad.right_trigger > 0.0,
            };
            *pad = PadState::default();
        }
    }

    /// The menu is closed again.
    fn let_go(&mut self, pads: &mut [Option<PadState>; PADS]) {
        for (held, pad) in self.held.iter_mut().zip(pads) {
            let Some(pad) = pad else {
                *held = Held::default();
                continue;
            };
            held.buttons &= pad.buttons;
            held.left_trigger &= pad.left_trigger > 0.0;
            held.right_trigger &= pad.right_trigger > 0.0;
            pad.buttons &= !held.buttons;
            if held.left_trigger {
                pad.left_trigger = 0.0;
            }
            if held.right_trigger {
                pad.right_trigger = 0.0;
            }
        }
    }
}

/// What the menu reads of all pads together.
fn read(pads: &[Option<PadState>; PADS]) -> Pad {
    pads.iter().flatten().fold(Pad::default(), |all, pad| {
        let on = |button: u32| pad.buttons & button != 0;
        Pad {
            up: all.up || on(UP) || pad.left_y > PUSHED,
            down: all.down || on(DOWN) || pad.left_y < -PUSHED,
            left: all.left || on(LEFT) || pad.left_x < -PUSHED,
            right: all.right || on(RIGHT) || pad.left_x > PUSHED,
            accept: all.accept || on(A),
            back: all.back || on(B),
            reset: all.reset || on(X),
            previous_tab: all.previous_tab || on(LEFT_SHOULDER),
            next_tab: all.next_tab || on(RIGHT_SHOULDER),
            previous_group: all.previous_group || pad.left_trigger > PUSHED,
            next_group: all.next_group || pad.right_trigger > PUSHED,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(pad: PadState) -> [Option<PadState>; PADS] {
        std::array::from_fn(|slot| (slot == 0).then_some(pad))
    }

    #[test]
    fn shortcuts_need_one_device_and_hide_each_button_until_release() {
        let mut menu = MenuPads::default();
        let pad = |buttons| Some(PadState { buttons, ..Default::default() });
        let mut split = [pad(VIEW), pad(Y | MENU | LEFT_SHOULDER | RIGHT_SHOULDER), None, None];
        let before = split;
        assert_eq!(menu.shortcuts(&mut split), PadShortcuts::default());
        assert_eq!(split, before, "do not merge controllers to complete a shortcut");

        let mut poll = |buttons| {
            let mut pads = [pad(buttons), pad(B), None, None];
            let pressed = menu.shortcuts(&mut pads);
            assert_eq!(pads[1], pad(B));
            (pressed, pads[0].unwrap().buttons)
        };
        let counter = PadShortcuts { counter: true, menu: false };
        let none = PadShortcuts::default();
        assert_eq!(poll(VIEW | Y | A), (counter, A));
        assert_eq!(poll(VIEW | Y | A), (none, A));
        assert_eq!(poll(Y), (none, 0));
        assert_eq!(poll(Y | VIEW), (counter, 0));
        assert_eq!(poll(VIEW), (none, 0));
        assert_eq!(poll(0), (none, 0));
        for ordinary in [VIEW, MENU, Y, LEFT_SHOULDER | RIGHT, RIGHT_SHOULDER | LEFT, LEFT_SHOULDER | DOWN] {
            assert_eq!(poll(ordinary), (none, ordinary));
        }
    }

    #[test]
    fn both_settings_chords_consume_their_buttons_and_disconnect_rearms() {
        for chord in [VIEW | MENU, VIEW | LEFT_SHOULDER | RIGHT_SHOULDER] {
            let mut menu = MenuPads::default();
            let pressed = PadShortcuts { counter: false, menu: true };
            for expected in [pressed, PadShortcuts::default()] {
                let mut pads = one(PadState { buttons: chord, ..Default::default() });
                assert_eq!(menu.shortcuts(&mut pads), expected);
                assert_eq!(read(&pads), Pad::default(), "bumpers must not change tabs");
                assert_eq!(pads, one(PadState::default()));
                menu.hide(&mut pads);
            }
            let mut after = one(PadState { buttons: (chord & !VIEW) | A, ..Default::default() });
            assert_eq!(menu.shortcuts(&mut after), PadShortcuts::default());
            menu.let_go(&mut after);
            assert_eq!(after[0].unwrap().buttons, A);
            menu.shortcuts(&mut [None; PADS]);
            let mut again = one(PadState { buttons: chord, ..Default::default() });
            assert_eq!(menu.shortcuts(&mut again), pressed);
        }
    }

    #[test]
    fn menu_takes_priority_and_releases_cannot_trigger_the_counter() {
        let mut menu = MenuPads::default();
        let mut pads = one(PadState { buttons: VIEW | MENU | Y, ..Default::default() });
        assert_eq!(menu.shortcuts(&mut pads), PadShortcuts { menu: true, counter: false });
        menu.hide(&mut pads);
        let mut after = one(PadState { buttons: VIEW | Y, ..Default::default() });
        assert_eq!(menu.shortcuts(&mut after), PadShortcuts::default());
        menu.let_go(&mut after);
        assert_eq!(after, one(PadState::default()));
    }

    #[test]
    fn the_menu_reads_buttons_stick_and_triggers() {
        assert_eq!(read(&one(PadState::default())), Pad::default());
        assert_eq!(read(&one(PadState { buttons: A | X, ..Default::default() })), Pad { accept: true, reset: true, ..Default::default() });
        assert_eq!(read(&one(PadState { left_y: 0.9, left_x: -0.9, ..Default::default() })), Pad { up: true, left: true, ..Default::default() });
        assert_eq!(read(&one(PadState { left_y: 0.2, left_trigger: 0.2, ..Default::default() })), Pad::default(), "a resting stick");
        assert_eq!(read(&one(PadState { right_trigger: 1.0, ..Default::default() })), Pad { next_group: true, ..Default::default() });
    }

    #[test]
    fn the_title_sees_pads_at_rest_and_not_the_closing_press() {
        let mut menu = MenuPads::default();
        let held = PadState { buttons: B, right_trigger: 1.0, left_x: 1.0, ..Default::default() };
        let mut pads = one(held);
        menu.hide(&mut pads);
        assert_eq!(pads, one(PadState::default()));

        // Closed, B and the trigger still down: hidden. A is new.
        let mut pads = one(PadState { buttons: A | B, ..held });
        menu.let_go(&mut pads);
        assert_eq!(pads, one(PadState { buttons: A, right_trigger: 0.0, ..held }));

        let mut pads = one(PadState::default());
        menu.let_go(&mut pads);
        assert_eq!(menu, MenuPads::default(), "all let go");
        let mut pads = one(held);
        menu.step(&mut pads, false);
        assert_eq!(pads, one(held), "the next press is the title's");
    }

    #[test]
    fn a_held_menu_hides_every_poll_and_the_skip_button_until_it_is_let_go() {
        let mut menu = MenuPads::default();
        let skip = PadState { buttons: B, ..Default::default() };
        for _ in 0..3 {
            let mut pads = one(skip);
            assert!(menu.step(&mut pads, true));
            assert_eq!(pads, one(PadState::default()));
        }
        for _ in 0..3 {
            let mut pads = one(skip);
            assert!(!menu.step(&mut pads, false));
            assert_eq!(pads, one(PadState::default()), "the press that skipped goes back in no menu");
        }
        menu.step(&mut one(PadState::default()), false);
        let mut pads = one(skip);
        menu.step(&mut pads, false);
        assert_eq!(pads, one(skip));
    }

    #[test]
    fn a_pad_that_went_away_holds_nothing() {
        let mut menu = MenuPads::default();
        menu.hide(&mut one(PadState { buttons: B, ..Default::default() }));
        menu.let_go(&mut [None; PADS]);
        assert_eq!(menu, MenuPads::default());
    }
}
