//! The names of the title's own work. The shipping image holds only hashes
//! and indices; the texts are ours for them
//! (`crate::measure::gpu_trail::names`). What has no text goes by its number.

use std::sync::OnceLock;

use super::{Name, TITLE};
use crate::measure::gpu_trail::names;

/// The title's draw lists by index, those whose name is known.
const DRAW_LISTS: &[(u32, &str)] = &[
    (1, "dl_lighting"),
    (2, "dl_radar"),
    (6, "dl_bink"),
    (7, "dl_script"),
    (9, "dl_tree"),
    (10, "dl_drawscene"),
    (11, "dl_drawscene_water"),
    (15, "dl_drawscene_postfx"),
    (16, "dl_hdr_convert"),
    (17, "dl_water_surface"),
    (18, "dl_reflection_map"),
    (19, "dl_indirect_lighting"),
    (21, "dl_paraboloid_shadows"),
    (22, "dl_cascade_shadows"),
    (23, "dl_cascade_shadows_0"),
    (24, "dl_cascade_shadows_1"),
    (25, "dl_cascade_shadows_2"),
    (26, "dl_cascade_shadows_3"),
    (29, "dl_phone"),
    (30, "dl_hud"),
    (31, "dl_frontend"),
    (34, "dl_height_map"),
    (35, "dl_gbuf"),
    (36, "dl_pre_render"),
    (37, "dl_build_bvh"),
    (40, "dl_rain_update"),
    (42, "dl_puddle_detection"),
    (43, "dl_mirror_reflection"),
    (44, "dl_trail_map"),
    (45, "dl_hitpicker"),
    (56, "dl_debug_screenshot"),
    (59, "dl_lensdistortion"),
    (60, "dl_entity_mask"),
    (61, "dl_velocity_buffer"),
    (62, "dl_begin_draw"),
    (64, "dl_end_draw"),
    (65, "dl_gbuf_depth_prepass"),
    (66, "dl_gbuf_first"),
    (67, "dl_gbuf_visible"),
    (69, "dl_gbuf_batch_lod"),
    (70, "dl_gbuf_lod"),
    (73, "dl_gbuf_cutout"),
    (74, "dl_gbuf_decal"),
    (75, "dl_gbuf_fading"),
    (76, "dl_gbuf_tree"),
    (77, "dl_gbuf_grass"),
    (78, "dl_build_bvh"),
    (79, "dl_gbuf_hair"),
    (80, "dl_gbuf_hair_accessories"),
    (82, "dl_gbuf_last"),
];

/// The title's work recorded while it is in none of its draw lists.
const NO_DRAW_LIST: Name = Name::event("title, in no draw list", TITLE);

/// The known names, encoded: by hash for the passes, by index for the lists.
struct Names {
    passes: Vec<(u32, Name)>,
    lists: Vec<(u32, Name)>,
}

static NAMES: OnceLock<Names> = OnceLock::new();

fn made() -> &'static Names {
    NAMES.get_or_init(|| {
        let lists: Vec<_> = DRAW_LISTS.iter().map(|&(index, text)| (index, Name::event(text, TITLE))).collect();
        let known = names::known().chain(DRAW_LISTS.iter().map(|&(_, text)| text));
        let mut passes: Vec<_> = known.map(|text| (names::hash(text), Name::event(text, TITLE))).collect();
        passes.sort_unstable_by_key(|&(hash, _)| hash);
        passes.dedup_by_key(|&mut (hash, _)| hash);
        Names { passes, lists }
    })
}

/// Encodes the names, so that no list does while it records.
pub(super) fn prepare() {
    made();
}

fn find(of: &[(u32, Name)], key: u32) -> Option<Name> {
    of.binary_search_by_key(&key, |&(key, _)| key).ok().map(|at| of[at].1)
}

/// The name of the pass the title's marker `value` begins.
pub(crate) fn pass(value: u32) -> Name {
    find(&made().passes, value).unwrap_or_else(|| Name::numbered("pass 0x", value, TITLE))
}

/// The name of the title's draw list `index`.
pub(crate) fn draw_list(index: u32) -> Name {
    match index {
        0 => NO_DRAW_LIST,
        _ => find(&made().lists, index).unwrap_or_else(|| Name::numbered("draw list 0x", index, TITLE)),
    }
}

#[cfg(test)]
pub(super) fn table() -> &'static [(u32, &'static str)] {
    DRAW_LISTS
}
