//! What the title released leaves now, inside its frame reset.
//!
//! In a frame a release waits for the queues' next submission and is
//! collected after a present. A reset has neither: without this the old
//! targets would live until it ends, beside the new ones. The decision to
//! free stays the book's (`ResourceBook::collect`): here the direct queue
//! only gets the submission the releases wait for, and the CPU waits for it
//! and for the release thread. The title stands still in a reset, so the
//! wait costs no frame.

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_core::budget::MemoryUsage;
use enginehook_d3d12::console::queue::{FrameOrder, RetireClocks};

use super::DeviceOwner;

/// Seam of the reset's retirement.
pub const SEAM_SETTLE: &str = "frame/reset-settle";
/// The direct queue did not finish what it was given in the bound.
pub const SETTLE_WAIT: Refusal = Refusal::new("reset-settle-wait");

fn drain(owner: &DeviceOwner) {
    if let Err(why) = owner.order().drain() {
        stop(SEAM_SETTLE, why.wait_refusal(SETTLE_WAIT));
    }
}

/// Frees every released resource whose last use has run; answers how many.
/// Nothing released: no wait.
pub fn settle(owner: &DeviceOwner) -> usize {
    if owner.book().retiring() == 0 {
        return 0;
    }
    drain(owner);
    let freed = owner.book().collect();
    owner.backend().settle_releases();
    freed
}

/// Whether everything recorded for the direct queue has run: after an empty
/// submission completed, the retirement clock (held back by every direct list
/// still open or running) has reached the newest value issued.
pub fn quiet(owner: &DeviceOwner) -> bool {
    drain(owner);
    owner.order().retired_all().0[0] >= owner.order().last_issued()
}

/// Bytes of heaps the port holds in video memory now.
pub fn video_bytes(owner: &DeviceOwner) -> u64 {
    owner.backend().allocator().local_bytes()
}
