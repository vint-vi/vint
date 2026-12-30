//! What the texture seam knows of the engine: the addresses from the verified
//! site rows, the stops, the readiness answers.

use std::sync::OnceLock;

use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::count;

use super::sites::SEAM_STREAM;
use crate::device;
use crate::dstorage::title::com;

pub const DEVICE_MISSING: Refusal = Refusal::new("texture-stream-device-missing");
pub const NOT_INSTALLED: Refusal = Refusal::new("texture-stream-not-installed");
/// The record's plan and the stream layout disagree (format or shape).
pub const SLOT_MISMATCH: Refusal = Refusal::new("texture-stream-slot-mismatch");
/// The slot has no texture record (`slot+0 == 0`): the flush allocated it
/// without the addref's construct; the engine's tag-0 arm would create the
/// record there (`request_build` / `create_common`).
pub const SLOT_UNCONSTRUCTED: Refusal = Refusal::new("texture-stream-slot-unconstructed");
/// The engine's read calls of one upgrade enqueued no request.
pub const READ_QUEUE: Refusal = Refusal::new("texture-stream-read-queue");
/// The job's ring bounds are outside its ring (`capacity` 0, or `BEGIN` /
/// `END` at or past it): the walk would never meet `END`.
pub const RING_BOUNDS: Refusal = Refusal::new("texture-stream-ring-bounds");
/// A read the engine built for an upgrade lands outside the staging its
/// submit was handed (`destination + destination_offset .. + length`).
pub const READ_STAGING: Refusal = Refusal::new("texture-stream-read-outside-staging");
/// The slot construct's update request does not name "every mip from 0"
/// (`MostDetailedMip 0`, `MipLevels 15`): an unported view request.
pub const SLOT_REQUEST: Refusal = Refusal::new("texture-stream-slot-view-request");

/// Engine facts decoded from the verified site rows (absolute addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub layout_table: usize,
    /// The qword holding the slot table pointer.
    pub slot_table: usize,
    /// Pending-job list head.
    pub pending_head: usize,
    /// Done-job list head and tail.
    pub done_head: usize,
    pub done_tail: usize,
    pub release: usize,
    /// Current batch sequence.
    pub batch_seq: usize,
    /// File offset of a stream.
    pub file_offset: usize,
    /// The read source of a page record.
    pub stream_source: usize,
    pub texture_update: usize,
    /// `(key, desc)`, answers the slot's record or 0.
    pub slot_construct: usize,
    pub submit: usize,
    pub descriptor_init: usize,
    /// `(rec, 0)` hands `rec+0x20` to the engine's deferred release list
    /// (`residency::defer_release`).
    pub resource_replace: usize,
    /// 64 locks, one for the page records of one hash.
    pub page_locks: usize,
    /// Re-entrant for the thread that holds the lock.
    pub lock_acquire: usize,
    pub lock_release: usize,
}

/// The engine's lock of one page record, held until dropped. Whoever holds it
/// keeps the slot of that page from being released; inside the drain lock, as
/// the engine's retire takes it.
pub(super) struct PageLock {
    lock: usize,
    release: extern "system" fn(usize),
}

impl Drop for PageLock {
    fn drop(&mut self) {
        (self.release)(self.lock);
    }
}

impl Facts {
    /// Takes the lock of the page record at `page` (its address only).
    ///
    /// # Safety
    /// The facts name the engine's lock array and its two functions.
    pub(super) unsafe fn lock_page(&self, page: usize) -> PageLock {
        let lock = self.page_locks + 4 * (page & 0x1F8);
        // SAFETY: by this function's contract, the engine's `(lock)` functions.
        let (acquire, release) = unsafe {
            type Lock = extern "system" fn(usize);
            (std::mem::transmute::<usize, Lock>(self.lock_acquire), std::mem::transmute::<usize, Lock>(self.lock_release))
        };
        acquire(lock);
        PageLock { lock, release }
    }

    pub fn replace(&self) -> super::residency::ResourceReplace {
        // SAFETY: the `resource_replace` fact row: the engine function
        // `(record, replacement)`, decoded from its verified call.
        unsafe { std::mem::transmute::<usize, super::residency::ResourceReplace>(self.resource_replace) }
    }
}

pub(super) static FACTS: OnceLock<Facts> = OnceLock::new();

pub(super) fn set_facts(facts: Facts) -> bool {
    FACTS.set(facts).is_ok()
}

pub(super) fn facts() -> &'static Facts {
    FACTS.get().unwrap_or_else(|| refuse(NOT_INSTALLED, &[("facts", Value::Name("site rows not decoded"))]))
}

/// A texture-stream stop with `fields` and the title frames above the call.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn refuse(refusal: Refusal, fields: &[enginehook_contract::refusal::Field<'_>]) -> ! {
    count!(super::STREAM_REFUSED);
    let frames = enginehook_seam::stack::title_chain_here(10);
    let mut all = Vec::with_capacity(fields.len() + 1);
    all.extend_from_slice(fields);
    all.push(("title_frames", Value::Show(&frames)));
    stop_with(SEAM_STREAM, refusal, &all)
}

/// Redirect of a call: no pages, ready.
pub extern "system" fn ready(_page_record: usize, _entry: usize) -> u8 {
    count!(super::STREAM_READY);
    1
}

/// How the status polls ask the backend for a proof, registered at device
/// creation. A producer that cannot answer (no storage queue, a refused
/// submit) leaves the status pending and says why; the uploader refuses its
/// next record or engine wait by name.
pub fn register_probe() {
    com::set_probe(com::Probe {
        reached: |proof| {
            device::owner().is_some_and(|owner| {
                owner.book().backend().proofs().reached(proof).unwrap_or_else(|why| {
                    tracing::error!(why = why.name(), %proof, "a streamed batch's proof was not read");
                    false
                })
            })
        },
        passed: || device::owner().map_or(Proof::NONE, |owner| owner.book().backend().proofs().passed_seen()),
    });
}
