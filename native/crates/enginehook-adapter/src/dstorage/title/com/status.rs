//! The status array `IDStorageStatusArrayX`: a slot is complete once the proof
//! its batch left in it is reached.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_d3d12::machine::memory::live_objects;

use super::{E_INVALIDARG, E_NOINTERFACE, E_PENDING, Guid, IUNKNOWN, STATUS_X, S_OK, Vtbl, iid_in, refuse};
use crate::dstorage::title::status_word::SlotWord;

pub(super) const STATUS_INDEX: Refusal = Refusal::new("dstorage-status-index");

pub(super) const PROBE_UNSET: Refusal = Refusal::new("dstorage-proof-probe-unset");

#[repr(C)]
pub struct Status {
    vtbl: &'static Vtbl<5>,
    pub(in crate::dstorage::title) refs: AtomicU32,
    /// Per slot: pending, the enqueue generation and the proof its stored
    /// loads wait for ([`super::status_word`]). `S_OK` = complete, `E_PENDING` = enqueued
    /// and not complete.
    pub(in crate::dstorage::title) slots: Box<[SlotWord]>,
    /// VINT, 2026-12-30. Queue wait hint and diagnostic timings ([`crate::dstorage::title::trace`]).
    pub(in crate::dstorage::title) trace: crate::dstorage::title::trace::Trace,
}

/// How the backend answers for a [`Proof`], registered once by the
/// texture-stream install.
#[derive(Clone, Copy)]
pub struct Probe {
    /// Whether the proof is reached; submits work it names that nobody
    /// submitted yet.
    pub reached: fn(&Proof) -> bool,
    /// The values passed so far, for the stall report: no submit, no wait.
    pub passed: fn() -> Proof,
}

pub(super) static PROBE: OnceLock<Probe> = OnceLock::new();

/// Registers the probe the polls read (the first one stays).
pub fn set_probe(probe: Probe) {
    let _ = PROBE.set(probe);
}

/// What the producers passed, or `None` before registration.
pub(in crate::dstorage::title) fn passed_seen() -> Option<Proof> {
    PROBE.get().map(|probe| (probe.passed)())
}

pub(super) fn reached(proof: &Proof) -> bool {
    match PROBE.get() {
        Some(probe) => (probe.reached)(proof),
        None => refuse(PROBE_UNSET, &[("proof", Value::Show(proof))]),
    }
}

pub(super) static STATUS_VTBL: Vtbl<5> = Vtbl([
    status_query as *const (),
    status_add_ref as *const (),
    status_release as *const (),
    status_is_complete as *const (),
    status_hresult as *const (),
]);

impl Status {
    pub(in crate::dstorage::title) fn new(capacity: u32) -> Status {
        Status {
            vtbl: &STATUS_VTBL,
            refs: AtomicU32::new(1),
            slots: (0..capacity).map(|_| SlotWord::new()).collect(),
            trace: Default::default(),
        }
    }

    /// [`STATUS_INDEX`] with the array and the index the engine named.
    #[cold]
    #[inline(never)]
    pub(super) fn bad_index(&self, index: u32, call: &'static str) -> ! {
        refuse(STATUS_INDEX, &[
            ("status", hex(std::ptr::from_ref(self) as u64)),
            ("call", Value::Name(call)),
            ("index", Value::U(u64::from(index))),
            ("capacity", Value::U(self.slots.len() as u64)),
        ])
    }

    /// Marks `index` complete: every read before it in its queue landed.
    pub fn complete(&self, index: u32) {
        self.trace.landed(index);
        self.slots[index as usize].complete();
        enginehook_contract::progress::note(enginehook_contract::progress::Signal::Load);
    }

    /// Every read before `index` landed, and stored loads before it are
    /// complete once `proof` is reached: the slot completes only then (no
    /// `IsComplete` before the content).
    pub fn complete_after(&self, index: u32, proof: Proof) {
        self.trace.landed(index);
        self.slots[index as usize].complete_after(proof);
    }

    /// `EnqueueStatus` of `index`: pending under the next generation, not
    /// landed.
    pub(in crate::dstorage::title) fn enqueue(&self, index: u32) {
        let Some(slot) = self.slots.get(index as usize) else { self.bad_index(index, "enqueue") };
        self.trace.enqueued(index);
        slot.enqueue();
    }

    /// `S_OK` once landed (and, behind stored loads, once their proof is
    /// reached), else `E_PENDING`.
    ///
    /// A poller completes a landed slot by one exchange on the word it read
    /// (pending, generation, landed): a slot enqueued again carries the next
    /// generation, so a poller that decided on the earlier request can
    /// never complete the new one ([`super::status_word`]).
    pub(in crate::dstorage::title) fn hresult(&self, index: u32) -> i32 {
        let Some(slot) = self.slots.get(index as usize) else { self.bad_index(index, "read") };
        let note = || enginehook_contract::progress::note(enginehook_contract::progress::Signal::Load);
        let complete = slot.poll(reached, note);
        self.trace.polled(index, complete);
        if complete { S_OK } else { E_PENDING }
    }

    pub(in crate::dstorage::title) fn add_ref(&self) {
        self.refs.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) fn our_status<'a>(status: *mut c_void) -> Option<&'a Status> {
    // SAFETY: a COM object starts with its vtable pointer.
    (!status.is_null() && unsafe { *status.cast::<*const Vtbl<5>>() } == &raw const STATUS_VTBL)
        .then(|| unsafe { &*status.cast::<Status>() })
}

pub(super) extern "system" fn status_query(this: *mut Status, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let ok = iid_in(iid, &[IUNKNOWN, STATUS_X]);
    if ok {
        status_add_ref(this);
    }
    // SAFETY: caller's out pointer.
    unsafe { out.write(if ok { this.cast() } else { std::ptr::null_mut() }) };
    if ok { S_OK } else { E_NOINTERFACE }
}

pub(super) extern "system" fn status_add_ref(this: *mut Status) -> u32 {
    // SAFETY: a live object of ours.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) extern "system" fn status_release(this: *mut Status) -> u32 {
    // SAFETY: a live object of ours.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        crate::dstorage::title::inflight::remove_status(this);
        // SAFETY: the last reference; made by `Box::into_raw`.
        drop(unsafe { Box::from_raw(this) });
        live_objects::freed("storage-status");
    }
    left
}

pub(super) extern "system" fn status_is_complete(this: *mut Status, index: u32) -> bool {
    status_hresult(this, index) != E_PENDING
}

pub(super) extern "system" fn status_hresult(this: *mut Status, index: u32) -> i32 {
    // SAFETY: a live object of ours.
    unsafe { &*this }.hresult(index)
}
