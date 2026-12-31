//! The tuning's texts, its change, AMD's lists and the Linux files; no device.

use super::adl::{Chill, Range, SENSORS, Sensed, Target, limits, sensed, settings};

#[test]
fn a_sensor_counts_only_where_the_card_has_it() {
    let mut sensors = [[0; 2]; SENSORS];
    (sensors[73], sensors[19]) = ([0, 300], [0, 97]);
    assert_eq!(sensed(&sensors), Sensed::default());
    (sensors[73], sensors[19]) = ([1, 300], [1, 97]);
    assert_eq!(sensed(&sensors), Sensed { watts: Some(300), busy: Some(97) });
    // No power is no figure, no load is an idle card.
    (sensors[73], sensors[19]) = ([1, 0], [1, 0]);
    assert_eq!(sensed(&sensors), Sensed { watts: None, busy: Some(0) });
    (sensors[73], sensors[19]) = ([1, -1], [1, 101]);
    assert_eq!(sensed(&sensors), Sensed::default());
}
use super::*;

fn set(value: i64, default: i64) -> Option<Setting> {
    Some(Setting { value, default: Some(default) })
}

/// The ranges and values an RX 7900 XTX gave with a tuning set.
fn tuned() -> Tuning {
    let mut ranges = vec![Range { feature: 0, least: 0, most: 0, default: 0 }; 77];
    let mut current = vec![0; 76];
    let settings_of_the_card =
        [(0, 1, 500, 5000, 3005, 3100), (1, 1, 500, 5000, 500, 500), (8, 4, 2500, 3000, 2500, 2500), (9, 8, -10, 15, 0, 0), (14, 256, 0, 1, 0, 0), (37, 131_072, 700, 1150, 1150, 1025)];
    for (id, feature, least, most, default, value) in settings_of_the_card {
        ranges[id] = Range { feature, least, most, default };
        current[id] = value;
    }
    settings(&ranges, &current).expect("settings")
}

#[test]
fn the_tuning_names_the_default_where_it_differs() {
    assert_eq!(
        words(&tuned()),
        "core minimum 500 MHz, core maximum 3100 MHz (default 3005), voltage 1025 mV (default 1150), memory maximum 2500 MHz, \
         memory timing level 0, power limit +0 %"
    );
    let mut plain = tuned();
    (plain[row::CORE_MOST], plain[row::VOLTAGE]) = (set(3005, 3005), set(1150, 1150));
    assert!(words(&plain).ends_with("power limit +0 %; all at the default"), "{}", words(&plain));
    assert_eq!(report_text(Some(plain), 34_900), format!("tuning set (read 34 s ago): {}", words(&plain)));
    assert_eq!(report_text(None, 5), "tuning: not told");
}

#[test]
fn only_a_frame_limit_that_is_on_is_told() {
    let chill = Chill { on: 1, least: 60, most: 144, range: [30, 1000], ..Chill::default() };
    let target = Target { on: 1, fps: 120, least: 15, most: 1000, ..Target::default() };
    assert_eq!(limits(Some(chill), Some(target)).as_deref(), Some("Radeon Chill 60 to 144 fps and Frame Rate Target Control 120 fps"));
    assert_eq!(limits(Some(Chill { on: 0, ..chill }), Some(Target { on: 0, ..target })), None);
    assert_eq!(limits(Some(Chill { most: 0, ..chill }), Some(Target { fps: 5000, ..target })), None, "no limit a panel can set");
    assert_eq!(limits(None, None), None);
    assert_eq!((size_of::<Chill>(), size_of::<Target>()), (28, 24), "the public header's");
}

#[test]
fn a_change_says_old_and_new() {
    let mut reset = tuned();
    (reset[row::CORE_MOST], reset[row::VOLTAGE]) = (set(3005, 3005), None);
    assert_eq!(changes(&tuned(), &tuned()), None);
    assert_eq!(changes(&tuned(), &reset).as_deref(), Some("core maximum was 3100 MHz, now 3005 MHz, voltage was 1025 mV, now not told"));
}

/// The one test that writes the kept tuning.
#[test]
fn the_last_answer_stays_and_only_a_change_is_a_line() {
    assert_eq!(keep(Some(tuned())), None, "the first is the start line's");
    assert_eq!(keep(None), None);
    assert_eq!(KEPT.last().map(unpacked), Some(tuned()));
    let mut other = tuned();
    other[row::POWER_SHARE] = set(-10, 0);
    let line = keep(Some(other)).expect("a change");
    assert!(line.starts_with("the card's tuning changed while the game runs: power limit was +0 %, now -10 %; set now: core minimum 500 MHz"), "{line}");
    assert_eq!(KEPT.last().map(unpacked), Some(other), "a negative value and its default come back");
}

#[test]
fn a_range_below_zero_is_an_offset_and_an_absent_setting_is_left_out() {
    let mut ranges = vec![Range { feature: 0, least: 0, most: 0, default: 0 }; 38];
    ranges[0] = Range { feature: 1, least: -500, most: 1000, default: 0 };
    ranges[37] = Range { feature: 131_072, least: -200, most: 0, default: 0 };
    let mut current = vec![0; 38];
    (current[0], current[37]) = (100, -50);
    let told = settings(&ranges, &current).expect("settings");
    assert_eq!(words(&told), "core offset +100 MHz (default +0), voltage offset -50 mV (default +0)");
    assert_eq!(settings(&ranges, &[]), None);
    assert_eq!(settings(&[], &current), None);
}

#[test]
fn the_linux_files_tell_the_tuning_and_the_power_limit() {
    let folder = std::env::temp_dir().join(format!("eh-card-tuning-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    assert_eq!(linux(&folder, &folder), None);
    std::fs::write(folder.join("power1_cap"), "300000000\n").unwrap();
    std::fs::write(folder.join("power1_cap_default"), "339000000\n").unwrap();
    assert_eq!(words(&linux(&folder, &folder).unwrap()), "power limit 300.0 W (default 339.0)");
    let table = "OD_SCLK:\n0: 500Mhz\n1: 2800Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1249MHz\nOD_VDDGFX_OFFSET:\n-50mV\n\
                 OD_RANGE:\nSCLK:     500Mhz       5000Mhz\nMCLK:      97Mhz       1500Mhz\nVDDGFX_OFFSET:    -450mv          0mv\n";
    std::fs::write(folder.join("pp_od_clk_voltage"), table).unwrap();
    assert_eq!(
        words(&linux(&folder, &folder).unwrap()),
        "core minimum 500 MHz, core maximum 2800 MHz, voltage offset -50 mV (default +0), memory maximum 1249 MHz, power limit 300.0 W (default 339.0)"
    );
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(words(&linux_table("OD_SCLK_OFFSET:\n-25Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1258MHz\n")), "core offset -25 MHz (default +0), memory maximum 1258 MHz");
}
