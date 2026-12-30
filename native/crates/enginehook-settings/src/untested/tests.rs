use super::*;
use crate::effects::Effect;
use crate::knobs::{self, KNOB_COUNT};
use crate::model::{Field, FpsCap, InternalResolution, Upscaler};
use crate::profiles::{RUNNING, shipped};

fn index(key: &str) -> usize {
    knobs::by_key(key).unwrap_or_else(|| panic!("no row {key}"))
}

/// The choice of row `key` that is stored as `bits`.
fn choice(key: &str, bits: u32) -> Option<u8> {
    Some(KNOBS[index(key)].kind.choice_of_bits(bits).unwrap())
}

#[test]
fn the_ports_own_settings_are_no_untested_graphics() {
    assert_eq!(Settings::default().untested(), None);
    assert_eq!(Settings::before_first_start().untested(), None);
    let mut own = Settings {
        internal: InternalResolution::P2160,
        upscaler: Upscaler::Temporal,
        render_scale: 50,
        fps_cap: FpsCap::Uncapped,
        ..Settings::default()
    };
    own.effects.set(Effect::ALL[0], !own.effects.on(Effect::ALL[0]));
    for field in [Field::Present, Field::TextureDetail, Field::Language, Field::PerfOverlay, Field::Subtitles] {
        own.step(field, true);
    }
    own.fixes = crate::fixes::Fixes::NONE;
    assert_eq!(own.untested(), None);
}

#[test]
fn a_preset_counts_by_what_it_changes_and_is_named() {
    let of = |profile| {
        let mut settings = Settings::default();
        settings.set_profile(profile);
        settings.untested()
    };
    assert_eq!(of(RUNNING), None);
    for profile in Profile::ALL.into_iter().filter(|profile| *profile != RUNNING) {
        let differs = profile.choices().into_iter().any(|(index, choice)| {
            choice.and_then(|choice| KNOBS[index].kind.bits(choice)).is_some_and(|bits| Some(bits) != shipped(index))
        });
        assert_eq!(of(profile).map(|untested| untested.preset), differs.then_some(Some(profile)), "{profile:?}");
    }
    assert!(of(Profile::Ps5Pro).is_some_and(|untested| untested.told().starts_with("preset=ps5-pro rows=")));
}

#[test]
fn a_row_counts_by_its_value_in_force() {
    let mut settings = Settings::default();
    // By hand to what the title ships: by its preset, by the row's own
    // default, by the note of the choice.
    let (hair, far, distance) = (index("hair"), index("rt_far_lights"), index("texture_distance"));
    settings.title[hair] = choice("hair", shipped(hair).unwrap());
    settings.title[far] = choice("rt_far_lights", KNOBS[far].own.unwrap());
    settings.title[distance] = choice("texture_distance", 1f32.to_bits());
    assert_eq!(settings.untested(), None);
    // Another value, and a row whose default no table names.
    let (gi, decals) = (index("global_illumination"), index("decals"));
    settings.title[gi] = Some(3);
    settings.title[decals] = Some(0);
    let untested = settings.untested().unwrap();
    assert_eq!(untested, Untested { rows: vec![gi, decals], preset: None });
    assert_eq!(untested.told(), "preset=none rows=global_illumination decals");
    // Back: only those rows, and nothing of the port's.
    settings.internal = InternalResolution::P2160;
    let mut back = settings.clone();
    back.leave_untested();
    settings.title[gi] = None;
    settings.title[decals] = None;
    assert_eq!((back.untested(), &back), (None, &settings));
    // A row this version does nothing with.
    let idle = (0..KNOB_COUNT).find(|index| !KNOBS[*index].state.adjustable()).unwrap();
    back.title[idle] = Some(0);
    assert_eq!(back.untested(), None);
}
