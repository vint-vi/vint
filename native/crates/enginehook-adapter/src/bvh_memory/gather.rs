//! Measuring build only: how long the title's own work on one scene of its
//! ray-tracing list takes, and how much of the scene it walks. Nothing here
//! decides anything.
//!
//! The title's loop tests a scene ([`super::scene`]), walks every entity of it
//! and then writes one instance list per top-level structure
//! ([`super::instances`]), all on the thread that records the list. The two
//! hooks that are already there bracket the walk: its time is from the scene
//! test's answer to the first instance list of the scene. A scene with no
//! top-level structure writes no list: its walk is not counted.

use std::cell::Cell;

use enginehook_telemetry::{count, since, stamp};

use super::instances;
use super::scene::Layout;

thread_local! {
    /// The moment the scene test answered "build" on this thread and the
    /// entities of that scene; 0: no walk is open.
    static OPEN: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// The scene test answered "build" for `scene`.
///
/// # Safety
/// `scene` is a live scene of the title laid out as `layout` says.
pub(super) unsafe fn begins(scene: *const u8, layout: Layout) {
    // SAFETY: by this function's contract.
    let entities: u64 = layout.entities.iter().map(|&at| u64::from(unsafe { scene.add(at).cast::<u32>().read_unaligned() })).sum();
    OPEN.set((stamp(), entities));
}

/// The title's writer is about to make an instance list of `request`: the
/// first one of a scene ends the walk.
///
/// # Safety
/// `request` is laid out as `layout` says.
pub(super) unsafe fn ends(request: *const u8, layout: instances::Layout) {
    let (from, entities) = OPEN.replace((0, 0));
    if from != 0 {
        count!(super::GATHER_ENTITIES, entities);
        since!(super::GATHER, from);
    }
    // SAFETY: by this function's contract.
    let sources = unsafe { request.add(layout.entries).cast::<u32>().read_unaligned() } & layout.entries_mask;
    count!(super::GATHER_SOURCES, u64::from(sources));
}
