//! The title's decision to build a scene's top-level structures.
//!
//! - **Result**: a top-level structure a ray can reach never holds instances
//!   of a scene that has none left: an empty scene is a structure of no
//!   instances, and its rays miss.
//! - **Decision**: the call of the title's scene test in its build loop. The
//!   title skips an empty scene there, so its structure keeps the last
//!   content, while the scene's bottom-level structures are freed two frames
//!   later. One binder (the occlusion proxies) binds the structure without the
//!   scene test every other binder makes. On the console the stale addresses
//!   read stale mapped memory; here they are wild reads.
//! - **Object**: the scene's top-level nodes ([`Layout`]) and what each one
//!   holds ([`Content`]).
//! - **Allocation**: none. The title's own loop records the build, from an
//!   instance list its frame start emptied.
//! - **Completion / retirement**: the build is one more content on the
//!   title's list ([`super::top_level_built`]): one build per transition,
//!   after which the node is [`Content::Empty`] and holds no freed node.
//! - **Failure**: [`SCENE_UNRESOLVED`], [`SCENE_RECORDS`]; `STRICT STOP`.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;

use super::{Content, NODES, Nodes, SEAM};

/// The scene decision ran before the title's own test was resolved.
pub const SCENE_UNRESOLVED: Refusal = Refusal::new("bvh-scene-test-unresolved");
/// A scene with top-level structures but no records of them.
pub const SCENE_RECORDS: Refusal = Refusal::new("bvh-scene-records-missing");
/// The title's scene test was resolved twice, to different places.
pub const SCENE_TWICE: Refusal = Refusal::new("bvh-scene-test-twice");

/// Where a scene keeps its top-level structures: byte offsets from the
/// scene, fields of the site row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `u32`: how many top-level structures the scene has.
    pub count: usize,
    /// Pointer to their records.
    pub records: usize,
    /// Bytes of one record.
    pub stride: usize,
    /// `u64` in a record: the structure's address, 0 before its allocation.
    pub node: usize,
    /// Read by the measuring build only.
    pub entities: [usize; 2],
}

/// The title's scene test and the scene layout, set before the call is
/// redirected.
static TITLE: OnceLock<(usize, Layout)> = OnceLock::new();

pub(super) fn set_title(valid: usize, layout: Layout) -> Result<(), Refusal> {
    if *TITLE.get_or_init(|| (valid, layout)) == (valid, layout) { Ok(()) } else { Err(SCENE_TWICE) }
}

/// Whether a top-level structure at one of `addresses` must be built although
/// its scene is empty: it was never built, or still holds instances.
pub fn stale(nodes: &Nodes, addresses: impl IntoIterator<Item = u64>) -> bool {
    addresses
        .into_iter()
        .any(|va| matches!(nodes.content(va), Some(Content::Never | Content::Instances(_))))
}

/// The addresses of the top-level structures of the scene at `scene`.
///
/// # Safety
/// `scene` is a live scene of the title laid out as `layout` says.
pub unsafe fn addresses(scene: *const u8, layout: Layout) -> Result<impl Iterator<Item = u64>, Refusal> {
    // SAFETY: by this function's contract.
    let (count, records) = unsafe {
        (
            scene.add(layout.count).cast::<u32>().read_unaligned() as usize,
            scene.add(layout.records).cast::<*const u8>().read_unaligned(),
        )
    };
    if count != 0 && records.is_null() {
        return Err(SCENE_RECORDS);
    }
    // SAFETY: `records` holds `count` records, by this function's contract.
    Ok((0..count).map(move |i| unsafe { records.add(i * layout.stride + layout.node).cast::<u64>().read_unaligned() }))
}

/// The build loop's scene test (`u8 (scene)`): the title's own answer, or
/// "build" for an empty scene whose structure is [`stale`].
pub extern "system" fn build_scene(scene: *const u8) -> u8 {
    let Some(&(valid, layout)) = TITLE.get() else {
        stop_with(SEAM, SCENE_UNRESOLVED, &[("scene", hex(scene as u64))]);
    };
    // SAFETY: `u8 (scene)`, the function the verified call row named, with
    // the title's own argument.
    let valid = unsafe { std::mem::transmute::<usize, extern "system" fn(*const u8) -> u8>(valid) };
    let answer = valid(scene);
    if answer != 0 {
        // SAFETY: the title's own scene, valid by its own test.
        #[cfg(feature = "telemetry")]
        unsafe {
            super::gather::begins(scene, layout)
        };
        return answer;
    }
    // SAFETY: the title's own scene, which its loop goes on to read the same
    // way (count and records) when the answer is "build".
    match unsafe { addresses(scene, layout) }.map(|nodes| stale(&NODES, nodes)) {
        Ok(true) => {
            count!(super::EMPTY_BUILDS);
            1
        }
        Ok(false) => 0,
        Err(refusal) => stop_with(SEAM, refusal, &[("scene", hex(scene as u64)), ("records", Value::Name("null"))]),
    }
}
