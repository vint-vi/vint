//! First-use initialisation of placed GPU-written textures: render and depth
//! targets, UAV-only textures, and the UAV companions of a depth target.
//!
//! The UAV-only ones (bind 0x88) are created in `UNORDERED_ACCESS` and the engine's first barrier starts
//! there, so without this no barrier would ever initialise their compression
//! metadata, on a placed range that may be reused memory.
//!
//! D3D12 requires a placed resource with `ALLOW_RENDER_TARGET` or
//! `ALLOW_DEPTH_STENCIL` to be initialised by a Clear, a Copy or a discard
//! before any other use. The title has no create-time initialisation (no
//! `DiscardResource` call site; its clears run only on the bound targets), so the create decision records each new
//! RT/DS's discard here, at once, as enhanced barriers
//! ([`super::layout::first_use`]): `UNDEFINED -> write` with the discard flag
//! (metadata initialisation, no content claim, no zero fill), then
//! `write -> rest`, the layout the texture was created in and the engine's
//! first barrier names as its before. The texture never carries a legacy
//! state.
//!
//! **Where it runs: the uploader's open batch.** The upload's direct route runs
//! on the title's direct queue (the `RENDER_TARGET` / `DEPTH_STENCIL_WRITE` discard is legal on
//! it; a compute queue admits neither layout, and a depth target has no UAV
//! to discard to there), in front of whatever is still held for a label. Every
//! engine submission on any queue submits the open batch first: on the direct
//! queue it runs behind it, the four async compute queues GPU-wait its value
//! (`console::queue::engine_timeline`).
//! A list can only use the texture once the create returned, so it is
//! submitted after the create, and therefore runs after the discard whatever
//! its queue and whichever list was reset first. The wait already exists for
//! uploads: the discard adds no queue wait, no submission and no per-list or
//! per-bind check. A discard on the next direct list instead had no order
//! against the compute queues nor against a direct list opened before the
//! create and submitted before that list (the title records several direct
//! pool lists at once), and would have wiped content such a list wrote.
//!
//! The returned upload value is the access the book's retirement waits on the
//! copy clock (`ResourceBook::copy_access`): the placed range is not reused
//! under a pending discard. It is no content and no readiness.

use enginehook_contract::plan::TexturePlan;
use enginehook_contract::refusal::Refusal;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, ID3D12GraphicsCommandList7, ID3D12Resource};

use super::layout;
use crate::resource::upload::Uploader;

/// The upload list has no `ID3D12GraphicsCommandList7`: a title texture
/// takes no legacy barrier (the uploader stops by name, `upload-faulted`).
pub const NO_ENHANCED_BARRIERS: Refusal = Refusal::new("texture-discard-no-enhanced-barriers");

/// Records the first-use discard of a newly created placed texture of `plan`
/// (and of its UAV companions) on `uploader`'s timeline and answers its
/// upload value; a plan the GPU never writes records nothing (`None`). The
/// caller has given it no content yet.
pub fn record(uploader: &Uploader, resource: &ID3D12Resource, plan: &TexturePlan) -> Result<Option<u64>, Refusal> {
    let Some(write) = layout::write_layout(plan) else {
        return Ok(None);
    };
    let rest = layout::host_layout(plan);
    let companions = super::companion::of(resource.as_raw());
    // Named: ordered with any later record into the resource on another
    // lane.
    // A discard into `RENDER_TARGET`/`DEPTH_STENCIL_WRITE` is direct-queue
    // work (a copy list takes neither layout nor the discard flag); it is
    // the texture's first record, so every later copy-queue record of it
    // runs after it.
    let lease = uploader.lease_for(resource, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible);
    let value = uploader.record(lease, |list| {
        // Every fallible step before the first list call.
        let list7: ID3D12GraphicsCommandList7 = list.raw().cast().map_err(|_| NO_ENHANCED_BARRIERS)?;
        // The barriers borrow `resource`: the caller holds it across this
        // synchronous recording; the book holds it until the retirement,
        // which waits this value.
        let (barriers, used) = layout::first_use(resource, write, rest);
        enginehook_telemetry::count!(enginehook_telemetry::zeroed::OUR_DISCARD);
        let _event = crate::measure::gpu_events::own::scope(list.raw(), &crate::measure::gpu_events::own::FIRST_USE);
        for barrier in &barriers[..used] {
            // Each its own `Barrier` call: the settle orders after the discard.
            layout::record(&list7, std::slice::from_ref(barrier));
        }
        for raw in companions.iter().flat_map(|c| [c.depth, c.stencil]) {
            // SAFETY: a companion lives as long as its depth target, which
            // the caller holds; null (no stencil companion) answers `None`.
            let Some(companion) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else { continue };
            let (barriers, used) =
                layout::first_use(companion, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, layout::companion_layout(plan));
            for barrier in &barriers[..used] {
                layout::record(&list7, std::slice::from_ref(barrier));
            }
        }
        Ok(None)
    })?;
    Ok(Some(value))
}
