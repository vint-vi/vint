//! The title's own values for each console: one row per setting its presets
//! name, by the setting's name; the columns are in
//! [`Profile::ALL`](super::Profile::ALL) order: Xbox Series S, Xbox Series X,
//! PS5, PS5 Pro. `NONE`: that console's preset does not name the setting.

use crate::knobs::CUSTOM_LEVEL;

/// A setting's key in [`KNOBS`](crate::knobs::KNOBS) and each console's raw
/// value of it.
pub(super) type Row = (&'static str, [Option<u32>; 4]);

const NONE: Option<u32> = None;
const LOW: Option<u32> = Some(0);
const MEDIUM: Option<u32> = Some(1);
const HIGH: Option<u32> = Some(2);
const ULTRA: Option<u32> = Some(3);
const CUSTOM: Option<u32> = Some(CUSTOM_LEVEL);
const OFF: Option<u32> = Some(0);
const ON: Option<u32> = Some(1);

const fn int(value: u32) -> Option<u32> {
    Some(value)
}

const fn real(value: f32) -> Option<u32> {
    Some(value.to_bits())
}

pub(super) const ROWS: &[Row] = &[
    ("ambient_lighting", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("sun_cascades", [MEDIUM, HIGH, HIGH, LOW]),
    ("global_illumination", [MEDIUM, MEDIUM, MEDIUM, HIGH]),
    ("hair", [MEDIUM, HIGH, HIGH, HIGH]),
    ("lighting", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("local_light_maps", [LOW, HIGH, HIGH, LOW]),
    ("planar_reflections", [HIGH, HIGH, HIGH, HIGH]),
    ("particles", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("reflections", [LOW, LOW, LOW, LOW]),
    ("taa", [int(2), int(2), int(2), int(2)]),
    ("tessellation", [LOW, HIGH, HIGH, HIGH]),
    ("volumetrics", [CUSTOM, CUSTOM, CUSTOM, CUSTOM]),
    ("water", [CUSTOM, CUSTOM, CUSTOM, CUSTOM]),
    ("particle_lighting", [LOW, HIGH, HIGH, HIGH]),
    ("scattering_volume", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("terrain", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("terrain_sun_maps", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("trees", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("imposters", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("volumetrics_lighting", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("volumetrics_raymarch", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("water_lighting", [HIGH, HIGH, HIGH, HIGH]),
    ("water_simulation", [MEDIUM, HIGH, HIGH, HIGH]),
    ("water_tessellation", [LOW, NONE, NONE, NONE]),
    ("rt_structure", [LOW, HIGH, HIGH, ULTRA]),
    ("rt_sun", [NONE, NONE, NONE, HIGH]),
    ("hair_simulation", [LOW, HIGH, HIGH, HIGH]),
    ("texture_streaming", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("grass_sun_occlusion", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("draw_distance", [real(1.0), real(1.0), real(1.0), real(1.0)]),
    ("screen_space_sun", [real(0.0), real(0.0), real(0.0), real(0.0)]),
    ("height_map_sun", [real(0.0), real(0.0), real(0.0), real(0.0)]),
    ("tinted_alpha_occlusion", [OFF, ON, ON, ON]),
    ("particle_occlusion", [ON, ON, ON, ON]),
    ("tree_tessellation", [OFF, OFF, OFF, OFF]),
    ("variable_rate_shading", [OFF, OFF, OFF, OFF]),
    ("title_upscaler_level", [int(0), int(2), int(2), int(2)]),
    ("skin_scattering", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("textures", [MEDIUM, HIGH, HIGH, HIGH]),
    ("async_compute", [ON, ON, ON, ON]),
    ("decoration_size", [int(1), int(0), int(0), int(0)]),
    ("deep_surface", [HIGH, HIGH, HIGH, HIGH]),
    ("grass_distance", [real(0.8), NONE, NONE, NONE]),
    ("hair_memory", [LOW, HIGH, HIGH, HIGH]),
    ("motion_blur_limit", [real(16.0), real(16.0), real(16.0), real(16.0)]),
    ("motion_blur_strength", [NONE, NONE, NONE, real(1.5)]),
    ("surface_relief", [MEDIUM, MEDIUM, MEDIUM, MEDIUM]),
    ("rt_local", [NONE, NONE, NONE, HIGH]),
    ("rt_far_lights", [NONE, NONE, NONE, ON]),
    ("see_through_shadows", [LOW, MEDIUM, MEDIUM, HIGH]),
    ("soft_shadows", [HIGH, HIGH, HIGH, HIGH]),
    ("sharpening", [ON, ON, ON, ON]),
    ("reflection_samples", [int(2), int(2), int(2), int(2)]),
    ("transfer_queues", [ON, ON, ON, ON]),
    ("vehicle_textures", [MEDIUM, ULTRA, ULTRA, ULTRA]),
    ("hd_vehicles", [int(0), int(2), int(2), int(2)]),
    ("fog_full_size", [OFF, OFF, OFF, OFF]),
    ("water_reflection_width", [int(512), int(512), int(512), int(512)]),
    ("water_reflection_height", [int(256), int(256), int(256), int(256)]),
    ("water_screen_reflections", [ON, ON, ON, ON]),
    ("water_waves", [int(1), int(2), int(2), int(2)]),
    ("weapon_textures", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("time_cycle", [LOW, MEDIUM, MEDIUM, MEDIUM]),
    ("mip_bias", [real(-1.5), NONE, NONE, NONE]),
    ("triple_buffering", [OFF, OFF, OFF, OFF]),
    ("frame_rate_limit", [int(30), int(30), int(30), int(30)]),
    ("vertical_sync", [int(2), int(2), int(2), int(2)]),
    ("ui_overlay", [ON, NONE, NONE, NONE]),
    ("pause_on_focus_loss", [OFF, OFF, OFF, OFF]),
    ("ai_behaviour", [MEDIUM, HIGH, HIGH, HIGH]),
    ("ai_components", [MEDIUM, HIGH, HIGH, HIGH]),
    ("ai_motion", [MEDIUM, HIGH, HIGH, HIGH]),
    ("ai_time_slices", [MEDIUM, HIGH, HIGH, HIGH]),
    ("audio_voices", [HIGH, HIGH, HIGH, HIGH]),
    ("audio_ambisonics", [HIGH, HIGH, HIGH, HIGH]),
    ("audio_groups", [HIGH, HIGH, HIGH, HIGH]),
    ("audio_metrics", [HIGH, HIGH, HIGH, HIGH]),
    ("audio_slow_updates", [OFF, OFF, OFF, OFF]),
    ("people_density", [MEDIUM, HIGH, HIGH, HIGH]),
    ("traffic_density", [MEDIUM, HIGH, HIGH, HIGH]),
    ("physics", [MEDIUM, HIGH, HIGH, HIGH]),
];
