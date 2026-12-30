//! Who asks the uploader for a submit without needing its result now,
//! and what
//! the engine timeline asks of the direct lists that ride.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::UploadTimeline;
#[cfg(test)]
use super::Visible;
use crate::resource::upload_queues::Boarded;

counters! {
    // Submits made for a look at the clocks (the frame's collect, a readiness
    // query), with records no engine submission had sent.
    pub UPLOAD_FOR_LOOK = "upload/submits-for-look";
    // Such looks that left the records for the next submission.
    pub UPLOAD_LEFT = "upload/looks-left";
}

impl UploadTimeline {
    /// [`Self::submit_pending`] for a look at the clocks: nobody waits for the
    /// records, but a clock nobody moves would stand for ever. In the trial
    /// (`upload-second-look`) the first look that finds a value open leaves it
    /// for the engine submission that comes, and the second one sends it: a
    /// copy leaves at most one look later. A held record whose load landed is
    /// sent at once, as before.
    pub(crate) fn submit_for_look(&self) -> Result<u64, Refusal> {
        let (recorded, signalled) = (self.recorded.load(Ordering::Acquire), self.signalled());
        if recorded > signalled {
            let first = self.looked.swap(recorded, Ordering::AcqRel) != recorded;
            if enginehook_telemetry::ab_on!("upload-second-look", false) && first && self.loads.ready().is_empty() {
                count!(UPLOAD_LEFT);
                return Ok(signalled);
            }
            count!(UPLOAD_FOR_LOOK);
        }
        self.submit_pending()
    }

    /// The direct lists aboard, for an execute call of the direct queue.
    pub(crate) fn boarded(&self) -> Option<Boarded<'_>> {
        self.queues.boarded()
    }

    /// Hands the direct lists aboard in a call of their own.
    pub(crate) fn send_alone(&self) -> crate::Result<()> {
        self.queues.send_alone()
    }

    /// A compute queue is handed a wait for `value` of the direct route.
    #[cfg(feature = "telemetry")]
    pub(crate) fn waited(&self, value: u64) {
        self.queues.waited(value);
    }

    /// Executes `lists` on the direct queue, as the timeline does.
    #[cfg(test)]
    pub(crate) fn queue_execute_for_test(&self, lists: &[Option<windows::Win32::Graphics::Direct3D12::ID3D12CommandList>]) {
        // SAFETY: a live queue and closed direct lists of this device.
        unsafe { self.queue_for_test(super::Engine::Direct).ExecuteCommandLists(lists) };
    }

    /// [`Self::visible_for`] with every list handed.
    #[cfg(test)]
    #[track_caller]
    pub(crate) fn visible(&self) -> Result<Visible, Refusal> {
        self.visible_for(false)
    }
}
