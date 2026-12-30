use super::*;
use crate::hub;
use crate::input::vk;
use crate::model::Field;

fn fsr4() -> Settings {
    Settings {
        upscaler: Upscaler::Temporal,
        render_scale: 67,
        fsr4_model: Fsr4Model::Int8Lite,
        internal: InternalResolution::P2160,
        ..Settings::default()
    }
}

#[test]
fn a_choice_is_handed_over_once_when_the_rows_rest_or_the_menu_closes() {
    let mut settings = fsr4();
    let mut live = Live::new(&settings);
    let start = Instant::now();
    settings.render_scale = 59;
    live.change(&settings, start);
    assert!(live.waits());
    assert!(!live.take(&settings, true, start + SETTLE / 2), "still stepping");
    settings.render_scale = 50;
    live.change(&settings, start + SETTLE / 2);
    assert!(!live.take(&settings, true, start + SETTLE), "the last step counts");
    assert!(live.take(&settings, true, start + SETTLE * 2));
    assert!(!live.waits());
    // A newer one waits until the title took the first.
    settings.upscaler = Upscaler::Rockstar;
    live.change(&settings, start);
    assert!(!live.take(&settings, false, start + SETTLE * 9));
    live.taken();
    assert!(live.take(&settings, false, start), "a closed menu does not wait");
}

#[test]
fn the_same_picture_asks_nothing() {
    let mut settings = Settings { upscaler: Upscaler::Native, ..fsr4() };
    let mut live = Live::new(&settings);
    settings.render_scale = 50;
    settings.fsr4_model = Fsr4Model::Int8;
    live.change(&settings, Instant::now());
    assert!(!live.waits(), "scale and model count under FSR 4 only");
    settings.upscaler = Upscaler::Temporal;
    live.change(&settings, Instant::now());
    assert!(live.waits());
    settings.upscaler = Upscaler::Native;
    live.change(&settings, Instant::now());
    assert!(!live.waits(), "back to what runs");
}

#[test]
fn a_refusal_puts_the_rows_back_and_says_why_on_one_line() {
    let running = Settings { upscaler: Upscaler::Rockstar, ..fsr4() };
    let mut settings = fsr4();
    let mut live = Live::new(&running);
    live.change(&settings, Instant::now());
    assert!(live.take(&settings, false, Instant::now()));
    assert!(live.refused(&mut settings, "FSR 4 file missing", "fsr4-upscaler-dll-missing", Instant::now()));
    assert_eq!(settings, running);
    assert!(!live.waits());
    let note = live.note.as_deref().expect("a line");
    assert!(note.contains("fsr4-upscaler-dll-missing") && note.len() <= 64, "{note}");
    // The user moved on while it was tried: the newer choice stays.
    settings.upscaler = Upscaler::Temporal;
    live.change(&settings, Instant::now());
    assert!(live.take(&settings, false, Instant::now()));
    settings.upscaler = Upscaler::Native;
    assert!(!live.refused(&mut settings, "", "", Instant::now()));
    assert_eq!(settings.upscaler, Upscaler::Native);
    assert!(live.waits());
}

#[test]
fn the_output_and_the_upscaler_are_one_choice() {
    // The fault in play: 4K with FSR 4 at 67 %, then 1080p and Native.
    let running = fsr4();
    let mut settings = running.clone();
    let mut live = Live::new(&settings);
    let start = Instant::now();
    settings.internal = InternalResolution::P1080;
    live.change(&settings, start);
    assert!(live.waits(), "the output alone is a choice");
    settings.upscaler = Upscaler::Native;
    live.change(&settings, start + SETTLE / 2);
    assert!(!live.take(&settings, true, start + SETTLE), "one reset for both, not two");
    assert!(live.take(&settings, true, start + SETTLE * 2));
    assert_eq!(live.asked, Some(Upscaling::of(&settings)));
    live.taken();
    assert!(!live.waits());
    // Back: refused, so the output goes back with the upscaler.
    let native = settings.clone();
    settings = running.clone();
    live.change(&settings, start);
    assert!(live.take(&settings, false, start));
    assert!(live.refused(&mut settings, "no", "name", start));
    assert_eq!(settings, native);
}

#[test]
fn an_output_of_5120x2880_is_left_with_its_upscaler_in_one_choice() {
    let mut settings = Settings { internal: InternalResolution::P2880, render_scale: 50, ..fsr4() };
    let mut live = Live::new(&settings);
    // The rows pass over what cannot be drawn, whichever one moves.
    settings.step(Field::Upscaler, true);
    assert!(settings.drawable());
    settings.internal = InternalResolution::P2160;
    settings.upscaler = Upscaler::Native;
    live.change(&settings, Instant::now());
    assert!(live.waits() && live.note.is_none(), "nothing is left for the next launch");
    assert!(live.take(&settings, false, Instant::now()));
    assert!(settings.drawable());
}

#[test]
fn a_key_in_the_menu_reaches_the_render_thread_and_a_refusal_the_rows() {
    let _guard = crate::tests::HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let boot = Settings { upscaler: Upscaler::Native, ..fsr4() };
    hub::reset_for_test(boot.clone());
    let press = |code| assert!(hub::key(code, false, false));
    let to_upscaler = || {
        press(vk::F10);
        press(vk::TAB);
        press(vk::TAB);
        for _ in 0..crate::menu::Tab::Display.own_rows().iter().position(|f| *f == Field::Upscaler).unwrap() {
            press(vk::DOWN);
        }
    };
    to_upscaler();
    press(vk::RIGHT);
    assert!(!hub::upscaler_waiting(), "before the boot took a choice nothing is asked");
    press(vk::LEFT);
    hub::upscaler_runs(&boot);
    press(vk::RIGHT);
    assert!(hub::upscaler_waiting());
    assert_eq!(hub::take_upscaler_choice(), None, "the rows still move");
    press(vk::F10);
    let asked = hub::take_upscaler_choice().expect("the menu closed");
    assert_eq!(asked.upscaler, Upscaler::Rockstar);
    assert!(!hub::upscaler_waiting());
    hub::upscaler_refused("no", "name");
    assert_eq!(hub::settings(), boot);
    // The output row asks the same way, and its refusal puts it back.
    press(vk::F10);
    press(vk::UP);
    press(vk::LEFT);
    press(vk::F10);
    assert_ne!(hub::settings().internal, boot.internal);
    let asked = hub::take_upscaler_choice().expect("the output changed");
    assert_ne!(asked.internal, boot.internal);
    hub::upscaler_refused("no", "name");
    assert_eq!(hub::settings(), boot);
}
