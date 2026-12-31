// VINT, 2026-12-30. Launcher setting round trips.
use crate::file;

#[test]
fn launcher_pacing_and_masks_survive_f10_saves_and_reject_typos() {
    use crate::model::{FramePacing, FsrMasks};
    let old = file::parse("fps_cap = 59.94\n").unwrap();
    assert_eq!(old.frame_pacing, FramePacing::EngineHook);
    assert_eq!(old.fsr_masks, FsrMasks::Off);
    for pacing in FramePacing::ALL {
        for masks in FsrMasks::ALL {
            let text = format!("frame_pacing = {}\nfsr_masks = {}\nfps_cap = 59.94", pacing.key(), masks.key());
            let settings = file::parse(&text).unwrap();
            assert_eq!((settings.frame_pacing, settings.fsr_masks, settings.fps_cap), (pacing, masks, old.fps_cap));
            assert_eq!(file::parse(&file::render(&settings)).unwrap(), settings);
        }
    }
    for bad in ["frame_pacing = fast", "fsr_masks = all", "frame_pacing = smooth\nframe_pacing = immediate"] {
        assert!(file::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn generated_frames_and_reflections_are_independent_opt_ins() {
    use crate::model::RayScope;
    let old = file::parse("fps_cap = 120").unwrap();
    assert_eq!(old.fsr_sharpness, None);
    assert!(!old.frame_generation && !old.ray_regeneration && !old.ray_raw && !old.ray_full && !old.ray_rough);
    for scope in RayScope::ALL {
        for value in [0, 10, 100] {
            let settings = file::parse(&format!("frame_generation = fsr-2x\nray_scope = {}\nfsr_sharpness = {value}", scope.key())).unwrap();
            assert!(settings.frame_generation && !settings.ray_regeneration);
            assert_eq!((settings.ray_scope, settings.fsr_sharpness), (scope, Some(value)));
            assert_eq!(file::parse(&file::render(&settings)).unwrap(), settings);
        }
    }
    let ray = file::parse("ray_regeneration = on\nray_raw = on\nray_full = on\nray_rough = on").unwrap();
    assert!(!ray.frame_generation && ray.ray_regeneration && ray.ray_raw && ray.ray_full && ray.ray_rough);
    assert_eq!(file::parse(&file::render(&ray)).unwrap(), ray);
    for bad in ["frame_generation = 3x", "ray_scope = everything", "ray_raw = yes", "fsr_sharpness = 101"] {
        assert!(file::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn hdr_controls_round_trip_with_foreign_profiles_and_independent_frame_generation() {
    use crate::model::HdrMapper;
    for mapper in HdrMapper::ALL {
        for peak in ["auto", "200", "1000", "10000"] {
            let text = format!("hdr = on\nhdr_tonemap = {}\nhdr_peak = {peak}\nhdr_game_white = 240\nhdr_ui_white = 120\nframe_generation = fsr-2x", mapper.key());
            let s = file::parse(&text).unwrap();
            assert!(s.hdr && s.frame_generation);
            assert_eq!((s.hdr_mapper, s.hdr_peak, s.hdr_game_white, s.hdr_ui_white), (mapper, peak.parse().ok(), 240, 120));
            assert_eq!(file::parse(&file::render(&s)).unwrap(), s);
        }
    }
    for bad in ["hdr_peak = 0", "hdr_peak = 10001", "hdr_game_white = 75", "hdr_ui_white = 501", "hdr_tonemap = none"] {
        assert!(file::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn launch_overrides_preserve_legacy_defaults_and_round_trip() {
    use crate::model::{DynamicWeather, TextureBias, WeatherVariance};
    let old = file::parse("fps_cap = 60").unwrap();
    assert_eq!((old.texture_filter, old.texture_bias), (0, TextureBias::Console));
    assert_eq!((old.dynamic_weather, old.overlay_blur), (DynamicWeather::Off, false));
    for (wire, floor) in [("game", 0), ("2", 2), ("4", 4), ("8", 8), ("16", 16)] {
        for bias in TextureBias::ALL {
            let text = format!("texture_filter = {wire}\ntexture_bias = {}", bias.key());
            let settings = file::parse(&text).unwrap();
            assert_eq!((settings.texture_filter, settings.texture_bias), (floor, bias));
            assert_eq!(file::parse(&file::render(&settings)).unwrap(), settings);
        }
    }
    for mode in DynamicWeather::ALL {
        for level in WeatherVariance::ALL {
            let text = format!("dynamic_weather = {}\nweather_variance = {}\nfix_weather = off\nfix_dry_rain = on\noverlay_blur = on", mode.key(), level.key());
            let settings = file::parse(&text).unwrap();
            assert_eq!((settings.dynamic_weather, settings.weather_variance), (mode, level));
            assert!(settings.overlay_blur && settings.fixes.on(crate::fixes::Fix::DryRain));
            assert_eq!(file::parse(&file::render(&settings)).unwrap(), settings);
        }
    }
    for bad in ["texture_filter = 5", "texture_bias = high", "dynamic_weather = true", "weather_variance = all", "overlay_blur = 2"] {
        assert!(file::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn direct_is_the_default_before_and_after_display_detection() {
    // VINT, 2026-12-31. First launch and an omitted key must agree.
    use crate::first_start::Found;
    use crate::model::{Settings, StorageMode};
    assert_eq!(StorageMode::default(), StorageMode::Direct);
    for settings in [
        Settings::default(),
        Settings::before_first_start(),
        Settings::first_start(Some((2560, 1440)), Found::Nothing),
        file::parse("").unwrap(),
        file::parse("defaults = 2\nvint_profile = ps5-pro").unwrap(),
    ] {
        assert_eq!(settings.storage_mode, StorageMode::Direct);
        let saved = file::render(&settings);
        assert!(saved.lines().any(|line| line == "storage_mode = direct"));
        assert_eq!(file::parse(&saved).unwrap().storage_mode, StorageMode::Direct);
    }
}

#[test]
fn explicit_and_legacy_storage_choices_survive_profiles_and_f10_saves() {
    use crate::model::StorageMode::{Direct, Full, Selective};
    for (legacy, mode) in [("on", Selective), ("off", Full)] {
        let old = format!("compact_cache = {legacy}");
        for text in [old.clone(), format!("{old}\nvint_profile = ps5-pro"), format!("vint_profile = ps5-pro\n{old}")] {
            let settings = file::parse(&text).unwrap();
            assert_eq!(settings.storage_mode, mode);
            let saved = file::render(&settings);
            assert!(!saved.contains("compact_cache"));
            assert_eq!(file::parse(&saved).unwrap().storage_mode, mode);
        }
    }
    for mode in [Direct, Selective, Full] {
        let key = format!("storage_mode = {}", mode.key());
        for text in [
            key.clone(),
            format!("compact_cache = off\n{key}"),
            format!("compact_cache = on\n{key}"),
            format!("{key}\ncompact_cache = off"),
            format!("{key}\ncompact_cache = on"),
            format!("{key}\nvint_profile = ps5-pro\nvint_inherit = ps5-pro"),
        ] {
            let settings = file::parse(&text).unwrap();
            assert_eq!(settings.storage_mode, mode);
            let saved = file::render(&settings);
            assert!(!saved.contains("compact_cache"));
            assert_eq!(file::parse(&saved).unwrap().storage_mode, mode);
        }
    }
    assert!(file::parse("storage_mode = auto").is_err());
    assert!(file::parse("storage_mode = direct\nstorage_mode = full").is_err());
    assert!(file::parse("compact_cache = unknown\n").is_err());
}

#[test]
fn texture_readers_are_local_bounded_and_single_by_default() {
    assert_eq!(file::parse("").unwrap().texture_readers, 1);
    for n in [1, 2, 4, 8] {
        let settings = file::parse(&format!("texture_readers = {n}")).unwrap();
        assert_eq!(settings.texture_readers, n);
        assert_eq!(file::parse(&file::render(&settings)).unwrap(), settings);
    }
    for n in ["0", "3", "-1", "9", "auto"] {
        assert!(file::parse(&format!("texture_readers = {n}")).is_err());
    }
}
