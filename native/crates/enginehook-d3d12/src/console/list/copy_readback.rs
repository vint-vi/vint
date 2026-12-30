//! The engine's copy into a latest-completed readback texture
//! (`crate::texture::readback::register_latest`).
//!
//! The engine's copy recorder copies a source subresource into an arm-B readback
//! texture (class 2, bind 0x100) by placed footprint: the host resource it names
//! is the texture's READBACK buffer. When that buffer holds several copy
//! targets, the copy lands in the target the next copy takes (the footprint
//! offset moved by it), and the copy is named to its console list and recording
//! so the queue's submit value stamps it. A copy on a compute list, or a
//! footprint past one target, is refused by name.

use super::copy_texture::{CopyEnd, TextureCopy};
use super::recording::this_ref;
use super::{ListKind, This};
use crate::texture::readback;

/// The copy is on a compute list: its value is not on the direct clock the
/// read compares with.
pub(super) const LIST_KIND: &str = "copy-texture-x-latest-readback-list-kind";
/// The footprint ends past one copy target.
pub(super) const FOOTPRINT: &str = "copy-texture-x-latest-readback-footprint";

/// Moves `copy`'s destination into its latest-completed child's next target;
/// answers the child's table entry and the target's offset (`None`: not such a destination).
pub(super) fn retarget(copy: &mut TextureCopy, direct: bool) -> Result<Option<(usize, u64)>, &'static str> {
    if !readback::any() {
        return Ok(None);
    }
    let CopyEnd::Footprint { resource, footprint } = &mut copy.dst else {
        return Ok(None);
    };
    let Some((at, child)) = readback::of(*resource as *mut _) else {
        return Ok(None);
    };
    if child.slot_stride == 0 {
        return Ok(None);
    }
    if !direct {
        return Err(LIST_KIND);
    }
    let bytes = u64::from(footprint.row_pitch) * u64::from(footprint.height) * u64::from(footprint.depth.max(1));
    if footprint.offset.checked_add(bytes).is_none_or(|end| end > u64::from(child.slot_stride)) {
        return Err(FOOTPRINT);
    }
    footprint.offset += child.offset;
    Ok(Some((at, child.offset)))
}

/// Whether `this` records into a direct list.
pub(super) fn direct(this: This) -> bool {
    this_ref(this).is_some_and(|list| list.kind() == Some(ListKind::Direct))
}

/// The copy into entry `at`'s target at byte `offset` ([`retarget`]) was
/// recorded on `this`.
pub(super) fn recorded(this: This, (at, offset): (usize, u64)) {
    if let Some(list) = this_ref(this) {
        list.recorded_readback_target(at, offset);
    }
}
