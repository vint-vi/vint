//! The once-per-frame work of the device owner, run at the console layer's
//! frame boundary (`enginehook_d3d12::console::device::FrameBoundary`: a
//! successful `PresentX`, once per presented frame; see its doc).
//!
//! One call per frame does exactly two things, both non-blocking: it asks
//! the collector thread ([`super::collector`]) for a `ResourceBook::collect`,
//! which retires the released resources whose copy clock and engine-queue
//! clock both passed (O(retired)) and hands their host objects to the
//! backend's release thread (the COM releases and heap frees run there), so
//! neither the sweep nor a destroy runs on the present path; and
//! `D3d12Backend::publish_gauge` publishes the memory gauge the engine's
//! streaming getters read (the OS budget less the margin and the process's
//! local usage, one `QueryVideoMemoryInfo` once a second and when Windows says the budget changed; between two
//! queries `used` moves with the allocator's heap bytes). A gauge
//! the OS cannot answer is the named refusal `budget-unavailable` and a stop:
//! the engine would otherwise size its streaming on a stale budget.

use std::sync::Arc;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::console::device::{FrameBoundary, install_frame_boundary};
use enginehook_telemetry::count;

use super::{DeviceOwner, owner};

/// Seam name of the frame boundary work.
pub const SEAM_FRAME: &str = "frame/boundary";

const BOUNDARY_SECOND: Refusal = Refusal::new("frame-boundary-second");

enginehook_telemetry::counters! {
    pub FRAME_REQUESTS = "frame/boundary/requests";
    pub FRAME_APPLIED = "frame/boundary/applied";
    pub FRAME_REFUSED = "frame/boundary/refused";
    pub FRAME_COLLECTED = "frame/boundary/collected";
}

/// One frame's work on `owner` run synchronously (tests): answers how many
/// resources were freed. The frame boundary asks the collector thread
/// instead ([`OwnerBoundary`]).
pub fn frame_end(owner: &DeviceOwner) -> Result<usize, Refusal> {
    let freed = owner.book().collect();
    owner.backend().publish_gauge()?;
    Ok(freed)
}

struct OwnerBoundary;

impl FrameBoundary for OwnerBoundary {
    fn frame_presented(&self) {
        count!(FRAME_REQUESTS);
        // A present before the owner exists cannot happen (the present lane
        // is registered after the owner is published).
        let Some(owner) = owner() else {
            count!(FRAME_REFUSED);
            stop(SEAM_FRAME, Refusal::new("device-missing"));
        };
        owner.book().freed().frame_presented();
        super::collector::ask(SEAM_FRAME);
        match owner.backend().publish_gauge() {
            Ok(()) => count!(FRAME_APPLIED),
            Err(refusal) => {
                count!(FRAME_REFUSED);
                stop(SEAM_FRAME, refusal)
            }
        }
    }
}

/// Registers the owner's frame work with the console layer; once per process.
pub(super) fn install_boundary(owner: &'static DeviceOwner) -> Result<(), Refusal> {
    super::collector::start(owner)?;
    install_frame_boundary(Arc::new(OwnerBoundary)).map_err(|_| BOUNDARY_SECOND)
}
