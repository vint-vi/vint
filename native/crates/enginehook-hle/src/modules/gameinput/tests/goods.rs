//! The left button on the goods of a shop: a click bought what the player only
//! wanted to turn.

use enginehook_keys::bindings::{Action, Bindings};

use super::*;

const POLL_US: u64 = 4_000;
const SPEED: f32 = 0.008;

fn on(controls: &[Asked]) -> AskedNow {
    let mut asked = AskedNow::default();
    for &control in controls {
        asked.controls[control as usize] = 1;
    }
    asked
}

fn at(now_us: u64) -> WheelStepCtx {
    WheelStepCtx { now_us, ..Default::default() }
}

const HELD: PhysMouseButtons = PhysMouseButtons { lmb: true, rmb: false, mmb: false, xb1: false, xb2: false };
const FREE: PhysMouseButtons = PhysMouseButtons { lmb: false, ..HELD };

/// A menu with the mouse, on the goods of a shop or not.
fn menu(goods: bool) -> UiState {
    let mut ui = UiState::default();
    ui.sync_mode(UiMode::Menu, false, false, false);
    ui.at_goods(goods);
    ui
}

/// One poll: the buttons it presses.
fn poll(ui: &mut UiState, goods: bool, now_us: u64, mouse: PhysMouseButtons) -> u32 {
    ui.at_goods(goods);
    ui.step(UiMode::Menu, at(now_us), mouse).0.buttons
}

#[test]
fn the_title_tells_where_goods_are_chosen() {
    use Asked::{MenuLeftStick, MenuRightStick, ShopCurrency, ShopLeft};
    assert!(on(&[ShopLeft, MenuLeftStick, MenuRightStick]).goods(), "the menu of a shop");
    assert!(on(&[ShopCurrency, MenuLeftStick, MenuRightStick]).goods(), "a catalogue");
    assert!(on(&[ShopCurrency]).goods(), "an order");
    assert!(!on(&[ShopCurrency, MenuLeftStick]).goods(), "a plain menu");
    assert!(!on(&[MenuLeftStick, MenuRightStick]).goods());
    assert!(!on(&[]).goods(), "the world, the pause menu, the wardrobe");
}

#[test]
fn a_click_buys_nothing_and_confirms_in_other_menus() {
    for (goods, wanted) in [(true, 0), (false, A)] {
        let mut ui = menu(goods);
        ui.on_lmb_down(UiMode::Menu, 10, 10, at(1_000));
        assert_eq!(poll(&mut ui, goods, 2_000, HELD), wanted, "held");
        ui.on_lmb_up(UiMode::Menu, at(3_000));
        // Down and up between two polls.
        ui.on_lmb_down(UiMode::Menu, 10, 10, at(4_000));
        ui.on_lmb_up(UiMode::Menu, at(5_000));
        assert_eq!(poll(&mut ui, goods, 6_000, FREE), wanted, "a short click");
    }
}

#[test]
fn the_right_button_still_goes_back() {
    let mut ui = menu(true);
    ui.on_rmb_down(UiMode::Menu, at(1_000));
    assert_eq!(poll(&mut ui, true, 2_000, PhysMouseButtons { rmb: true, ..FREE }), B);
}

#[test]
fn a_button_held_as_the_goods_come_or_go_confirms_nothing() {
    // The click came before the title's controls told of the goods.
    let mut ui = menu(false);
    ui.on_lmb_down(UiMode::Menu, 10, 10, at(1_000));
    assert_eq!(poll(&mut ui, true, 2_000, HELD), 0);
    // Another menu over them.
    assert_eq!(poll(&mut ui, false, 3_000, HELD), 0);
    ui.goods.drag(50, 0);
    assert_eq!(ui.goods.turn(SPEED, 4_000), (0.0, 0.0));
    ui.on_lmb_up(UiMode::Menu, at(5_000));
    assert_eq!(poll(&mut ui, false, 6_000, FREE), 0);
    ui.on_lmb_down(UiMode::Menu, 10, 10, at(7_000));
    assert_eq!(poll(&mut ui, false, 8_000, HELD), A, "the next click is that menu's");
}

#[test]
fn a_drag_turns_by_the_way_of_the_hand_and_rests_with_it() {
    let mut ui = menu(true);
    let mut now = 0;
    let mut turn = |ui: &mut UiState, mouse, moved: (i32, i32)| {
        now += POLL_US;
        poll(ui, true, now, mouse);
        ui.goods.drag(moved.0, moved.1);
        ui.goods.turn(SPEED, now)
    };
    assert_eq!(turn(&mut ui, FREE, (40, 0)), (0.0, 0.0), "no button, no turn");
    ui.on_lmb_down(UiMode::Menu, 10, 10, at(1_000));
    let (x, y) = turn(&mut ui, HELD, (10, 0));
    assert!(x > WHEEL_DEADZONE && y == 0.0, "to the right: {x} {y}");
    let (x, y) = turn(&mut ui, HELD, (-30, -20));
    assert!(x < 0.0 && y > 0.0, "to the left and up: {x} {y}");
    let (x, y) = turn(&mut ui, HELD, (4_000, 4_000));
    assert!(x.hypot(y) < 1.001, "not past the edge: {x} {y}");
    for _ in 0..100 {
        turn(&mut ui, HELD, (0, 0));
    }
    assert_eq!(turn(&mut ui, HELD, (0, 0)), (0.0, 0.0), "the hand rests");
    turn(&mut ui, HELD, (40, 0));
    ui.on_lmb_up(UiMode::Menu, at(0));
    assert_eq!(turn(&mut ui, FREE, (40, 0)), (0.0, 0.0), "let go");
}

#[test]
fn the_stick_that_looks_turns_them() {
    let mut asked = on(&[Asked::ShopLeft]);
    assert_eq!(asked.looks_with(), Stick::Right);
    asked.controls[Asked::LookAcross as usize] = 0x3010;
    assert_eq!(asked.looks_with(), Stick::Left, "the southpaw layout");
}

#[test]
fn the_purchase_names_enter_and_never_the_mouse() {
    let b = Bindings::default();
    let shop = Doing { menu: true, ..Default::default() };
    let keys = keys_of_buttons(&b, shop);
    let (_, buys) = keys.iter().find(|(button, _)| *button == PadControl::A).expect("a key for it");
    assert_eq!(buys[0], 0x0D);
    assert!(!buys.contains(&1), "{buys:?}");
    // On foot, also in a shop, the left button fires.
    let fires = typed(&b, |key| key == 1, Doing::default());
    assert!(b.keys(Action::Fire).iter().any(|key| key == 1) && fires.pad.right_trigger > 0.9);
}
