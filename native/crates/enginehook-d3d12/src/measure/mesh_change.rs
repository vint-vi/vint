//! Measuring and diagnostics builds: what changed in the pipeline between two
//! mesh `ExecuteIndirect`s of a list, for the group-bound histogram of
//! [`crate::measure::mesh_groups`]. An indirect mesh command costs more after a pipeline change, and by
//! how much depends on what changed.
//!
//! The pipeline is compared with the one of the last mesh execute of the same
//! list in the same frame. Other draws in between are not seen: an execute that
//! goes back to its pipeline after one counts as [`Change::None`].

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};

/// What differs from the pipeline before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Change {
    /// Never classified: the execute was not recorded.
    #[default]
    Unseen,
    None,
    /// The pixel shader and nothing else.
    Pixel,
    /// The depth-stencil state or format, whatever else changed.
    Depth,
    /// Anything else; also a list's first mesh execute.
    Other,
}

impl Change {
    pub const ALL: [Self; 5] = [Self::Unseen, Self::None, Self::Pixel, Self::Depth, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::Unseen => "unseen",
            Self::None => "none",
            Self::Pixel => "pixel",
            Self::Depth => "depth",
            Self::Other => "other",
        }
    }
}

/// The parts of a pipeline the histogram tells apart, hashed at its create.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Key {
    pub pixel: u64,
    pub depth: u64,
    pub rest: u64,
}

fn hash(parts: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

impl Key {
    pub fn of(plan: &crate::pipeline::GraphicsPipelinePlan<'_>) -> Self {
        let (pixel, rest): (Vec<_>, Vec<_>) =
            plan.stages.iter().map(|s| (s.stage, hash(s.bytes))).partition(|(stage, _)| *stage == crate::pipeline::ShaderStage::Pixel);
        let ids = |stages: Vec<(_, u64)>| stages.into_iter().map(|(_, id)| id).collect::<Vec<u64>>();
        Self {
            pixel: hash((ids(pixel), format!("{:?}", plan.pixel))),
            depth: hash((format!("{:?}", plan.depth_stencil_state), plan.dsv_format.0, plan.depth_bounds)),
            rest: hash((
                ids(rest),
                windows::core::Interface::as_raw(plan.root_signature.raw()) as usize,
                format!("{:?}{:?}{:?}", plan.blend_state, plan.rasterizer_state, plan.sample_desc),
                plan.render_target_formats.map(|f| f.0),
                (plan.num_render_targets, plan.sample_mask, plan.topology.0),
            )),
        }
    }
}

/// `now` against the pipeline `before` of the last execute, if there was one.
pub fn change(before: Option<Key>, now: Key) -> Change {
    match before {
        None => Change::Other,
        Some(before) if before == now => Change::None,
        Some(before) if before.depth != now.depth => Change::Depth,
        Some(before) if before.rest == now.rest => Change::Pixel,
        Some(_) => Change::Other,
    }
}

thread_local! {
    /// The last mesh execute this thread recorded: its list, frame, pipeline.
    static LAST: Cell<Option<(usize, u64, Key)>> = const { Cell::new(None) };
}

/// The change at a mesh execute of `list` in `frame` with pipeline `now`.
pub fn step(list: usize, frame: u64, now: Key) -> Change {
    let before = LAST.replace(Some((list, frame, now)));
    change(before.filter(|b| (b.0, b.1) == (list, frame)).map(|b| b.2), now)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Key = Key { pixel: 1, depth: 2, rest: 3 };

    #[test]
    fn a_change_names_the_dearest_part_that_differs() {
        assert_eq!(change(None, A), Change::Other);
        assert_eq!(change(Some(A), A), Change::None);
        assert_eq!(change(Some(A), Key { pixel: 9, ..A }), Change::Pixel);
        assert_eq!(change(Some(A), Key { depth: 9, ..A }), Change::Depth);
        assert_eq!(change(Some(A), Key { depth: 9, rest: 9, pixel: 9 }), Change::Depth);
        assert_eq!(change(Some(A), Key { rest: 9, ..A }), Change::Other);
        assert_eq!(change(Some(A), Key { rest: 9, pixel: 9, ..A }), Change::Other);
    }

    #[test]
    fn a_list_or_a_frame_starts_anew() {
        assert_eq!(step(0x10, 1, A), Change::Other);
        assert_eq!(step(0x10, 1, A), Change::None);
        assert_eq!(step(0x20, 1, A), Change::Other);
        assert_eq!(step(0x20, 2, A), Change::Other);
        assert_eq!(step(0x20, 2, Key { pixel: 5, ..A }), Change::Pixel);
    }
}
