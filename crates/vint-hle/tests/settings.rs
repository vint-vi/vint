//! These preferences belong to the whole process. A separate test binary
//! keeps the real public load and menu paths independent of unit-test state.

use std::fs;
use std::path::PathBuf;

use vint_gpu::overlay::perf;
use vint_hle::modules::gameinput::padcfg;
use vint_hle::settings::{self, CONFIRM, DOWN, PREV_PAGE, RIGHT, TOGGLE};

struct Profiles(PathBuf);

impl Drop for Profiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn press(key: u32) {
    settings::input(key, true);
    settings::input(0, false);
}

#[test]
fn pad_and_hud_changes_follow_the_loaded_settings_file() {
    let path = std::env::temp_dir().join(format!("vint-preferences-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let profiles = Profiles(path);
    let first = profiles.0.join("first/settings.ini");
    let second = profiles.0.join("second/settings.ini");
    fs::create_dir(first.parent().unwrap()).unwrap();
    let (item, bit, _) = perf::ITEMS[0];
    fs::write(
        first.with_file_name("pad.ini"),
        "\u{feff}layout = playstation\nx=y\ny=x\nvibration=75% ; custom\ndead_zone=20%\n",
    )
    .unwrap();
    fs::write(
        first.with_file_name("hud.ini"),
        format!("\u{feff}{item} = off # hide\n"),
    )
    .unwrap();
    settings::load(first.clone());
    assert_eq!(padcfg::layout(), 2);
    assert_eq!(padcfg::bound(2), 3);
    assert_eq!(padcfg::bound(3), 2);
    assert_eq!(padcfg::vibration(), 75);
    assert_eq!(padcfg::dead_zone(), 20);
    assert_eq!(perf::items() & bit, 0);

    // Picture -> Pad -> Vibration. A confirmed edit survives a reload.
    for key in [
        TOGGLE, PREV_PAGE, DOWN, DOWN, CONFIRM, RIGHT, CONFIRM, TOGGLE,
    ] {
        press(key);
    }
    assert_eq!(padcfg::vibration(), 100);
    settings::load(first.clone());
    assert_eq!(padcfg::vibration(), 100);
    assert_eq!(padcfg::bound(2), 3);

    press(TOGGLE);
    assert!(settings::is_open());
    settings::load(second.clone());
    assert!(!settings::is_open());
    assert!(!settings::menu_open());
    assert_eq!(padcfg::layout(), 0);
    assert_eq!(padcfg::bound(2), 2);
    assert_eq!(padcfg::dead_zone(), 0);
    assert_ne!(perf::items() & bit, 0);
    // Picture -> Pad -> HUD -> first item. The first profile stays intact.
    for key in [
        TOGGLE, PREV_PAGE, PREV_PAGE, DOWN, DOWN, DOWN, CONFIRM, TOGGLE,
    ] {
        press(key);
    }
    assert_eq!(perf::items() & bit, 0);
    padcfg::set_vibration(125);
    padcfg::save().unwrap();
    assert!(second.with_file_name("hud.ini").exists());
    assert!(second.with_file_name("pad.ini").exists());
    settings::load(first);
    assert_eq!(padcfg::vibration(), 100);
    assert_eq!(padcfg::dead_zone(), 20);
    settings::load(second);
    assert_eq!(padcfg::vibration(), 125);
    assert_eq!(perf::items() & bit, 0);
}
