// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
use super::*;
use std::mem::{offset_of, size_of};

#[test]
fn scope_and_beer_are_independent_of_upscaling() {
    let auto = Settings::new(true, true, true, 0);
    assert_eq!(auto.channels, 5);
    assert!(auto.beer && auto.full && auto.rough);
    assert_eq!(Settings::new(true, true, true, 7).channels, 7);
    for scope in [2, 4, 6, 8] {
        let s = Settings::new(true, true, true, scope);
        assert!(!s.beer && !s.rough && !s.full);
    }
    assert!(!Settings::new(false, true, true, 1).full);
}

#[test]
fn only_the_pinned_denoiser_and_main_view_can_run() {
    assert_eq!(
        select(&[(ID, "FSR Ray Regeneration - 1.2.1".into())]),
        Some(ID)
    );
    assert!(select(&[(ID, "wrong provider".into())]).is_none());
    assert!(select(&[(ID + 1, "FSR Ray Regeneration - 1.2.1".into())]).is_none());
    let frame = Frame::default().next([1712, 960], [2560, 1440], false);
    assert!(frame.reset);
    assert!(compatible([856, 480], [1712, 960], frame.sizes));
    assert!(!compatible([640, 360], [1280, 720], frame.sizes));
    assert!(!frame.next([1712, 960], [2560, 1440], false).reset);
    assert!(frame.next([1712, 960], [2560, 1440], true).reset);
    assert_eq!(history_blend(8, true), (0, 0.));
    assert_eq!(history_blend(7, false), (8, 1.));
}

#[test]
fn embedded_guide_and_resolve_pairs_cover_every_surface_and_beer_mode() {
    let mut unique = std::collections::HashSet::new();
    for (channel, raw, full, rough) in [
        (Surface::Opaque, false, false, false),
        (Surface::Glass, false, false, false),
        (Surface::Water, false, false, false),
        (Surface::Opaque, true, false, false),
        (Surface::Opaque, true, true, false),
        (Surface::Opaque, true, false, true),
        (Surface::Opaque, true, true, true),
    ] {
        let pair = gpu::variants(channel, raw, full, rough);
        for stage in pair {
            assert!(stage.starts_with(b"DXBC"));
        }
        assert_ne!(pair[0], pair[1]);
        assert!(unique.insert(pair));
    }
}

#[test]
fn dx12_denoiser_layout_matches_sdk_2_4_0() {
    assert_eq!(size_of::<Create>(), 40);
    assert_eq!(size_of::<Signal>(), 120);
    assert_eq!(size_of::<DefaultValue>(), 40);
    assert_eq!(size_of::<ConfigureValue>(), 40);
    assert_eq!(offset_of!(ConfigureValue, data), 32);
    let level = 0.0;
    let setting = ConfigureValue::stability(&level);
    assert_eq!(setting.header.kind, 0x50021);
    assert_eq!(setting.key, 2);
    assert_eq!(setting.count, 1);
    assert_eq!(setting.data, &level as *const f32);
    assert_eq!(size_of::<Dispatch>(), 448);
    assert_eq!(offset_of!(Dispatch, linear_depth), 24);
    assert_eq!(offset_of!(Dispatch, normals), 120);
    assert_eq!(offset_of!(Dispatch, specular_albedo), 168);
    assert_eq!(offset_of!(Dispatch, motion_scale), 264);
    assert_eq!(offset_of!(Dispatch, view), 296);
    assert_eq!(offset_of!(Dispatch, projection), 360);
    assert_eq!(offset_of!(Dispatch, bounds), 424);
    assert_eq!(offset_of!(Dispatch, render_size), 432);
    assert_eq!(offset_of!(Dispatch, flags), 444);
}

#[test]
fn skip_reporting_distinguishes_tile_alignment_and_ignores_reset_markers() {
    let output = [2560, 1440];
    let mut frame = Frame::default();
    let mut reports = Vec::new();
    for _ in 1..=3601 {
        frame = frame.next([1505, 847], output, false);
        if report_due(frame) {
            reports.push(frame.id);
            assert!(!compatible([752, 423], [1505, 847], frame.sizes));
            assert!(!report_due(Frame {
                sizes: [0; 4],
                ..frame
            }));
        }
    }
    assert_eq!(reports, [120, 1800, 3600]);
    let aligned = frame.next([1504, 848], output, false);
    assert!(compatible([752, 424], [1504, 848], aligned.sizes));
}

#[test]
fn skip_reporting_retains_registration_and_clears_sample_activity() {
    let activity = Activity::default();
    let why = || skip_reason(activity.take()).unwrap();
    assert_eq!(why(), "no recognised producer pipeline");
    activity.mark(REGISTERED);
    activity.mark(HEAP_MISSING);
    assert!(why().contains("heap"));
    assert_eq!(activity.take(), REGISTERED);
    activity.mark(PRODUCER);
    assert!(why().contains("producer seen"));
    activity.mark(RECORDED);
    assert!(why().contains("lighting draw"));
    activity.mark(BOUND);
    assert!(skip_reason(activity.take()).is_none());
    assert!(why().contains("direct dispatch"));
}
