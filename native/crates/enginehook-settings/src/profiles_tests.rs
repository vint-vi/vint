//! The real table: its shape, and what a choice of console does with it.

use super::*;
use crate::file::{self, FileError};
use crate::knobs::{self, CUSTOM_LEVEL, KNOB_COUNT, Kind, State};
use crate::model::{Applies, FpsCap, InternalResolution};

fn index(key: &str) -> usize {
    knobs::by_key(key).expect("a row")
}

#[test]
fn every_table_row_names_a_setting_once_with_values_of_its_kind() {
    let mut seen = [false; KNOB_COUNT];
    for (key, values) in table::ROWS {
        let at = index(key);
        assert!(!std::mem::replace(&mut seen[at], true), "{key}: twice");
        let knob = &KNOBS[at];
        assert!(values.iter().any(Option::is_some), "{key}: no console names it");
        for (profile, bits) in Profile::ALL.into_iter().zip(values) {
            assert_eq!(value(profile, at), *bits, "{key}");
            let Some(bits) = *bits else { continue };
            let fits = match knob.kind {
                Kind::Level | Kind::LevelToHigh => bits <= CUSTOM_LEVEL,
                Kind::Switch => bits <= 1,
                // A row that cannot be set may have no choices to hold it.
                Kind::Choices(_) => !knob.state.adjustable() || knob.kind.choice_of_bits(bits).is_some(),
            };
            assert!(fits, "{profile:?} {key}: {bits}");
        }
    }
    assert_eq!(seen.iter().filter(|s| **s).count(), table::ROWS.len());
}

#[test]
fn the_four_consoles_are_complete() {
    // Every row is named by all four, but for these that only some name.
    let partial = [
        "water_tessellation",
        "rt_sun",
        "grass_distance",
        "motion_blur_strength",
        "rt_local",
        "rt_far_lights",
        "mip_bias",
        "ui_overlay",
    ];
    for (key, values) in table::ROWS {
        assert_eq!(values.iter().all(Option::is_some), !partial.contains(key), "{key}");
    }
}

#[test]
fn every_console_sets_every_row_it_can_and_nothing_else() {
    for profile in Profile::ALL {
        let before = Settings { fps_cap: FpsCap::whole(120), internal: InternalResolution::P2160, ..Settings::default() };
        let mut settings = before.clone();
        let left = settings.set_profile(profile);
        assert_eq!(settings.profile(), Some(profile));
        for (i, knob) in KNOBS.iter().enumerate() {
            let named = profile.preset(i);
            let set = settings.title[i].and_then(|c| knob.kind.bits(c));
            if knob.state.adjustable() && !left.contains(&i) {
                assert_eq!(set, named, "{profile:?} {}", knob.key);
            } else {
                assert_eq!(set, None, "{profile:?} {}", knob.key);
            }
            assert!(!(left.contains(&i) && matches!(knob.state, State::Elsewhere(..))), "{}: ours, not a failure", knob.key);
        }
        assert!(left.contains(&index("volumetrics")), "named, and nothing reads it");
        let rest = Settings { title: before.title, console_profile: None, ..settings.clone() };
        assert_eq!(rest, before, "resolution, frame cap and the rest stay");
        // What reaches the title is what the rows hold, by the same two ways.
        let live = knobs::TitleRequest::of(&settings.title).stores.len();
        let start = knobs::start_stores(&settings.title, |_| None).len();
        let at_start_own = (KNOBS.iter().enumerate())
            .filter(|(i, k)| k.applies == Applies::NextLaunch && k.own.is_some() && settings.title[*i].is_none());
        assert_eq!(live + start, settings.title.iter().flatten().count() + at_start_own.count());
        assert_eq!(file::parse(&file::render(&settings)), Ok(settings));
    }
}

#[test]
fn two_consoles_with_the_same_values_keep_their_names() {
    let mut settings = Settings::default();
    for profile in [Profile::Ps5, Profile::SeriesX, Profile::Ps5] {
        settings.set_profile(profile);
        assert_eq!(settings.profile(), Some(profile));
    }
    settings.console_profile = None;
    assert_eq!(settings.profile(), Some(Profile::SeriesX), "the title's own console first");
}

#[test]
fn a_change_by_hand_is_custom_and_the_titles_own_is_series_x() {
    let mut settings = Settings::default();
    assert_eq!(settings.profile(), Some(RUNNING), "nothing chosen is what the title ships here");
    settings.set_profile(Profile::Ps5Pro);
    let hair = index("hair");
    settings.title[hair] = Some(0);
    assert_eq!(settings.profile(), None);
    settings.title[hair] = Some(2);
    assert_eq!(settings.profile(), Some(Profile::Ps5Pro), "back as it was");
    settings.title[index("rt_local")] = None;
    assert_eq!(settings.profile(), None, "a row this console names and the title's own does not");
    settings.set_profile(Profile::SeriesS);
    assert_eq!(settings.title[index("rt_local")], None, "a row the console does not name goes back");
    settings.fps_cap = FpsCap::Uncapped;
    assert_eq!(settings.profile(), Some(Profile::SeriesS), "the port's own settings are not part of it");
}

#[test]
fn a_member_the_title_saves_goes_back_to_what_it_ships() {
    let row = index("hd_vehicles");
    assert_eq!((KNOBS[row].applies, KNOBS[row].own), (Applies::NextLaunch, None));
    let stores = knobs::start_stores(&Settings::default().title, shipped);
    let asked = |key: &str| stores.iter().find(|s| s.offset == KNOBS[index(key)].offset).map(|s| s.value);
    assert_eq!(asked("hd_vehicles"), shipped(row));
    assert_eq!(asked(knobs::VARIABLE_RATE_SHADING), Some(0), "the row's own value first");
    assert_eq!(asked("hair_memory"), None, "the title never saves a level");
}

/// The title keeps every member but the levels in its own settings file: one
/// with no value to go back to would stay at an old choice for good.
#[test]
fn every_start_member_the_title_saves_has_a_value_to_go_back_to() {
    let stores = knobs::start_stores(&Settings::default().title, shipped);
    for knob in KNOBS.iter().filter(|k| k.applies == Applies::NextLaunch && k.state.adjustable() && !k.kind.is_level()) {
        assert!(stores.iter().any(|s| s.offset == knob.offset), "{}", knob.key);
    }
    let asked = |key: &str| stores.iter().find(|s| s.offset == KNOBS[index(key)].offset).map(|s| s.value);
    assert_eq!((asked("rt_moving_things"), asked("rt_far_lights")), (Some(1), Some(0)));
    assert_eq!((asked("mip_bias"), asked("lens_flare_size")), (Some(0), Some(2)));
}

#[test]
fn the_file_keeps_the_name_and_refuses_another() {
    let read = file::parse("console_profile = ps5-pro").expect("a console");
    assert_eq!(read.console_profile, Some(Profile::Ps5Pro));
    assert_eq!(file::parse("console_profile = none"), Ok(Settings::default()));
    assert!(matches!(file::parse("console_profile = ps4"), Err(FileError::BadValue { line: 1, .. })));
}

// VINT, 2026-12-30. Applying a launcher preset must survive F10 edits and saving.
#[test]
fn vint_profile_applies_rows_once_and_leaves_later_overrides_alone() {
    for profile in Profile::ALL {
        let mut expected = Settings::default();
        expected.set_profile(profile);
        let read = file::parse(&format!("vint_profile = {}", profile.key())).unwrap();
        assert_eq!(read, expected);
    }
    let name_only = file::parse("console_profile = ps5-pro").unwrap();
    assert_eq!(name_only.title, Settings::default().title);
    let custom = file::parse("vint_profile = ps5-pro\ntitle.hair = title").unwrap();
    assert_eq!(custom.title[index("hair")], None);
    assert_eq!(custom.console_profile, Some(Profile::Ps5Pro));
    let saved = file::render(&custom);
    assert!(!saved.contains("vint_profile"));
    assert_eq!(file::parse(&saved), Ok(custom));
    assert!(matches!(file::parse("vint_profile = bad"), Err(FileError::BadValue { line: 1, .. })));
}

// VINT, 2026-12-30. Align shared choices, retain native-only rows and
// upgrade an expanded PS5 Pro file without overwriting custom F10 choices.
#[test]
fn ps5_pro_uses_shared_choices_and_preserves_the_shipped_table() {
    let settings = file::parse("vint_profile = ps5-pro").unwrap();
    assert_eq!(settings.profile(), Some(Profile::Ps5Pro));
    let mut shared = [false; KNOB_COUNT];
    for &(vint, native, wanted) in ps5_pro::PROFILE {
        if native.is_empty() {
            continue;
        }
        let i = index(native);
        assert!(!std::mem::replace(&mut shared[i], true), "{vint} maps to {native} twice");
        let choice = settings.title[i].unwrap_or_else(|| panic!("{vint} did not set {native}"));
        let expected = match native {
            "decoration_size" => "full",
            "screen_space_sun" => "1",
            _ => wanted,
        };
        assert_eq!(KNOBS[i].kind.file_value(choice).as_deref(), Some(expected), "{vint} -> {native}");
    }
    assert_eq!(shared.iter().filter(|&&mapped| mapped).count(), 42);
    for (i, knob) in KNOBS.iter().enumerate() {
        if knob.state.adjustable() && !shared[i] {
            assert_eq!(settings.title[i], legacy_ps5_pro_choice(i), "native-only {}", knob.key);
        }
    }
    for key in ["rt_sun", "rt_local", "sun_cascades", "particles", "reflections", "texture_streaming"] {
        assert_eq!(settings.title[index(key)], Some(2), "{key} should use High");
    }
    assert_eq!(legacy_ps5_pro_choice(index("sun_cascades")), Some(0));
    assert_eq!(shipped(index("rt_sun")), None);
}

#[test]
fn inheriting_all_old_ps5_pro_defaults_matches_a_fresh_selection() {
    let mut old = Settings { console_profile: Some(Profile::Ps5Pro), ..Settings::default() };
    for (i, knob) in KNOBS.iter().enumerate().filter(|(_, k)| k.state.adjustable()) {
        old.title[i] = value(Profile::Ps5Pro, i).and_then(|bits| knob.kind.choice_of_bits(bits));
    }
    let saved = file::render(&old);
    assert_eq!(file::parse(&saved), Ok(old), "ordinary F10 files stay unchanged");
    let rows = saved.lines().filter(|line| line.starts_with("title.")).collect::<Vec<_>>().join("\n");
    let migrated = file::parse(&format!("vint_profile = ps5-pro\nvint_inherit = ps5-pro\n{rows}")).unwrap();
    assert_eq!(migrated, file::parse("vint_profile = ps5-pro").unwrap());
    let saved = file::render(&migrated);
    assert!(!saved.contains("vint_inherit"));
    assert_eq!(file::parse(&saved), Ok(migrated));
}

#[test]
fn migration_distinguishes_pinned_launcher_values_and_custom_f10_edits() {
    let settings = file::parse(
        "vint_profile = ps5-pro\n\
         title.sun_cascades = low\n\
         vint_inherit = ps5-pro\n\
         title.lighting = medium\n\
         title.reflections = medium\n\
         title.particles = title\n\
         title.texture_upgrades = title\n\
         title.decals = low",
    ).unwrap();
    let row = |key: &str| settings.title[index(key)];
    assert_eq!(row("sun_cascades"), Some(0), "launcher pin equal to the old default");
    assert_eq!(row("lighting"), Some(2), "old Medium default upgrades to High");
    assert_eq!(row("reflections"), Some(1), "a custom level");
    assert_eq!(row("particles"), None, "title was explicitly chosen over Medium");
    assert_eq!(row("texture_upgrades"), KNOBS[index("texture_upgrades")].kind.parse("20"));
    assert_eq!(row("decals"), Some(0), "a choice on a previously unspecified row");
    assert_eq!(settings.profile(), None);
    assert_eq!(file::parse(&file::render(&settings)), Ok(settings));
    for bad in [
        "vint_inherit = ps5-pro",
        "console_profile = ps5-pro\nvint_inherit = ps5-pro",
        "vint_profile = series-x\nvint_inherit = ps5-pro",
        "vint_profile = ps5-pro\nvint_inherit = ps5",
    ] {
        assert!(matches!(file::parse(bad), Err(FileError::BadValue { .. })), "{bad}");
    }
}
