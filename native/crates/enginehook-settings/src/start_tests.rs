//! The members the title reads once at its init, and one the card cannot do.

use crate::file::{self, FileError};
use crate::hub;
use crate::input::vk;
use crate::knobs::{self, KNOB_COUNT, KNOBS, Kind, State, Store, TitleRequest};
use crate::model::{Applies, Field, FpsCap, PerfOverlay, PresentMode, Settings};
use crate::tests::HUB_TESTS;

const WHY: &str = "This graphics card has no variable rate shading";
const NAME: &str = "shading-rate-unsupported";

fn rates() -> usize {
    knobs::by_key(knobs::VARIABLE_RATE_SHADING).expect("the row")
}

/// The store of variable rate shading among `stores`.
fn asked(stores: &[Store]) -> Option<u32> {
    stores.iter().find(|s| s.offset == KNOBS[rates()].offset).map(|s| s.value)
}

#[test]
fn variable_rate_shading_is_off_unless_chosen_and_in_no_preset() {
    let index = rates();
    assert_eq!((KNOBS[index].offset, KNOBS[index].kind, KNOBS[index].own), (0x1c9, Kind::Switch, Some(0)));
    assert_eq!(Field::Title(index).applies(), Applies::NextLaunch);
    let mut settings = Settings::default();
    assert_eq!(settings.title[index], None);
    assert_eq!(asked(&knobs::start_stores(&settings.title, |_| None)), Some(0), "written off: the title may have saved an older on");
    for level in 0..=knobs::MAX_LEVEL {
        settings.set_preset(Some(level));
        assert_eq!(settings.title[index], None, "no preset touches it");
    }
}

#[test]
fn it_round_trips_through_the_file_and_another_value_is_refused() {
    let index = rates();
    for (text, choice, value) in [("title", None, 0), ("off", Some(0), 0), ("on", Some(1), 1)] {
        let read = file::parse(&format!("title.variable_rate_shading = {text}")).expect("a choice");
        assert_eq!(read.title[index], choice);
        assert_eq!(asked(&knobs::start_stores(&read.title, |_| None)), Some(value));
        assert_eq!(file::parse(&file::render(&read)), Ok(read));
    }
    for bad in ["", "1", "2x2", "high"] {
        let answer = file::parse(&format!("title.variable_rate_shading = {bad}"));
        assert!(
            matches!(answer, Err(FileError::BadValue { line: 1, ref key, .. }) if key == "title.variable_rate_shading"),
            "{bad}: {answer:?}"
        );
    }
}

#[test]
fn start_members_are_written_at_the_start_and_never_asked_live() {
    for (index, knob) in KNOBS.iter().enumerate() {
        let mut choices = [None; KNOB_COUNT];
        choices[index] = Some(1);
        let live = TitleRequest::of(&choices).stores.iter().any(|s| s.offset == knob.offset);
        let start = knobs::start_stores(&choices, |_| None).iter().any(|s| s.offset == knob.offset);
        let adjustable = knob.state.adjustable();
        assert_eq!((live, start), (adjustable && knob.applies != Applies::NextLaunch, adjustable && knob.applies == Applies::NextLaunch), "{}", knob.key);
        assert!(knob.own.is_none() || knob.applies == Applies::NextLaunch, "{}: only a start member has one", knob.key);
    }
    assert_eq!(KNOBS[rates()].state, State::Works);
}

#[test]
fn a_card_that_cannot_do_it_puts_the_file_back_and_the_row_says_why() {
    let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let index = rates();
    let path = std::env::temp_dir().join(format!("enginehook-start-{}.ini", std::process::id()));
    std::fs::write(&path, "perf_overlay = off\ntitle.variable_rate_shading = on\n").expect("a file");
    hub::forget_for_test();
    let (settings, refused) = hub::init(path.clone());
    assert_eq!((settings.title[index], refused), (Some(1), None));
    assert_eq!(asked(&hub::start_stores()), Some(1));
    assert!(!hub::title_request_waiting(), "no live request for it");
    assert_eq!(hub::unavailable(index), None);

    assert!(hub::title_unavailable(index, WHY, NAME), "the file asked for it");
    assert_eq!(hub::unavailable(index), Some(WHY));
    assert_eq!(asked(&hub::start_stores()), Some(0));
    assert_eq!(file::load(&path).expect("the file").title[index], None, "the file goes back");
    assert!(hub::status_for_test().is_some_and(|s| s.contains(WHY) && s.contains(NAME)));
    assert!(!hub::title_unavailable(index, WHY, NAME), "nothing left to put back");

    // In the menu, On goes back at once and the reason shows; Off is what the
    // card does anyway.
    assert!(hub::key(vk::F10, false, false));
    hub::show_for_test(Field::Title(index));
    hub::key(vk::LEFT, false, false);
    assert_eq!(hub::settings().title[index], None);
    assert_eq!(hub::status_for_test().as_deref(), Some(WHY));
    hub::key(vk::RIGHT, false, false);
    assert_eq!(hub::settings().title[index], Some(0));
    hub::key(vk::ESCAPE, false, false);
    let _ = std::fs::remove_file(&path);
    hub::reset_for_test(Settings { perf_overlay: PerfOverlay::Off, ..Settings::default() });
}

#[test]
fn the_log_tells_every_setting_and_what_the_user_changed() {
    let mut settings = Settings::default();
    let plain = file::summary(&settings);
    assert!(plain.starts_with("fps_cap=60 ") && plain.contains("upscaler=native render_scale=67"), "{plain}");
    for knob in KNOBS.iter().filter(|knob| knob.state.adjustable()) {
        assert!(plain.contains(&format!(" title.{}=title", knob.key)), "{}: {plain}", knob.key);
    }
    assert!(plain.contains("=title("), "the title's own value is told: {plain}");

    let before = settings.clone();
    settings.render_scale = 50;
    settings.fsr4_dll_dir = r"D:\somebody\dlls".into();
    let hair = crate::knobs::by_key("hair").unwrap();
    settings.title[hair] = Some(0);
    let told = file::summary(&settings);
    assert!(told.contains("render_scale=50") && told.contains("title.hair="), "{told}");
    // Of a folder only that there is one: its path is the user's.
    assert!(told.contains("fsr4_dll_dir=own") && !told.contains("somebody"), "{told}");
    let changed = file::changes(&before, &settings);
    assert!(changed.starts_with("render_scale=50 fsr4_dll_dir=own title.hair=") && !changed.contains("fps_cap"), "{changed}");
}

#[test]
fn a_benchmark_lifts_the_limits_and_writes_no_file() {
    let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = std::env::temp_dir().join(format!("enginehook-limits-{}.ini", std::process::id()));
    for text in [None, Some("fps_cap = 60\npresent = vsync\n")] {
        if let Some(text) = text {
            std::fs::write(&path, text).expect("written");
        }
        hub::forget_for_test();
        hub::init(path.clone());
        hub::lift_frame_limits();
        let now = hub::settings();
        assert_eq!((now.fps_cap, now.present, hub::present_vsync()), (FpsCap::Uncapped, PresentMode::TearingVrr, false));
        assert_eq!(hub::frame_period_ns(), None, "the limiter holds nothing");
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), text, "the file as it was");
    }
    let _ = std::fs::remove_file(&path);
    hub::forget_for_test();
}
