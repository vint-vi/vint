//! A player's orders from whoever gives them to the pads that answered.

use enginehook_pads::orders::{self, Orders};

use super::*;

#[test]
fn each_pad_gets_its_players_orders_and_the_one_pad_those_of_the_first() {
    let (red, green) = ([0xFF, 0, 0], [0, 0xFF, 0]);
    orders::light(0, Some(red));
    orders::light(2, Some(green));
    let handed = |one_pad| {
        let (hub, host) = fake_with(one_pad);
        for slot in [0, 2] {
            host.lock().unwrap().pads[slot] = Some(PadState::default());
        }
        hub.poll();
        host.lock().unwrap().orders
    };
    let lit = |colour| Some(Orders { light: Some(colour), ..Orders::default() });
    assert_eq!(handed(false), [lit(red), None, lit(green), None], "no pad, no orders");
    assert_eq!(handed(true), [lit(red), None, lit(red), None]);
    orders::light(0, None);
    orders::light(2, None);
    assert_eq!(handed(false), [Some(Orders::default()), None, Some(Orders::default()), None]);
}

#[test]
fn the_triggers_are_free_while_the_game_is_paused_or_behind_and_held_again_after() {
    use enginehook_pads::trigger::{Side, Trigger};
    let weapon = Trigger::Weapon { start: 2, end: 6, strength: 8 };
    orders::trigger(1, Side::Right, weapon);
    orders::light(1, Some([1, 2, 3]));
    let (hub, host) = fake();
    host.lock().unwrap().pads[1] = Some(PadState::default());
    let handed = || {
        hub.poll();
        host.lock().unwrap().orders[1].unwrap()
    };
    let held = Orders { light: Some([1, 2, 3]), triggers: [Trigger::Off, weapon] };
    assert_eq!(handed(), held);
    host.lock().unwrap().quiet = true;
    assert_eq!(handed(), held.at_rest(), "the light stays");
    host.lock().unwrap().quiet = false;
    assert_eq!(handed(), held);
    orders::trigger(1, Side::Right, Trigger::Off);
    orders::light(1, None);
}
