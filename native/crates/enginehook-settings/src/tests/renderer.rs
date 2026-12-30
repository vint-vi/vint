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
