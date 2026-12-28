//! LMB v0.8.1 PS5_PRO_GAME title settings, on the Series X device model.
//! Resolve through the same choices as settings.ini. Leave the file untouched.
use super::{Opt, parse};

const PROFILE: &[(&str, &str)] = &[
    ("lighting_quality", "high"),
    ("particle_quality", "high"),
    ("subsurface_scatter_quality", "high"),
    ("tessellation", "high"),
    ("texture_quality", "high"),
    ("volumetrics_quality", "high"),
    ("water_quality", "high"),
    ("async_compute_enabled", "off"),
    ("damage_models_enabled", "on"),
    ("decal_quality", "high"),
    ("decoration_resolution_shift", "0"),
    ("deepsurface_quality", "high"),
    ("fur_display_quality", "high"),
    ("hair_gpu_memory_budget", "high"),
    ("hair_simulation_quality", "high"),
    ("max_tex_upgrades_per_frame", "20"),
    ("texture_streaming_quality", "high"),
    ("ped_max_texture_quality", "ultra"),
    ("ped_prop_max_texture_quality", "ultra"),
    ("pom_quality", "high"),
    ("shadow_alpha_shadow_quality", "high"),
    ("shadow_alpha_tinted_shadows", "on"),
    ("shadow_grass_shadows", "high"),
    ("shadow_long_shadows", "on"),
    ("shadow_particle_shadows", "on"),
    ("vehicle_max_texture_quality", "ultra"),
    ("vehicle_hd_count", "2"),
    ("volumetrics_lighting_quality", "medium"),
    ("volumetrics_raymarch_resolution_unclamped", "on"),
    ("water_lighting_quality", "high"),
    ("water_simulation_quality", "high"),
    ("water_surface_wave_sim_quality", "high"),
    ("weapon_max_texture_quality", "high"),
    ("map_msaa", "on"),
    ("vrs_enabled", "off"),
    ("timecycle_quality", "medium"),
    ("bvh_quality", "ultra"),
    ("rt_directional_shadows", "low"),
    ("rt_lod_light_shadows", "on"),
    ("rt_dynamic_shadows", "on"),
    ("global_illumination_quality", "high"),
    ("reflection_quality", "high"),
    ("mirror_quality", "high"),
    ("directional_shadow_quality", "high"),
    ("local_shadow_quality", "medium"),
    ("shadow_soft_shadows", "high"),
    ("directional_screen_space_shadow_quality", "2"),
    ("upscaler_mode", "balanced"),
];

pub(super) fn apply(opts: &mut [Opt]) {
    for &(key, value) in PROFILE {
        if let Some(o) = opts
            .iter_mut()
            .find(|o| o.def.key == key && o.wanted.is_none())
        {
            o.wanted = parse(o.def, value).flatten();
        }
    }
}

#[test]
fn all_ps5_pro_values_resolve_and_explicit_choices_win() {
    let mut opts: Vec<_> = super::SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: None,
        })
        .collect();
    apply(&mut opts);
    for &(key, value) in PROFILE {
        let o = opts
            .iter()
            .find(|o| o.def.key == key)
            .unwrap_or_else(|| panic!("{key}"));
        assert!(
            o.wanted.is_some(),
            "{key}={value}: {}",
            super::file::values(o.def)
        );
    }
    assert_eq!(opts.iter().filter(|o| o.wanted.is_some()).count(), 48);
    let i = opts
        .iter()
        .position(|o| o.def.key == "upscaler_mode")
        .unwrap();
    let quality = parse(opts[i].def, "quality").unwrap();
    opts[i].wanted = quality;
    apply(&mut opts);
    assert_eq!(opts[i].wanted, quality);
}
