//! The second try of a failed batch.
//!
//! A batch whose status is a failure stays the oldest one not proven: neither
//! it nor any batch behind it counts, so nobody was told that its content is
//! there and the book still holds every resource it writes. Its loads are
//! handed to the queue once more, all of them (the status covers the batch,
//! not one load), with a status entry and a fence of their own. The batch
//! counts when that second status is a success; a second failure is the
//! STRICT STOP `storage-request-failed`. One second try a batch, never more.
//!
//! The entry and the fence serve one batch at a time: the proof stops at the
//! oldest failed batch, so the next one starts its second try only after.

use std::ffi::c_void;

use enginehook_contract::plan::Load;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Device, ID3D12Fence, ID3D12Resource};
use windows::core::Interface;

use super::deferred::Close;
use super::lane::{Lane, Ordered};
use super::ledger::{Failed, Record};
use super::{FENCE_CREATE, Target, ffi};

/// What proves a second try.
pub(super) struct Again {
    /// Signalled with the batch's own value.
    pub(super) fence: ID3D12Fence,
    /// The status entry after the batches' own.
    pub(super) slot: u32,
}

impl Again {
    pub(super) fn create(device: &ID3D12Device, slot: u32) -> Result<Self, Refusal> {
        // SAFETY: a live device.
        let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.map_err(|_| FENCE_CREATE)?;
        Ok(Self { fence, slot })
    }
}

impl Lane {
    /// What the second try of the batch `value` answers: pending until its
    /// own fence passed, then its own status.
    pub(super) fn second_status(&self, value: u64) -> i32 {
        // SAFETY: a live fence.
        let done = unsafe { self.again.fence.GetCompletedValue() };
        if done == u64::MAX || done < value {
            return ffi::E_PENDING;
        }
        // SAFETY: the entry after the batches' own; the array has it.
        unsafe { self.status.GetHResult(self.again.slot) }.0
    }

    /// Hands the loads of the failed batch to the queue once more and submits
    /// them.
    #[cold]
    pub(super) fn read_again(&self, ordered: &mut Ordered, failed: &Failed) {
        let value = failed.first.value;
        // A status covers every request since the one before it: the open
        // batch ends first, so that neither answers for the other's loads.
        self.close_locked(ordered);
        ordered.again = Some(value);
        let loads: Vec<Record> = ordered.ledger.batch(value).copied().collect();
        for record in loads {
            let raw = record.resource as *mut c_void;
            // SAFETY: the resource of a load not proven yet. Its owner keeps
            // it until this lane proved the load's value (the book retires by
            // it), and that value is proven only past this second try.
            let resource = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.expect("a load names its resource");
            let Record { file: id, offset, stored_len, raw_len, codec, dst, .. } = record;
            let load = Load { file: id, offset, stored_len, raw_len, codec, dst };
            // VINT, 2026-12-31. The original batch still owns every recipe.
            let input = self.input(&load, Target::of(resource, dst)).expect("a load retains its source");
            self.request_locked(ordered, &input.request, input.file, resource);
        }
        self.end_locked(ordered, Close { slot: self.again.slot, value, again: true });
        self.submit_locked(ordered);
        count!(super::STORAGE_AGAIN);
    }

    /// The batches up to `proven` counted: whether the one on its second try
    /// was among them.
    pub(super) fn second_done(&self, ordered: &mut Ordered, proven: u64) {
        if let Some(value) = ordered.again.take_if(|value| *value <= proven) {
            tracing::warn!(queue = self.kind.name(), value, "DirectStorage: the second try of the failed batch succeeded");
        }
    }
}
