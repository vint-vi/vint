//! Telemetry only: where a submitted batch spends its time between `Submit`
//! and the title seeing its status complete. Nothing reads it to decide.
//!
//! ```text
//! Submit -> worker starts it      dstorage/batch-queued
//!        -> reads + decode        dstorage/batch-run (existing)
//!        -> landed                dstorage/batch-landed (Submit -> landed)
//!        -> title asks for it     dstorage/batch-head-wait (landed -> first poll:
//!                                 the title's ring polls only its oldest batch)
//!        -> proof reached         dstorage/batch-clock-wait (first poll -> S_OK:
//!                                 the DirectStorage loads and copies it holds)
//!        -> title told            dstorage/batch-total (Submit -> S_OK seen)
//! ```
//!
//! The proof is read when the title asks, so nobody stamps the moment it is
//! reached. `dstorage/batch-seen-gap` bounds how long a reached proof sat
//! unseen: from the last answer "pending" (the landing, when the first poll
//! completes) to the poll that answered complete. The proof was reached
//! somewhere inside that gap.
//!
//! One trace per status array: the title enqueues index 0 of one array per batch,
//! so only index 0 is traced.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use enginehook_telemetry::{counters, since, stamp};

counters! {
    pub BATCH_QUEUED = "dstorage/batch-queued";
    pub BATCH_LANDED = "dstorage/batch-landed";
    pub BATCH_HEAD_WAIT = "dstorage/batch-head-wait";
    pub BATCH_CLOCK_WAIT = "dstorage/batch-clock-wait";
    pub BATCH_SEEN_GAP = "dstorage/batch-seen-gap";
    pub BATCH_TOTAL = "dstorage/batch-total";
}

/// Stamps of the batch a status array stands for; 0 = not reached or booked.
#[derive(Default)]
pub struct Trace {
    // VINT, 2026-12-30. A polling hint changes scheduling only. Completion
    // always follows the generation in SlotWord and the real upload proof.
    waiting: AtomicU64,
    #[cfg(feature = "telemetry")]
    submitter: AtomicU64,
    submitted: AtomicU64,
    landed: AtomicU64,
    polled: AtomicU64,
    /// The last moment the batch was known not complete: its landing, then
    /// each poll answered "pending".
    pending: AtomicU64,
}

impl Trace {
    pub fn waiting(&self) -> bool {
        self.waiting.load(Relaxed) != 0
    }

    #[cfg(feature = "telemetry")]
    pub fn batch_read(&self, read: &super::request::Read) {
        use enginehook_telemetry::reload::{self, Event, Op};
        reload::record(Event {
            who: std::ptr::from_ref(self) as u64, what: self.submitted.load(Relaxed),
            a: read.source_size.into(), b: read.destination_size.into(), d: read.destination as u64,
            ..Event::new(Op::BatchRead)
        });
    }

    /// `EnqueueStatus`, which the title follows with `Submit`.
    #[inline]
    pub fn enqueued(&self, index: u32) {
        if index == 0 {
            self.waiting.store(0, Relaxed);
            #[cfg(feature = "telemetry")]
            // SAFETY: reading the calling thread id has no preconditions.
            self.submitter.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }.into(), Relaxed);
        }
        if enginehook_telemetry::enabled() && index == 0 {
            self.landed.store(0, Relaxed);
            self.polled.store(0, Relaxed);
            self.pending.store(0, Relaxed);
            self.submitted.store(stamp(), Relaxed);
        }
    }

    /// Every read before the status landed. Called before the slot changes,
    /// so the poll that sees the change also sees the stamp.
    #[inline]
    pub fn landed(&self, index: u32) {
        if enginehook_telemetry::enabled() && index == 0 {
            since!(BATCH_LANDED, self.submitted.load(Relaxed));
            self.landed.store(stamp(), Relaxed);
        }
    }

    /// One poll by the title, which answered `complete`.
    #[inline]
    pub fn polled(&self, index: u32, complete: bool) {
        if index == 0 && !complete && !self.waiting() {
            let _ = self.waiting.compare_exchange(0, stamp().max(1), Relaxed, Relaxed);
        }
        if !enginehook_telemetry::enabled() || index != 0 {
            return;
        }
        if self.landed.load(Relaxed) != 0 {
            let _landed = self.landed.swap(0, Relaxed);
            since!(BATCH_HEAD_WAIT, _landed);
            self.polled.store(stamp(), Relaxed);
            self.pending.store(_landed, Relaxed);
        }
        if self.polled.load(Relaxed) == 0 {
            return;
        }
        if !complete {
            self.pending.store(stamp(), Relaxed);
        } else {
            let _polled = self.polled.swap(0, Relaxed);
            since!(BATCH_CLOCK_WAIT, _polled);
            let _pending = self.pending.swap(0, Relaxed);
            since!(BATCH_SEEN_GAP, _pending);
            let _submitted = self.submitted.swap(0, Relaxed);
            since!(BATCH_TOTAL, _submitted);
            #[cfg(feature = "telemetry")]
            if _submitted != 0 {
                use enginehook_telemetry::reload::{self, Event, Op};
                reload::record(Event {
                    who: std::ptr::from_ref(self) as u64,
                    what: _submitted,
                    a: self.submitter.load(Relaxed),
                    // SAFETY: reading the calling thread id has no preconditions.
                    b: unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }.into(),
                    d: self.waiting.load(Relaxed),
                    ..Event::new(Op::Poll)
                });
            }
        }
    }
}

#[cfg(all(test, feature = "telemetry"))]
mod tests {
    use super::*;

    #[test]
    fn each_stage_of_a_batch_is_booked_once() {
        let trace = Trace::default();
        let events = || [&BATCH_LANDED, &BATCH_HEAD_WAIT, &BATCH_CLOCK_WAIT, &BATCH_TOTAL].map(|c| c.totals().events);
        let gaps = BATCH_SEEN_GAP.totals();
        let before = events();
        let booked = |now: [u64; 4]| std::array::from_fn::<u64, 4, _>(|i| now[i] - before[i]);
        trace.enqueued(0);
        assert!(!trace.waiting());
        trace.polled(0, false);
        assert!(trace.waiting());
        assert_eq!(booked(events()), [0; 4], "nothing landed");
        trace.landed(0);
        trace.polled(0, false);
        trace.polled(0, false);
        assert_eq!(booked(events()), [1, 1, 0, 0], "the clock still holds it");
        trace.polled(0, true);
        trace.polled(0, true);
        assert_eq!(booked(events()), [1, 1, 1, 1]);
        assert_eq!(BATCH_SEEN_GAP.totals().events - gaps.events, 1, "one gap per batch");
        trace.enqueued(0);
        assert!(!trace.waiting());
        trace.enqueued(1);
        trace.landed(1);
        assert_eq!(booked(events()), [1, 1, 1, 1], "only index 0");
    }
}
