//! The events of our own work: what we record beside the title's, in its lists
//! or in ours. DirectStorage's lists are its runtime's; its queues have names
//! already (`storage`).

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use super::{Name, OWN};

/// A batch of uploads: one list of the upload timeline.
pub(crate) const UPLOADS_COPY: Name = Name::event("EngineHook: uploads, copy queue", OWN);
pub(crate) const UPLOADS_DIRECT: Name = Name::event("EngineHook: uploads, direct queue", OWN);
/// Inside a batch: a texture's layout made by a compute pass.
pub(crate) const DETILE: Name = Name::event("EngineHook: texture detile", OWN);
/// Inside a batch: the discards that give a target its first content.
pub(crate) const FIRST_USE: Name = Name::event("EngineHook: target's first use", OWN);
/// The copies between a depth target and the texture its UAV writes go to.
pub(crate) const COMPANION: Name = Name::event("EngineHook: depth companion copy", OWN);
/// A copy between depth targets in place of the title's dispatch.
pub(crate) const DEPTH_COPY: Name = Name::event("EngineHook: depth copy for a dispatch", OWN);
pub(crate) const READBACK: Name = Name::event("EngineHook: copy to a readback buffer", OWN);
pub(crate) const MESH_ARGUMENTS: Name = Name::event("EngineHook: mesh dispatch arguments", OWN);
/// Positions and indices decoded into what a structure build reads.
pub(crate) const BUILD_INPUTS: Name = Name::event("EngineHook: decode of build inputs", OWN);
/// The builds that stand for the title's load of stored structures.
pub const STORED_STRUCTURES: Name = Name::event("EngineHook: builds of stored structures", OWN);
pub const UPSCALER: Name = Name::event("EngineHook: upscaler", OWN);
pub(crate) const PRESENT_COPY: Name = Name::event("EngineHook: copy to the back buffer", OWN);
pub(crate) const COMPOSE: Name = Name::event("EngineHook: compose to the back buffer", OWN);
pub(crate) const LOADING_CLEAR: Name = Name::event("EngineHook: loading frame clear", OWN);
pub(crate) const OVERLAY: Name = Name::event("EngineHook: overlay", OWN);

/// An open event, closed when this is dropped: also on a path that returns
/// early.
#[must_use = "the event closes when this is dropped"]
pub struct Scope<'a>(Option<&'a ID3D12GraphicsCommandList>);

/// Opens the event `name` on the open list `list`, until the answer is
/// dropped, which must be before the list closes. Nothing when the names are
/// off.
#[inline]
pub fn scope<'a>(list: &'a ID3D12GraphicsCommandList, name: &Name) -> Scope<'a> {
    let list = super::on().then_some(list);
    if let Some(list) = list {
        super::begin(list, name);
    }
    Scope(list)
}

impl Drop for Scope<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Some(list) = self.0 {
            super::end(list);
        }
    }
}
