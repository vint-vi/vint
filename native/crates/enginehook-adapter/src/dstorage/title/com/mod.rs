//! The console DirectStorage objects the engine calls, mapped 1:1 onto native
//! Win32 file I/O (thin; no recording, no replay, no shadow).
//! The one request that is no file read here is a piece for a GPU chunk
//! ([`queue`]'s `EnqueueRequest`): the storage backend loads it.
//!
//! Vtable layouts:
//! - factory `IDStorageFactoryX2` (`62959d11-…`): 0 QI, 1 AddRef, 2 Release,
//!   3 CreateQueue, 4 OpenFile, 5 CreateStatusArray, 6 (not
//!   called), 7 SetDebugFlags, 8 SetStagingBufferSize, 9 (not called),
//!   10 CreateQueue1;
//! - file `IDStorageFileX` (`43704f9f-…`): 3 Close, 4 GetHandle;
//! - queue `IDStorageQueueX1` (`3c02cb0c-…`): 3 EnqueueRequest, 4 EnqueueStatus,
//!   5 EnqueueSignal, 6 Submit, 7 CancelRequestsWithTag, 8 Close,
//!   9 GetErrorEvent, 10 RetrieveErrorRecord, 11 Query, 12 EnqueueSetEvent;
//! - status `IDStorageStatusArrayX` (`cd66d752-…`): 3 IsComplete, 4 GetHResult.
//!
//! Slots without an engine call site in this build stop by name if reached.

mod factory;
mod file;
mod queue;
mod room;
mod status;

use enginehook_contract::refusal::{Field, Refusal};
use enginehook_d3d12::machine::memory::live_objects;

use crate::dstorage::SEAM_READ;

pub use factory::{Factory, QueueDesc1, factory};
pub(in crate::dstorage) use factory::open_host_file;
pub use file::{File, our_file};
#[cfg(test)]
pub(super) use file::FILE_CLOSED;
pub use queue::{Command, Queue};
pub(super) use queue::release;
pub(in crate::dstorage) use queue::{drop_reads, push_loaded};
pub(super) use status::passed_seen;
pub use status::{Probe, Status, set_probe};

pub const S_OK: i32 = 0;
pub const E_PENDING: i32 = 0x8000_000A_u32 as i32;
pub const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
pub const E_INVALIDARG: i32 = 0x8007_0057_u32 as i32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

pub const IUNKNOWN: Guid = Guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
pub const FACTORY_X2: Guid = Guid(0x6295_9d11, 0xd45f, 0x4884, [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae]);
pub const FILE_X: Guid = Guid(0x4370_4f9f, 0x27c6, 0x4a9f, [0x88, 0x15, 0xd1, 0x65, 0x27, 0x89, 0x4d, 0xf4]);
pub const QUEUE_X1: Guid = Guid(0x3c02_cb0c, 0xc050, 0x4195, [0x99, 0xa1, 0xa1, 0xce, 0x94, 0xba, 0x33, 0xc5]);
pub const STATUS_X: Guid = Guid(0xcd66_d752, 0x2786, 0x44f7, [0x90, 0x70, 0xe2, 0xa6, 0xfd, 0xad, 0x3f, 0x1b]);

pub(super) fn iid_in(iid: *const Guid, accepted: &[Guid]) -> bool {
    // SAFETY: the engine passes a valid IID pointer (or null, refused).
    !iid.is_null() && accepted.contains(unsafe { &*iid })
}

/// A vtable: function pointers in slot order.
#[repr(transparent)]
pub struct Vtbl<const N: usize>([*const (); N]);

// SAFETY: immutable tables of code addresses.
unsafe impl<const N: usize> Sync for Vtbl<N> {}

/// Boxes a storage object the title releases; its live count is a row of the
/// measuring build's `mem-detail.tsv`.
pub(super) fn boxed<T>(kind: &'static str, object: T) -> *mut T {
    live_objects::made(kind);
    Box::into_raw(Box::new(object))
}

/// Every dstorage object stop: the fields and the title frames above the call.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn refuse(refusal: Refusal, fields: &[Field<'_>]) -> ! {
    crate::dstorage::refuse_with(SEAM_READ, refusal, fields)
}
