//! The left mouse button on the goods of a shop. Elsewhere in a menu it
//! confirms; there it would buy what the player only wants to turn. So it buys
//! nothing: held, it turns the thing as the stick that looks does, and Enter
//! buys.
//!
//! The title's own controls tell a shop ([`AskedNow::goods`]).

use super::*;

/// How soon the stick is back once the mouse rests. The thing then turns by
/// about as much as the hand moved, not for as long as it is held.
const REST_US: f32 = 80_000.0;
/// Of the way of the stick a pixel, by the speed of the weapon wheel's mouse.
const SPEED: f32 = 2.5;
/// Less than this is a hand at rest.
const STILL: f32 = 0.03;

impl AskedNow {
    /// The goods of a shop are in front of the player: its menu, its
    /// catalogue, or what there is to order at a counter.
    pub(super) fn goods(&self) -> bool {
        // The menu of a shop has controls of its own. The change of the
        // currency is on in the title's plain menu too: that one has a left
        // stick, which an order has not, and no right one, which a catalogue
        // has.
        self.on(Asked::ShopLeft)
            || self.on(Asked::ShopCurrency) && (self.on(Asked::MenuRightStick) || !self.on(Asked::MenuLeftStick))
    }

    /// The stick that turns them: the one that looks in the player's layout.
    pub(super) fn looks_with(&self) -> Stick {
        Stick::of(self.controls[Asked::LookAcross as usize]).unwrap_or(Stick::Right)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Goods {
    /// They are in front of the player.
    pub(super) here: bool,
    /// The left button went down on them. It confirms nothing until let go,
    /// also in what comes after them.
    pub(super) held: bool,
    moved: (i32, i32),
    stick: (f32, f32),
    at_us: u64,
}

impl Goods {
    pub(super) const NONE: Goods =
        Goods { here: false, held: false, moved: (0, 0), stick: (0.0, 0.0), at_us: 0 };

    pub(super) fn drag(&mut self, dx: i32, dy: i32) {
        if self.here && self.held {
            self.moved = (self.moved.0.saturating_add(dx), self.moved.1.saturating_add(dy));
        }
    }

    /// Where the stick is now, once a poll.
    pub(super) fn turn(&mut self, speed: f32, now_us: u64) -> (f32, f32) {
        let since = now_us.saturating_sub(std::mem::replace(&mut self.at_us, now_us));
        let moved = std::mem::take(&mut self.moved);
        if !(self.here && self.held) {
            self.stick = (0.0, 0.0);
            return self.stick;
        }
        let left = (-(since as f32) / REST_US).exp();
        self.stick = push_stick((self.stick.0 * left, self.stick.1 * left), moved, speed * SPEED);
        let far = self.stick.0.hypot(self.stick.1);
        if far < STILL {
            return (0.0, 0.0);
        }
        // The title takes a stick near its middle for one at rest.
        let past = (WHEEL_DEADZONE + (1.0 - WHEEL_DEADZONE) * far) / far;
        (self.stick.0 * past, self.stick.1 * past)
    }
}

impl Default for Goods {
    fn default() -> Self {
        Goods::NONE
    }
}

impl UiState {
    /// Before each [`UiState::step`]: whether the goods of a shop are what the
    /// menu shows.
    pub(super) fn at_goods(&mut self, here: bool) {
        self.goods.here = here && self.mode == UiMode::Menu;
        self.goods.held &= self.lmb_down;
        if self.goods.here {
            self.goods.held = self.lmb_down;
            // A click from just before the title's controls told of them.
            self.pulses.retain(|pulse| pulse.button != A);
        }
    }
}

/// [`Goods::held`] as of the last release of [`UI_STATE`].
pub(super) static GOODS_HELD: AtomicBool = AtomicBool::new(false);

/// The left button holds a thing of a shop: the pointer then chooses no other.
pub fn goods_held() -> bool {
    GOODS_HELD.load(Ordering::Acquire)
}
