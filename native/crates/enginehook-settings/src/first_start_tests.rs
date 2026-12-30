use super::{Found, NO_FSR4, OWN_REFUSED, Undecided};
use crate::model::{Field, FpsCap, Fsr4Model, InternalResolution, Settings, Upscaler, rockstar_render};
use crate::{file, hub};

use InternalResolution::{P1080, P1440, P2160, P2880};

/// Monitor, then the output and the drawn size with FSR 4 Lite, then the
/// output without it.
type Row = (Option<(u32, u32)>, InternalResolution, (u32, u32), InternalResolution);

const TABLE: [Row; 9] = [
    (Some((1920, 1080)), P1080, (1280, 720), P1080),
    (Some((1920, 1200)), P1080, (1280, 720), P1080),
    (Some((2560, 1440)), P1440, (1712, 960), P1440),
    (Some((3440, 1440)), P1440, (1712, 960), P1440),
    (Some((3840, 2160)), P2160, (2560, 1440), P1440),
    (Some((5120, 2880)), P2880, (2560, 1440), P1440),
    (Some((7680, 4320)), P2880, (2560, 1440), P1440),
    // Not known, and smaller than every choice.
    (None, P1440, (1712, 960), P1440),
    (Some((1366, 768)), P1440, (1712, 960), P1440),
];

#[test]
fn a_first_start_follows_the_monitor_and_the_card() {
    for (monitor, output, drawn, without) in TABLE {
        let lite = Settings::first_start(monitor, Found::Lite);
        assert_eq!((lite.internal, lite.upscaler), (output, Upscaler::Temporal), "{monitor:?}");
        assert_eq!(lite.fsr4_model, Fsr4Model::Int8Lite, "{monitor:?}");
        assert_eq!(lite.render_scale, if output == P2880 { 50 } else { 67 }, "{monitor:?}");
        assert_eq!(lite.render_size(), drawn, "{monitor:?}");
        assert!(InternalResolution::offered(monitor).contains(&output), "{monitor:?}: F10 can go back to it");

        let own = Settings::first_start(monitor, Found::Nothing);
        assert_eq!((own.internal, own.upscaler), (without, Upscaler::Rockstar), "{monitor:?}");
        assert_eq!(own.render_size(), rockstar_render(without.size()), "{monitor:?}");

        for first in [lite, own] {
            assert_eq!(file::parse(&file::render(&first)), Ok(first.clone()), "file round trip");
            // Only the display choice is the first start's.
            let rest = Settings {
                internal: P1440,
                upscaler: Upscaler::Native,
                render_scale: 67,
                fsr4_model: Fsr4Model::Auto,
                ..first
            };
            assert_eq!(rest, Settings::default());
        }
    }
}

#[test]
fn the_summary_names_the_first_start() {
    let line = |monitor, found| Settings::first_start(Some(monitor), found).scaling_summary();
    assert_eq!(line((3840, 2160), Found::Lite), "Render 2560x1440 -> Output 3840x2160 (FSR 4 INT8 Lite, 67 %)");
    assert_eq!(line((5120, 2880), Found::Lite), "Render 2560x1440 -> Output 5120x2880 (FSR 4 INT8 Lite, 50 %)");
    assert_eq!(line((3840, 2160), Found::Nothing), "Render 1706x960 -> Output 2560x1440 (Rockstar TAA, 67 %)");
}

#[test]
fn a_file_without_the_keys_keeps_its_old_meaning() {
    for old in ["", "fps_cap = 120\n", "internal_resolution = 2160p\n"] {
        let read = file::parse(old).unwrap();
        assert_eq!((read.upscaler, read.render_scale, read.fsr4_model), (Upscaler::Native, 67, Fsr4Model::Auto), "{old}");
    }
    let fsr = file::parse("upscaler = fsr\n").unwrap();
    assert_eq!((fsr.internal, fsr.render_scale, fsr.fsr4_model), (P1440, 67, Fsr4Model::Auto));
}

#[test]
fn the_hub_decides_once_and_leaves_an_existing_file_alone() {
    let _one = crate::tests::HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("enginehook-first-start-test-{}", std::process::id()));
    let path = dir.join(file::FILE_NAME);
    let _ = std::fs::remove_dir_all(&dir);

    // No file: due, nothing written until it is decided, then written once.
    hub::forget_for_test();
    assert_eq!(hub::init(path.clone()), (Settings::before_first_start(), None));
    assert!(hub::first_start_due() && !path.exists());
    let first = Settings::first_start(Some((3840, 2160)), Found::Lite);
    assert_eq!(hub::first_start(Some((3840, 2160)), Some(Found::Lite)), Some((first.clone(), None)));
    assert_eq!(hub::settings(), first);
    assert_eq!(file::load(&path), Ok(first.clone()));
    assert!(!hub::first_start_due());
    assert_eq!(hub::first_start(Some((1920, 1080)), Some(Found::Nothing)), None, "decided once");

    // The next start, on another monitor, keeps the file.
    hub::forget_for_test();
    assert_eq!(hub::init(path.clone()), (first, None));
    assert!(!hub::first_start_due());

    // Older, partial, empty and refused files stay byte for byte.
    for old in ["upscaler = native\ninternal_resolution = 1440p\n", "fps_cap = 120\n", "", "speed = 1\n"] {
        std::fs::write(&path, old).unwrap();
        hub::forget_for_test();
        let (settings, _) = hub::init(path.clone());
        assert_eq!(settings.upscaler, Upscaler::Native, "{old}");
        assert!(!hub::first_start_due(), "{old}");
        assert_eq!(hub::first_start(Some((3840, 2160)), Some(Found::Lite)), None, "{old}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    }
    hub::reset_for_test(Settings::default());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_line_for_a_card_without_fsr4_fits_the_menu() {
    for line in [NO_FSR4, OWN_REFUSED] {
        assert!(line.is_ascii() && line.len() <= 64);
    }
}

#[test]
fn the_users_own_upscaler_is_chosen_with_the_model_left_to_it() {
    for (monitor, ..) in TABLE {
        let own = Settings::first_start(monitor, Found::Own);
        let lite = Settings::first_start(monitor, Found::Lite);
        assert_eq!(own, Settings { fsr4_model: Fsr4Model::Auto, ..lite }, "{monitor:?}");
        assert_eq!(Settings::first_start(monitor, Found::OwnRefused), Settings::first_start(monitor, Found::Nothing), "{monitor:?}");
    }
    assert_eq!((Found::Lite.note(), Found::Own.note()), (None, None));
    assert_eq!((Found::OwnRefused.note(), Found::Nothing.note()), (Some(OWN_REFUSED), Some(NO_FSR4)));
}

#[test]
fn a_file_with_open_rows_is_decided_by_the_next_start_and_keeps_the_rest() {
    let _one = crate::tests::HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("enginehook-open-rows-test-{}", std::process::id()));
    let path = dir.join(file::FILE_NAME);
    let mut written = Settings::before_first_start();
    written.fps_cap = FpsCap::whole(75);
    for found in [Found::Lite, Found::Nothing] {
        let _ = std::fs::remove_dir_all(&dir);
        file::save(&path, &written).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nupscaler = first_start\n") && !text.contains("int8"), "no upscaler in it: {text}");
        hub::forget_for_test();
        assert_eq!(hub::init(path.clone()), (written.clone(), None), "read as written");
        assert!(hub::first_start_due() && hub::settings().asks_the_card());
        let wanted = Settings { fps_cap: FpsCap::whole(75), ..Settings::first_start(Some((3840, 2160)), found) };
        assert_eq!(hub::first_start(Some((3840, 2160)), Some(found)), Some((wanted.clone(), None)));
        assert_eq!((file::load(&path), hub::first_start_due()), (Ok(wanted), false));
    }
    hub::reset_for_test(Settings::default());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_the_player_chose_stays_whatever_the_card_answers() {
    let monitor = Some((3840, 2160));
    let chosen = |field, set: &dyn Fn(&mut Settings)| {
        let mut settings = Settings::before_first_start();
        settings.undecided.remove(field);
        set(&mut settings);
        settings
    };
    let decided = |mut settings: Settings, found| {
        settings.decide(monitor, found);
        assert!(!settings.undecided.any() && settings.drawable());
        (settings.internal, settings.upscaler, settings.fsr4_model)
    };
    let fsr = chosen(Field::Upscaler, &|s| s.upscaler = Upscaler::Temporal);
    assert!(fsr.asks_the_card(), "for its model");
    assert_eq!(decided(fsr.clone(), Some(Found::Lite)), (P2160, Upscaler::Temporal, Fsr4Model::Int8Lite));
    assert_eq!(decided(fsr, Some(Found::Nothing)), (P2160, Upscaler::Temporal, Fsr4Model::Auto));
    for upscaler in [Upscaler::Native, Upscaler::Rockstar] {
        let own = chosen(Field::Upscaler, &|s| s.upscaler = upscaler);
        assert!(!own.asks_the_card(), "every card runs it");
        assert_eq!(decided(own, None), (P1440, upscaler, Fsr4Model::Auto));
    }
    let size = chosen(Field::Internal, &|s| s.internal = P1080);
    assert_eq!(decided(size.clone(), Some(Found::Lite)), (P1080, Upscaler::Temporal, Fsr4Model::Int8Lite));
    assert_eq!(decided(size, Some(Found::Nothing)), (P1080, Upscaler::Rockstar, Fsr4Model::Auto));
}

#[test]
fn a_choice_closes_its_row_and_an_open_upscaler_opens_its_scale_and_model() {
    let mut settings = Settings::before_first_start();
    assert_eq!(settings.undecided, Undecided::ALL);
    for (field, _) in Undecided::ROWS {
        assert!(settings.choices(field).iter().all(|s| !s.undecided.has(field)), "{field:?}");
        assert!(settings.undecided.has(field));
        settings.step(field, true);
        assert!(!settings.undecided.has(field), "{field:?}");
    }
    settings.leave_to_first_start(Field::Upscaler);
    let open = Undecided::ROWS.map(|(field, _)| settings.undecided.has(field));
    assert_eq!(open, [false, true, true, true]);
    settings.reset(Field::Upscaler);
    assert!(!settings.undecided.has(Field::Upscaler), "Del in the game's menu is a choice");
    // 5120x2880 chosen before the upscaler is kept.
    let read = file::parse("internal_resolution = 2880p\nupscaler = first_start\n").unwrap();
    assert_eq!((read.internal, read.undecided.has(Field::Upscaler)), (P2880, true));
    assert!(file::parse("fps_cap = first_start\n").is_err());
}
