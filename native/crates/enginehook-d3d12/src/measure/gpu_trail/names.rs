//! Names of the title's pass markers. The shipping image holds only the
//! hashes (compile-time Jenkins one-at-a-time of the lowercase name); these
//! names were found by hashing the image's own strings and the draw-list
//! registry's words. A value not here prints as its hash.

use std::fmt::Write as _;

/// Known pass and draw-list names.
const NAMES: &[&str] = &[
    "beginrender",
    "dl_gbuf_depth_prepass",
    "dl_gbuf_first",
    "dl_gbuf_visible",
    "dl_gbuf_batch_lod",
    "dl_gbuf_lod",
    "dl_gbuf_cutout",
    "dl_gbuf_decal",
    "dl_gbuf_fading",
    "dl_gbuf_tree",
    "dl_gbuf_grass",
    "dl_gbuf_hair",
    "dl_gbuf_hair_accessories",
    "dl_gbuf_last",
    "dl_lighting",
    "dl_radar",
    "dl_bink",
    "dl_script",
    "dl_tree",
    "dl_drawscene",
    "dl_drawscene_water",
    "dl_drawscene_postfx",
    "dl_hdr_convert",
    "dl_water_surface",
    "dl_reflection_map",
    "dl_indirect_lighting",
    "dl_cascade_shadows",
    "dl_paraboloid_shadows",
    "dl_phone",
    "dl_hud",
    "dl_frontend",
    "dl_build_bvh",
    "dl_rain_update",
    "dl_mirror_reflection",
    "direct lighting",
    "water surface",
    "decoration blend",
    "temporalaa",
    "fsr",
    "finalcomposite",
    "hud",
];

/// The title's name hash: Jenkins one-at-a-time of lowercase ASCII, seed 0.
pub const fn hash(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i] as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Every known name.
pub(crate) fn known() -> impl Iterator<Item = &'static str> {
    NAMES.iter().copied()
}

/// The name behind a marker value, if known.
pub fn name(value: u32) -> Option<&'static str> {
    NAMES.iter().copied().find(|n| hash(n) == value)
}

/// Appends `"name"(0xhash)`, or the hash alone.
pub fn write(out: &mut String, value: u32) {
    let _ = match name(value) {
        Some(name) => write!(out, "\"{name}\"({value:#010x})"),
        None => write!(out, "{value:#010x}"),
    };
}
