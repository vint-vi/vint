//! The preset "All quality levels".

use crate::knobs::{self, KNOBS};
use crate::layout;
use crate::model::{Field, Settings};

#[test]
fn the_low_preset_asks_the_smallest_sun_shadow_maps() {
    // Their sides, Low to Ultra: 1536, 1280, 2048, 4096.
    let sun = knobs::by_key(knobs::SUN_CASCADES).unwrap();
    let mut settings = Settings::default();
    for (level, asked) in [(0, 1), (1, 1), (2, 2), (3, 3)] {
        settings.set_preset(Some(level));
        assert_eq!(settings.title[sun], Some(asked), "preset {level}");
        assert_eq!(settings.preset(), Some(Some(level)), "and it is read back as that preset");
        assert!(knobs::preset_members().filter(|&i| i != sun).all(|i| settings.title[i] == Some(KNOBS[i].kind.at_level(level))));
    }
    // The row itself still offers the title's Low.
    assert_eq!(KNOBS[sun].kind.label(0), Some("Low"));
    settings.set_preset(Some(0));
    settings.title[sun] = Some(0);
    assert_eq!(settings.preset(), None, "chosen by hand: Custom");
}

#[test]
fn a_preset_sets_every_quality_level_and_nothing_else() {
    let mut settings = Settings::default();
    assert_eq!(settings.preset(), Some(None));
    settings.step(Field::Preset, true);
    assert_eq!(settings.preset(), Some(Some(0)));
    for (knob, choice) in KNOBS.iter().zip(settings.title) {
        let ordinary = knob.kind.is_level() && knob.state.adjustable() && knob.advanced.is_none();
        assert_eq!(choice.is_some(), ordinary, "{}", knob.key);
    }
    settings.title[0] = Some(3);
    assert_eq!(settings.preset(), None, "mixed");
    assert_eq!(layout::value_text(&settings, Field::Preset), "Custom");
    settings.step(Field::Preset, true);
    assert_eq!(settings.preset(), Some(Some(0)), "Custom steps from the title's own");
    settings.reset(Field::Preset);
    assert!(settings.title.iter().all(Option::is_none));
}
