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
    // The PS5 Pro overlay changes the actual title block, leaves explicit
    // choices intact, and disappears when the same file loads on Series X.
    // The first four values were saved while DLSS and Reflex were options.
    let ini = "[picture]\nupscaler = dlss\nframe_generator = dlss\nframe_generation = off\nreflex = boost\nframe_rate = 117\nhdr_ui_white = 180\nhdr_tonemap = psychov\n[untested]\nlighting_quality = medium\nbvh_quality = default\n";
    fs::write(&first, ini).unwrap();
    let block = |pro| {
        settings::load_profile(first.clone(), pro);
        let mut bytes = [0u8; vint_game::settings::BLOCK_SIZE];
        // SAFETY: exclusive access to a complete settings block.
        unsafe { settings::applying(bytes.as_mut_ptr()) };
        bytes
    };
    let pro = block(true);
    assert_eq!(vint_gpu::hdr::paper_white(), 180.);
    assert_eq!(u32::from_le_bytes(pro[0x660..0x664].try_into().unwrap()), 117);
    assert_eq!(pro[0x4b4], 1); // lighting override
    assert_eq!(pro[0x4bc], 2); // mirrors high
    assert_eq!(pro[0x4f8], 3); // BVH ultra
    assert_eq!(pro[0x588], 2); // shared high RT sun shadows
    assert_eq!(pro[0x58c], 2); // shared high RT local shadows
    assert_eq!(f32::from_le_bytes(pro[0x570..0x574].try_into().unwrap()), 16.0);
    assert_eq!(f32::from_le_bytes(pro[0x574..0x578].try_into().unwrap()), 1.5);
    let stock = block(false);
    assert_eq!(vint_gpu::hdr::paper_white(), 180.);
    assert_eq!(stock[0x4b4], 1);
    assert_eq!(stock[0x4bc], 0);
    assert_eq!(stock[0x4f8], 0);
    assert_eq!(&stock[0x588..0x590], &[0; 8]);
    assert_eq!(fs::read_to_string(&first).unwrap(), ini);
    assert_eq!(vint_gpu::upscale::asked_upscaler_now(), None);

    settings::load(first.clone());
    assert_eq!(padcfg::layout(), 2);
    assert_eq!(padcfg::bound(2), 3);
    assert_eq!(padcfg::bound(3), 2);
    assert_eq!(padcfg::vibration(), 75);
    assert_eq!(padcfg::dead_zone(), 20);
    assert_eq!(perf::items() & bit, 0);

    // Back from Picture opens Experiments. A confirmed live change
    // survives a reload and remains idle without an eligible swap chain.
    for key in [
        TOGGLE, PREV_PAGE, CONFIRM, RIGHT, RIGHT, CONFIRM, TOGGLE,
    ] {
        press(key);
    }
    assert_eq!(vint_gpu::framegen::reserve_status(), Some(false));
    assert!(fs::read_to_string(&first).unwrap().contains("fg_reserve = on"));
    settings::load(first.clone());
    assert_eq!(vint_gpu::framegen::reserve_status(), Some(false));
    // Picture -> Experiments -> Pad -> Vibration.
    for key in [
        TOGGLE, PREV_PAGE, PREV_PAGE, DOWN, DOWN, CONFIRM, RIGHT, CONFIRM, TOGGLE,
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
    // Picture -> Experiments -> Pad -> HUD -> first item. The first profile stays intact.
    for key in [
        TOGGLE, PREV_PAGE, PREV_PAGE, PREV_PAGE, DOWN, DOWN, DOWN, CONFIRM, TOGGLE,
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
