//! The pads while the F10 menu is open: they steer the menu, and the title
//! sees them at rest. What is held as the menu closes stays hidden until it
//! is let go, so the press that closes it does nothing in the title.

use enginehook_settings::{hub, input::Pad};

use super::*;

/// How far a stick or a trigger must go to count as a press.
const PUSHED: f32 = 0.5;

/// Per pad, what must be let go before the title sees it again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MenuPads([Held; PADS]);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Held {
    buttons: u32,
    left_trigger: bool,
    right_trigger: bool,
}

impl MenuPads {
    /// Hands the pads to the open menu, and leaves in `pads` what the title
    /// may see. Closed and with nothing held over: one load and one test.
    pub(super) fn step(&mut self, pads: &mut [Option<PadState>; PADS]) {
        if hub::pad(|| read(pads), now() / 1000) {
            self.hide(pads);
            #[cfg(windows)]
            if !hub::menu_open() {
                // The window's thread takes the mouse back.
                notify_window_cursor(GAME_HWND.load(Ordering::Relaxed) as _);
            }
        } else if *self != MenuPads::default() {
            self.let_go(pads);
        }
    }

    /// The menu is open.
    fn hide(&mut self, pads: &mut [Option<PadState>; PADS]) {
        for (held, pad) in self.0.iter_mut().zip(pads) {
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
        for (held, pad) in self.0.iter_mut().zip(pads) {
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
        menu.step(&mut pads);
        assert_eq!(pads, one(held), "the next press is the title's");
    }

    #[test]
    fn a_pad_that_went_away_holds_nothing() {
        let mut menu = MenuPads::default();
        menu.hide(&mut one(PadState { buttons: B, ..Default::default() }));
        menu.let_go(&mut [None; PADS]);
        assert_eq!(menu, MenuPads::default());
    }
}
