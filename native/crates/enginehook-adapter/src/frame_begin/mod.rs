//! The frame begin: the engine's per-frame token producer opens the frame
//! host's generation the frame's submissions and present prove.
//!
//! Contract:
//!
//! - **Object**: one more frame in the frame host's count (the host keeps
//!   nothing per frame; the engine records into its pool lists on its own
//!   threads and retires its frame resources by its own fences).
//! - **Completion**: none of the host's: the frame's batches and the present
//!   hand their direct-queue values to the host only to be checked
//!   (`FrameHost::submitted_token`, `FrameHost::presented`).
//! - **Failure**: a token before the device owner exists is
//!   `device-missing`; every frame-host refusal stops by its own name.
//!
//! This module registers the clock; the slot calls it. No per-frame
//! allocation: the generation record is reserved inside the frame host.

use std::sync::Arc;

use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::console::device::{FrameClock, install_frame_clock};

use crate::device::owner;

/// Seam name of the frame begin.
pub const SEAM_FRAME_BEGIN: &str = "frame/begin";

const CLOCK_SECOND: Refusal = Refusal::new("frame-clock-second");

enginehook_telemetry::counters! {
    pub FRAME_BEGIN_REQUESTS = "frame/begin/requests";
    pub FRAME_BEGIN_APPLIED = "frame/begin/applied";
    pub FRAME_BEGIN_REFUSED = "frame/begin/refused";
}

/// The clock over the published device owner's frame host. The owner is read
/// at the call (it is published when the engine creates its device, after
/// boot); nothing is created here.
struct OwnerClock;

impl FrameClock for OwnerClock {
    fn token_opened(&self, _depth: u32, token: u64) -> Result<(), &'static str> {
        enginehook_telemetry::count!(FRAME_BEGIN_REQUESTS);
        let Some(owner) = owner() else {
            enginehook_telemetry::count!(FRAME_BEGIN_REFUSED);
            return Err("device-missing");
        };
        match owner.frame().token_opened(token) {
            Ok(_) => {
                enginehook_telemetry::count!(FRAME_BEGIN_APPLIED);
                Ok(())
            }
            Err(why) => {
                enginehook_telemetry::count!(FRAME_BEGIN_REFUSED);
                Err(why.name())
            }
        }
    }
}

/// Registers the frame begin with the console device's token producer; once
/// per process, at boot (before the engine creates its device).
pub fn install() -> Result<(), Refusal> {
    install_frame_clock(Arc::new(OwnerClock)).map_err(|_| CLOCK_SECOND)
}
