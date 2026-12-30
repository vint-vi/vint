//! A list the title opens again while its last submission still waits on the
//! CPU for a label ([`crate::console::queue::EngineTimeline`]).
//!
//! The title resets a pool list right after its `ExecuteCommandLists`, which
//! D3D12 allows: the queue has taken the commands. A submission the timeline
//! holds has not reached the queue yet, so a reset there would hand D3D12 an
//! open list, or the next recording. Such a recording gets another native
//! list, and the held one comes back as a spare once D3D12 has it.

use super::*;
use windows::core::Interface;

/// The host refused another native list for the next recording.
pub const HELD_CREATE: &str = "list-held-create";

enginehook_telemetry::counters! {
    // Recordings opened while the submission before them was still held.
    pub LIST_HELD = "console/list-reopened-held";
}

impl ConsoleList {
    /// Before the title's reset: the native lists of the last submission are
    /// free once `handed(clock, value)`, else the recording that starts takes
    /// others. Nothing to do for a list that is open or was not submitted.
    pub(super) fn leave_held(&mut self, handed: impl Fn(usize, u64) -> bool) -> std::result::Result<(), &'static str> {
        if self.recording_open() {
            return Ok(());
        }
        let mut at = 0;
        while at < self.held.len() {
            let (_, clock, value) = self.held[at];
            if handed(clock, value) {
                self.spare.push(self.held.swap_remove(at).0);
            } else {
                at += 1;
            }
        }
        let Some((clock, value)) = self.sent.take() else {
            return Ok(());
        };
        if handed(clock, value) {
            return Ok(());
        }
        let (kind, current) = (self.kind().ok_or(HELD_CREATE)?, self.native.as_ref().ok_or(HELD_CREATE)?);
        let next = match self.spare.pop() {
            Some(next) => next,
            None => {
                let mut device: Option<ID3D12Device> = None;
                // SAFETY: a live host list answers the device it was created on.
                unsafe { current.raw().GetDevice(&mut device) }.map_err(|_| HELD_CREATE)?;
                ListHandle::create_closed(&device.ok_or(HELD_CREATE)?, kind).map_err(|_| HELD_CREATE)?
            }
        };
        // The capabilities are the device's; only the interfaces are the new
        // list's.
        self.newer = next.raw().cast().ok();
        if self.barriers.is_some() {
            self.barriers = next.raw().cast().ok();
        }
        if self.bias_list.is_some() {
            self.bias_list = next.raw().cast().ok();
        }
        let ended = self.native.replace(next);
        self.held.extend(self.parts.drain(..).chain(ended).map(|list| (list, clock, value)));
        enginehook_telemetry::count!(LIST_HELD);
        Ok(())
    }
}
