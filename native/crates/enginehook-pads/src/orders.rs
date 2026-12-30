//! What a player's pad is to do beyond its motors, as plain orders.
//!
//! Whoever knows says it for a player, on any thread, at the cost of one
//! store; nothing is written to a pad there. The input poll takes the
//! orders ([`now`]) and hands them to the pads ([`crate::Pads::carry`]),
//! which write only what changed, on the pad's own thread.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::PADS;
use crate::trigger::{Side, Trigger};

/// The orders of one player's pad. Two that are equal need nothing written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orders {
    /// The light's red, green and blue; `None`: the player's own colour.
    pub light: Option<[u8; 3]>,
    /// The effect of each trigger, by [`Side`].
    pub triggers: [Trigger; 2],
}

impl Orders {
    /// The same orders with both triggers free: for a game that is paused
    /// or behind another window. The light stays.
    pub fn at_rest(self) -> Orders {
        Orders { triggers: [Trigger::Off; 2], ..self }
    }

    /// Whether a trigger is held by an effect.
    pub fn holds_a_trigger(self) -> bool {
        self.triggers != [Trigger::Off; 2]
    }
}

/// A colour is there: the bit above its 24.
const LIT: u32 = 1 << 24;

static LIGHT: [AtomicU32; PADS] = [const { AtomicU32::new(0) }; PADS];
static TRIGGERS: [[AtomicU64; 2]; PADS] = [const { [const { AtomicU64::new(0) }; 2] }; PADS];

/// The light of `player`'s pad from now on; `None`: the player's own colour
/// again. A player there is none of is left alone.
pub fn light(player: usize, colour: Option<[u8; 3]>) {
    if let Some(light) = LIGHT.get(player) {
        let packed = colour.map_or(0, |[r, g, b]| LIT | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b));
        light.store(packed, Ordering::Relaxed);
    }
}

/// The effect of one trigger of `player`'s pad from now on, until another
/// is ordered; [`Trigger::Off`] frees it.
pub fn trigger(player: usize, side: Side, effect: Trigger) {
    if let Some(triggers) = TRIGGERS.get(player) {
        triggers[side as usize].store(effect.tidy().packed(), Ordering::Relaxed);
    }
}

/// The orders of `player`'s pad as they stand.
pub fn now(player: usize) -> Orders {
    let light = LIGHT.get(player).map_or(0, |light| light.load(Ordering::Relaxed));
    let effect = |side: Side| {
        TRIGGERS.get(player).map_or(Trigger::Off, |triggers| Trigger::unpacked(triggers[side as usize].load(Ordering::Relaxed)))
    };
    Orders {
        light: (light & LIT != 0).then(|| [(light >> 16) as u8, (light >> 8) as u8, light as u8]),
        triggers: [effect(Side::Left), effect(Side::Right)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_is_kept_until_the_players_own_is_asked_back() {
        // The last player: no other test orders for it.
        let player = PADS - 1;
        assert_eq!(now(player), Orders::default());
        light(player, Some([0, 0, 0]));
        assert_eq!(now(player).light, Some([0, 0, 0]), "dark is a colour too");
        light(player, Some([0x12, 0x34, 0x56]));
        assert_eq!(now(player).light, Some([0x12, 0x34, 0x56]));
        light(player, None);
        assert_eq!(now(player), Orders::default());
        light(PADS, Some([1, 2, 3]));
        assert_eq!(now(PADS), Orders::default());
    }

    #[test]
    fn each_trigger_keeps_its_effect_until_the_next_and_rests_with_the_light_on() {
        // The last player but one: no other test orders for it.
        let player = PADS - 2;
        let weapon = Trigger::Weapon { start: 2, end: 6, strength: 8 };
        trigger(player, Side::Right, weapon);
        light(player, Some([9, 9, 9]));
        let orders = now(player);
        assert_eq!(orders.triggers, [Trigger::Off, weapon]);
        assert!(orders.holds_a_trigger() && !orders.at_rest().holds_a_trigger());
        assert_eq!(orders.at_rest().light, Some([9, 9, 9]));
        trigger(player, Side::Left, Trigger::Resistance([20; crate::trigger::ZONES]));
        assert_eq!(now(player).triggers[0], Trigger::Resistance([8; crate::trigger::ZONES]), "kept tidy");
        trigger(player, Side::Right, Trigger::Off);
        trigger(player, Side::Left, Trigger::Vibration { hz: 0, zones: [8; crate::trigger::ZONES] });
        light(player, None);
        assert_eq!(now(player), Orders::default());
    }
}
